//! Whole jobs on the simulated drive, from audio files to a checked disc.

use std::io::Write;
use std::path::Path;

use super::simulated::{SimulatedBurner, World, DRIVE_ID, DRIVE_NAME};
use super::*;
use crate::cd::burn::writer::connection::SenseData;
use crate::cd::burn::writer::error::RetryHint;
use crate::cd::burn::writer::events::DowngradeReason;
use crate::cd::burn::writer::fake::{FakeConfig, Fault};

const WRITE_ERROR: SenseData = SenseData::new(3, 0x0C, 0x00);

/// Noise, so every moment of it can be told from the others.
fn write_wav(path: &Path, seconds: u32, seed: u32) {
    let data = seconds * 176_400;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 2, 0]);
    wav.extend(44_100u32.to_le_bytes());
    wav.extend(176_400u32.to_le_bytes());
    wav.extend([4, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    wav.extend((0..data / 4).flat_map(|i| (i ^ seed).wrapping_mul(2_654_435_761).to_le_bytes()));
    std::fs::File::create(path)
        .unwrap()
        .write_all(&wav)
        .unwrap();
}

struct Setup {
    world: Arc<Mutex<World>>,
    request: BurnRequest,
    folder: tempfile::TempDir,
}

impl Setup {
    /// Two gapless tracks and a single one, on a drive that can do everything.
    fn new() -> Self {
        Self::with(FakeConfig::default())
    }

    fn faulty(fault: Fault) -> Self {
        Self::with(FakeConfig {
            faults: vec![fault],
            ..Default::default()
        })
    }

    fn with(config: FakeConfig) -> Self {
        // Slow enough for such short tracks to be noticed.
        let config = FakeConfig {
            sectors_per_second: 300,
            ..config
        };
        let folder = tempfile::tempdir().unwrap();
        let track = |number: u32, seconds| {
            let path = folder.path().join(format!("{number}.wav"));
            write_wav(&path, seconds, number << 24);
            RequestTrack {
                path,
                duration_seconds: Some(f64::from(seconds)),
            }
        };
        let text = |title: &str| TrackText {
            title: title.to_string(),
            performer: "The Fakes".to_string(),
        };
        let request = BurnRequest {
            drive_id: DRIVE_ID.to_string(),
            text: DiscText {
                title: "Test Disc".to_string(),
                performer: "The Fakes".to_string(),
                tracks: vec![text("One"), text("\u{141}\u{f3}d\u{17a}"), text("Three")],
            },
            groups: vec![vec![track(1, 6), track(2, 5)], vec![track(3, 4)]],
            test_first: false,
            verify_audio: true,
            speed: None,
            shutdown_reason: String::new(),
        };
        Self {
            world: Arc::new(Mutex::new(World::new(config))),
            request,
            folder,
        }
    }

    fn change(&self, change: impl FnOnce(&mut World)) -> &Self {
        change(&mut lock(&self.world));
        self
    }

    /// Runs the job to its end, `user` standing in for the person when the disc is out.
    fn run_with(
        &self,
        user: impl Fn(&Mutex<World>, &Handle, usize) + Send + Sync + 'static,
    ) -> Outcome {
        let reports = Arc::new(Mutex::new(Vec::new()));
        let (seen, heard) = (Arc::clone(&reports), std::sync::mpsc::channel());
        let report = move |state: &BurnState| {
            lock(&seen).push(state.clone());
            if state.status == BurnStatus::NeedsDisc {
                let _ = heard.0.send(());
            }
        };
        let handle = Arc::new(Handle::new(first_state(&self.request), Box::new(report)));
        let (acting, world) = (Arc::clone(&handle), Arc::clone(&self.world));
        std::thread::spawn(move || {
            for prompt in 0.. {
                if heard.1.recv().is_err() {
                    return;
                }
                user(&world, &acting, prompt);
            }
        });
        let mut burner = SimulatedBurner {
            world: Arc::clone(&self.world),
        };
        run(&handle, &mut burner, &self.request);
        let state = handle.snapshot();
        let reports = lock(&reports).clone();
        assert_eq!(reports.last(), Some(&state), "the UI heard how it ended");
        assert!(!state.is_active());
        Outcome { state, reports }
    }

    fn run(&self) -> Outcome {
        self.run_with(|_, _, _| panic!("nobody is needed"))
    }

    /// Whether each burn the drive was asked for was a real one.
    fn burns(&self) -> Vec<bool> {
        lock(&self.world).burns.clone()
    }
}

struct Outcome {
    state: BurnState,
    reports: Vec<BurnState>,
}

impl Outcome {
    fn error(&self) -> &BurnError {
        assert_eq!(self.state.status, BurnStatus::Failed);
        self.state.error.as_ref().unwrap()
    }

    fn verification(&self) -> Verification {
        assert_eq!(self.state.status, BurnStatus::Finished, "{:?}", self.state);
        assert_eq!(self.state.error, None);
        self.state.verification.unwrap()
    }

    fn phases(&self) -> Vec<BurnPhase> {
        let phase = |line: &state::LogLine| match line.event {
            LogEvent::Phase { phase } => Some(phase),
            _ => None,
        };
        self.state.log.iter().filter_map(phase).collect()
    }
}

const ALL_PASSED: Verification = Verification {
    track_list: Check::Passed,
    cd_text: Check::Passed,
    audio: Check::Passed,
};

#[test]
fn a_disc_is_burned_and_checked() {
    let setup = Setup::new();
    let done = setup.run();
    assert_eq!(done.verification(), ALL_PASSED);
    assert_eq!(setup.burns(), [true]);
    assert_eq!(done.state.drive_name, DRIVE_NAME);
    assert_eq!(done.state.text_changes.len(), 1);
    assert!(done.state.downgrades.is_empty());

    let track = |number| BurnPhase::Track { number, of: 3 };
    assert_eq!(
        done.phases(),
        [
            BurnPhase::Checking,
            BurnPhase::PreparingAudio,
            BurnPhase::Checking,
            BurnPhase::Calibrating,
            BurnPhase::LeadIn,
            track(1),
            track(2),
            track(3),
            BurnPhase::LeadOut,
            BurnPhase::Finishing,
            BurnPhase::Verifying,
        ]
    );
}

#[test]
fn stopping_is_only_dangerous_while_the_laser_is_on() {
    let mut setup = Setup::new();
    setup.request.test_first = true;
    let done = setup.run();
    assert_eq!(done.verification(), ALL_PASSED);
    assert_eq!(setup.burns(), [false, true]);
    for state in done.reports.iter().filter(|state| state.is_active()) {
        let laser = state.pass == BurnPass::Burn
            && !matches!(
                state.phase,
                BurnPhase::Checking | BurnPhase::PreparingAudio | BurnPhase::Verifying
            );
        assert_eq!(state.cancel_spoils_disc, laser, "{:?}", state.phase);
        let closing = matches!(state.phase, BurnPhase::LeadOut | BurnPhase::Finishing);
        assert_eq!(state.can_cancel, !closing);
    }
}

#[test]
fn the_audio_is_only_compared_when_asked() {
    let mut setup = Setup::new();
    setup.request.verify_audio = false;
    setup.change(|world| world.damages_audio = true);
    let checks = setup.run().verification();
    assert_eq!(checks.audio, Check::Skipped);
    assert!(checks.passed());
}

#[test]
fn what_the_drive_cant_do_is_dropped_and_not_missed() {
    let gapless = Setup::with(FakeConfig {
        cd_text: false,
        ..Default::default()
    });
    let done = gapless.run();
    assert_eq!(
        done.verification(),
        Verification {
            cd_text: Check::Skipped,
            ..ALL_PASSED
        }
    );
    assert_eq!(done.state.downgrades.len(), 1);

    let mut track_at_once = Setup::with(FakeConfig {
        session_at_once: false,
        cd_text: false,
        ..Default::default()
    });
    track_at_once.request.test_first = true;
    let done = track_at_once.run();
    assert!(done.verification().passed());
    assert_eq!(done.verification().audio, Check::Passed);
    assert_eq!(done.state.downgrades.len(), 1, "both passes, said once");
}

#[test]
fn a_drive_that_refuses_what_it_promised_still_burns() {
    let done = Setup::faulty(Fault::RejectCueSheet(1)).run();
    let checks = done.verification();
    assert_eq!(
        (checks.cd_text, checks.audio),
        (Check::Skipped, Check::Passed)
    );
    let reasons: Vec<_> = done.state.downgrades.iter().map(|d| d.reason).collect();
    assert_eq!(reasons, [DowngradeReason::CueSheetRejected]);
}

#[test]
fn a_failed_check_is_not_a_failed_burn() {
    type Damage = fn(&mut World);
    let wrong_title: Damage = |world| world.damages_titles = true;
    let wrong_audio: Damage = |world| world.damages_audio = true;
    let unreadable: Damage = |world| world.unreadable = true;
    for (damage, expected) in [
        (
            wrong_title,
            Verification {
                cd_text: Check::Failed,
                ..ALL_PASSED
            },
        ),
        (
            wrong_audio,
            Verification {
                audio: Check::Failed,
                ..ALL_PASSED
            },
        ),
        (
            unreadable,
            Verification {
                track_list: Check::Unreadable,
                cd_text: Check::Skipped,
                audio: Check::Skipped,
            },
        ),
    ] {
        let checks = Setup::new().change(damage).run().verification();
        assert_eq!(checks, expected);
        assert!(!checks.passed());
    }
}

#[test]
fn a_failed_write_ends_the_job() {
    let setup = Setup::faulty(Fault::WriteFailsAt(600, WRITE_ERROR));
    let done = setup.run();
    let error = done.error();
    assert_eq!(error.code, BurnErrorCode::WriteFailed);
    assert_eq!(error.retry, RetryHint::NewDiscOrLowerSpeed);
    assert!(error.disc_spoiled);
    assert_eq!(done.state.verification, None);
}

#[test]
fn a_failed_test_burn_leaves_the_disc_alone() {
    let mut setup = Setup::faulty(Fault::WriteFailsAt(600, WRITE_ERROR));
    setup.request.test_first = true;
    let done = setup.run();
    assert!(!done.error().disc_spoiled);
    assert_eq!(done.state.pass, BurnPass::Test);
    assert_eq!(setup.burns(), [false], "no real burn after that");
}

#[test]
fn cancelling_says_whether_the_disc_is_lost() {
    // Later on, the drive already has all the data and finishes the disc.
    let track = BurnPhase::Track { number: 1, of: 3 };
    for (test_first, spoiled, burns) in [(false, true, vec![true]), (true, false, vec![false])] {
        let mut setup = Setup::new();
        setup.request.test_first = test_first;
        setup.change(|world| world.cancel_at = Some(track));
        let done = setup.run();
        assert_eq!(done.state.status, BurnStatus::Cancelled);
        let error = done.state.error.as_ref().unwrap();
        assert_eq!(error.disc_spoiled, spoiled);
        assert_eq!(setup.burns(), burns);
    }
}

#[test]
fn a_cancel_that_came_too_late_doesnt_skip_the_checks() {
    let setup = Setup::new();
    setup.change(|world| world.cancel_at = Some(BurnPhase::Finishing));
    assert_eq!(setup.run().verification(), ALL_PASSED);
}

/// Runs a burn that is to be checked in full, `prepare` arranging when the user quits.
fn quit_during(prepare: impl FnOnce(&mut World, Arc<Handle>)) -> Outcome {
    let setup = Setup::new();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&reports);
    let report = move |state: &BurnState| lock(&seen).push(state.clone());
    let handle = Arc::new(Handle::new(first_state(&setup.request), Box::new(report)));
    setup.change(|world| prepare(world, Arc::clone(&handle)));
    let mut burner = SimulatedBurner {
        world: Arc::clone(&setup.world),
    };
    run(&handle, &mut burner, &setup.request);
    let (state, reports) = (handle.snapshot(), lock(&reports).clone());
    Outcome { state, reports }
}

#[test]
fn quitting_while_the_disc_is_closed_skips_the_checks() {
    for phase in [BurnPhase::LeadOut, BurnPhase::Finishing] {
        let done = quit_during(|world, job| {
            world.on_phase = Some((phase, Box::new(move || job.quit())));
        });
        let skipped = Verification {
            track_list: Check::Skipped,
            cd_text: Check::Skipped,
            audio: Check::Skipped,
        };
        assert_eq!(done.verification(), skipped, "quit in {phase:?}");
    }
}

#[test]
fn quitting_during_the_checks_skips_the_rest() {
    let done = quit_during(|world, job| {
        world.on_read_text = Some(Box::new(move || job.quit()));
    });
    let verification = done.verification();
    assert_eq!(verification.track_list, Check::Passed);
    // Not unreadable: it would have been tried again.
    assert_eq!(verification.cd_text, Check::Skipped);
    assert_eq!(verification.audio, Check::Skipped);
}

#[test]
fn quitting_just_as_the_checks_begin_is_never_lost() {
    let setup = Setup::new();
    for _ in 0..5_000 {
        let handle = Handle::new(first_state(&setup.request), Box::new(|_| {}));
        let together = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                together.wait();
                handle.quit();
            });
            together.wait();
            handle.forget_late_cancel();
        });
        assert!(handle.is_cancelled());
    }
}

#[test]
fn cancelling_the_preparation_never_reaches_the_drive() {
    let setup = Setup::new();
    let handle = Handle::new(first_state(&setup.request), Box::new(|_| {}));
    handle.cancel();
    assert!(handle.snapshot().cancelling);
    let mut burner = SimulatedBurner {
        world: Arc::clone(&setup.world),
    };
    run(&handle, &mut burner, &setup.request);
    let state = handle.snapshot();
    assert_eq!(state.status, BurnStatus::Cancelled);
    assert!(!state.cancelling);
    assert!(setup.burns().is_empty());
}

/// The burner this was developed with does this after every test burn.
#[test]
fn an_ejected_test_disc_is_waited_for() {
    let mut setup = Setup::faulty(Fault::BelievesTestBurn);
    setup.request.test_first = true;
    let done = setup.run_with(|world, job, prompt| {
        // The first time they press Continue without having put it back, then it is the wrong one.
        let mut world = lock(world);
        world.loaded = prompt > 0;
        world.config.disc_status = Some(if prompt == 1 { 0x0E } else { 0 });
        job.disc_returned();
    });
    assert_eq!(done.verification(), ALL_PASSED);
    assert_eq!(setup.burns(), [false, true]);
    let prompts: Vec<_> = done
        .reports
        .iter()
        .filter(|state| state.status == BurnStatus::NeedsDisc)
        .inspect(|state| assert!(state.can_cancel && !state.cancel_spoils_disc))
        .map(|state| state.disc_problem.as_ref().map(|problem| problem.code))
        .collect();
    assert_eq!(
        prompts,
        [
            None,
            Some(BurnErrorCode::NoDisc),
            Some(BurnErrorCode::DiscNotBlank)
        ]
    );
}

#[test]
fn the_burn_goes_on_by_itself_once_the_right_disc_is_in() {
    let mut setup = Setup::faulty(Fault::BelievesTestBurn);
    setup.request.test_first = true;
    let done = setup.run_with(|world, _, prompt| {
        // A used disc goes in, comes out, and then the blank one goes in. Nobody presses anything.
        let mut world = lock(world);
        world.loaded = prompt != 1;
        world.config.disc_status = Some(if prompt == 0 { 0x0E } else { 0 });
    });
    assert_eq!(done.verification(), ALL_PASSED);
    assert_eq!(setup.burns(), [false, true]);
    let problems: Vec<_> = done
        .reports
        .iter()
        .filter(|state| state.status == BurnStatus::NeedsDisc)
        .map(|state| state.disc_problem.as_ref().map(|problem| problem.code))
        .collect();
    assert_eq!(problems, [None, Some(BurnErrorCode::DiscNotBlank), None]);
}

#[test]
fn a_burn_can_be_given_up_while_the_disc_is_out() {
    let mut setup = Setup::faulty(Fault::BelievesTestBurn);
    setup.request.test_first = true;
    let done = setup.run_with(|_, job, _| job.cancel());
    assert_eq!(done.state.status, BurnStatus::Cancelled);
    assert!(!done.state.error.unwrap().disc_spoiled);
    assert_eq!(setup.burns(), [false]);
}

#[test]
fn a_drive_is_followed_to_its_new_name() {
    let setup = Setup::new();
    setup.change(|world| world.returns_as = Some("disk9".to_string()));
    let done = setup.run();
    assert_eq!(done.verification(), ALL_PASSED);
    assert_eq!(done.state.drive_id, "disk9");
}

#[test]
fn a_disc_that_cant_work_is_refused_before_the_slow_part() {
    let mut setup = Setup::with(FakeConfig {
        disc_status: Some(0x0E),
        ..Default::default()
    });
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::DiscNotBlank);
    assert_eq!(done.phases(), [BurnPhase::Checking]);

    setup.request.test_first = true;
    setup.world = Arc::new(Mutex::new(World::new(FakeConfig {
        test_burn: false,
        ..Default::default()
    })));
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::TestBurnUnsupported);
    assert!(setup.burns().is_empty());
}

#[test]
fn a_list_that_doesnt_fit_never_reaches_the_drive() {
    // 17 seconds of music and gaps.
    let setup = Setup::with(FakeConfig {
        capacity: 1_000,
        ..Default::default()
    });
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::TooLong);
    assert!(setup.burns().is_empty());
}

#[test]
fn a_bad_track_is_named() {
    let mut setup = Setup::new();
    let short = setup.folder.path().join("short.wav");
    write_wav(&short, 2, 0);
    setup.request.groups[1][0].path = short;
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::TrackTooShort);
    assert_eq!(done.error().track, Some(3));

    setup.request.groups[0][1].path = setup.folder.path().join("missing.flac");
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::TrackUnreadable);
    assert_eq!(done.error().track, Some(2));
    assert!(!done.error().disc_spoiled);
    assert!(setup.burns().is_empty());
}

#[test]
fn a_damaged_file_never_reaches_the_drive() {
    let mut setup = Setup::new();
    setup.request.test_first = true;
    let path = setup.folder.path().join("damaged.flac");
    let whole = crate::cd::burn::audio::noise_flac(10);
    std::fs::write(&path, &whole[..whole.len() * 2 / 5]).unwrap();
    setup.request.groups[0][1] = RequestTrack {
        path: path.clone(),
        duration_seconds: Some(10.0),
    };
    let done = setup.run();
    assert_eq!(done.error().code, BurnErrorCode::TrackUnreadable);
    assert_eq!(done.error().track, Some(2));
    assert!(!done.error().disc_spoiled);
    assert!(setup.burns().is_empty(), "not even with the laser off");

    std::fs::write(&path, &whole).unwrap();
    assert_eq!(setup.run().verification(), ALL_PASSED);
}

#[test]
fn the_ui_gets_the_state_in_its_own_terms() {
    let done = Setup::faulty(Fault::RejectCueSheet(1)).run();
    let json = serde_json::to_value(&done.state).unwrap();
    assert_eq!(json["status"], "finished");
    assert_eq!(json["phase"]["name"], "verifying");
    assert_eq!(json["verification"]["trackList"], "passed");
    assert_eq!(json["textChanges"][0]["kind"], "transliterated");
    assert_eq!(json["downgrades"][0]["reason"], "cueSheetRejected");
    // The log is for the activity log, not the screen.
    assert!(json.get("log").is_none());
}

#[test]
fn the_burn_logs_what_it_does() {
    let done = Setup::faulty(Fault::RejectCueSheet(1)).run();
    let kinds: Vec<_> = done
        .state
        .log
        .iter()
        .map(|line| serde_json::to_value(&line.event).unwrap()["kind"].clone())
        .collect();
    for kind in ["pass", "phase", "speed", "downgrade", "verified"] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} in {kinds:?}");
    }
}

#[test]
fn quitting_after_wrong_text_was_read_still_reports_it() {
    let setup = Setup::new();
    let handle = Handle::new(first_state(&setup.request), Box::new(|_| {}));
    setup.change(|world| world.damages_titles = true);
    let mut burner = SimulatedBurner {
        world: Arc::clone(&setup.world),
    };
    run(&handle, &mut burner, &setup.request);
    let album = setup.request.text.album();
    let changes = encode_cd_text(&album).unwrap().changes;
    let mut job = Job {
        handle: &handle,
        burner: &mut burner,
        request: &setup.request,
        drive_id: handle.snapshot().drive_id,
        start: Instant::now(),
        pace: Pace::default(),
    };
    handle.cancel();
    assert_eq!(job.verify_text(&album, &changes), Check::Failed);
}

#[test]
fn a_drive_that_is_burning_is_not_asked_anything() {
    let _burn = crate::cd::platform::session::begin_burning("job-test", "Burner").unwrap();
    assert_eq!(
        check("job-test").unwrap_err().code,
        BurnErrorCode::DriveInUse
    );
}

#[test]
fn a_file_spiral_may_not_open_is_refused_by_number() {
    let mut request = Setup::new().request;
    let count = request.groups.iter().flatten().count();
    assert!(count > 1);
    let refused = request.groups.iter().flatten().last().unwrap().path.clone();
    let error = allow_files(&mut request, |path| {
        if Path::new(path) == refused {
            Err("Not allowed".to_string())
        } else {
            Ok(Path::new("checked").join(Path::new(path).file_name().unwrap()))
        }
    })
    .unwrap_err();
    assert_eq!(error.code, BurnErrorCode::TrackUnreadable);
    assert_eq!(error.track.map(usize::from), Some(count));
    // What was checked is what gets opened.
    assert!(request.groups[0][0].path.starts_with("checked"));
}
