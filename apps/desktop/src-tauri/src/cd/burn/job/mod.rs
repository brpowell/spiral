//! The burn job: everything between pressing Burn and a checked disc.
//!
//! One job runs at a time, on a thread of its own. It prepares the audio while the drive is still
//! free, burns (after a run with the laser off, if asked), and reads the disc back. What it is
//! doing is kept in one [`BurnState`], sent to the UI as [`BURN_STATE_EVENT`] and returned by
//! [`current`], so a page that was just loaded shows the same as one that was there all along.
//!
//! The job reaches the drive through [`Burner`]. A platform takes part by providing
//! `query_drive` and `ClaimedDrive` in [`drive`](super::drive); nothing here changes for it.

mod awake;
mod burner;
mod session_end;
#[cfg(any(test, all(debug_assertions, not(test))))]
pub mod simulated;
pub mod state;
#[cfg(test)]
mod tests;
mod verify;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter};

use super::audio::layout::{LayoutError, GROUP_GAP_FRAMES};
use super::audio::{prepare_disc_audio, BurnGroup, BurnTrack, PrepareError, PreparedDisc};
use super::writer::capabilities::DriveReport;
use super::writer::error::{BurnError, BurnErrorCode, Position, RetryHint};
use super::writer::events::{BurnEvent, BurnPhase, Downgrade};
use super::writer::mode::{choose_mode, BurnMode};
use super::writer::{minutes, sectors_needed, BurnOptions, BurnOutcome, BurnPlan};
use crate::activity_log::{self, LogLevel};
use crate::cd::cd_text_encode::{
    encode_cd_text, CdTextAlbum, CdTextChange, CdTextTrack, EncodedCdText,
};
use crate::cd::platform::session::is_burning;
use crate::cd::types::{CdDisc, CdDiscState};
use awake::KeepAwake;
use burner::{Burned, Burner, SystemBurner};
use session_end::SessionHold;
use state::{BurnPass, BurnState, BurnStatus, LogEvent, Pace};
use verify::{check_audio, check_cd_text, check_track_list, expected_tracks, Check, Verification};

/// Carries the whole [`BurnState`] every time.
pub const BURN_STATE_EVENT: &str = "cd-burn-state";

const LOG_DOMAIN: &str = "cd";
/// Gauges move this often at most.
const REPORT_INTERVAL: Duration = Duration::from_millis(250);
/// How long a disc that was just put in, or just burned, gets to become readable.
const DISC_WAIT: Duration = Duration::from_secs(45);
/// How often to look whether the disc is back.
const DISC_POLL: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 2000 });
const READ_ATTEMPTS: u32 = 6;
const READ_RETRY: Duration = Duration::from_secs(3);
/// Puts every command sent to the drive in the activity log.
const TRACE_VARIABLE: &str = "SPIRAL_CD_BURN_TRACE";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnRequest {
    pub drive_id: String,
    pub text: DiscText,
    /// Files in burn order. The tracks of one group play without gaps.
    pub groups: Vec<Vec<RequestTrack>>,
    /// Run with the laser off first.
    pub test_first: bool,
    /// Read all audio back and compare it, after the checks that are always done.
    pub verify_audio: bool,
    /// Units of 1000 bytes/s, one of [`BurnerCheck::write_speeds`]. `None` is the maximum.
    pub speed: Option<u16>,
    /// What Windows tells the user when they shut down during the burn.
    pub shutdown_reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestTrack {
    pub path: PathBuf,
    /// Only used to tell how far along the preparation is.
    pub duration_seconds: Option<f64>,
}

/// What goes on the disc as CD-Text. Empty strings mean "not set".
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscText {
    pub title: String,
    pub performer: String,
    pub tracks: Vec<TrackText>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackText {
    pub title: String,
    pub performer: String,
}

impl DiscText {
    fn album(&self) -> CdTextAlbum {
        CdTextAlbum {
            title: self.title.clone(),
            performer: self.performer.clone(),
            tracks: self
                .tracks
                .iter()
                .map(|track| CdTextTrack {
                    title: track.title.clone(),
                    performer: track.performer.clone(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
}

/// What a burn on this drive and disc would be, before it is started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnerCheck {
    pub mode: BurnMode,
    pub downgrade: Option<Downgrade>,
    pub can_test_burn: bool,
    /// Units of 1000 bytes/s, fastest first. Empty when the drive doesn't say.
    pub write_speeds: Vec<u32>,
    pub capacity_sectors: Option<u32>,
    pub manufacturer: Option<&'static str>,
}

impl BurnerCheck {
    fn new(report: &DriveReport) -> Result<Self, BurnError> {
        let (mode, downgrade) = choose_mode(report, true)
            .map_err(|refusal| early_failure(refusal.code, refusal.message))?;
        Ok(Self {
            mode,
            downgrade,
            can_test_burn: mode.support(report).is_some_and(|s| s.test_burn),
            write_speeds: report.write_speeds.clone(),
            capacity_sectors: report.disc.capacity_sectors,
            manufacturer: report.disc.manufacturer,
        })
    }
}

fn early_failure(code: BurnErrorCode, message: impl Into<String>) -> BurnError {
    failure(BurnPhase::Checking, code, message)
}

/// Something the job itself ran into, away from the laser.
fn failure(phase: BurnPhase, code: BurnErrorCode, message: impl Into<String>) -> BurnError {
    let at = Position {
        phase,
        sector: None,
        disc_spoiled: false,
    };
    BurnError::new(code, message, at)
}

fn prepare_failure(error: PrepareError) -> BurnError {
    use BurnErrorCode as C;
    let (code, track) = match &error {
        PrepareError::Track { number, .. } => (C::TrackUnreadable, u8::try_from(*number).ok()),
        PrepareError::Layout(LayoutError::TrackTooShort { track, .. }) => {
            (C::TrackTooShort, Some(*track))
        }
        PrepareError::Layout(LayoutError::TooLong { .. }) => (C::TooLong, None),
        PrepareError::Layout(_) => (C::InvalidPlan, None),
        PrepareError::Storage(_) => (C::Storage, None),
        PrepareError::Cancelled => (C::Cancelled, None),
    };
    BurnError {
        track,
        ..failure(BurnPhase::PreparingAudio, code, error.to_string())
    }
}

/// The job as other threads see it.
struct Handle {
    state: Mutex<Reported>,
    cancel: AtomicBool,
    /// The user wants out of Spiral, so nothing that can be left out should be waited for.
    quitting: AtomicBool,
    /// Set when the user says the disc is back.
    disc_returned: Mutex<bool>,
    changed: Condvar,
    report: Box<dyn Fn(&BurnState) + Send + Sync>,
}

struct Reported {
    state: BurnState,
    last_report: Option<Instant>,
}

impl Handle {
    fn new(state: BurnState, report: Box<dyn Fn(&BurnState) + Send + Sync>) -> Self {
        Self {
            state: Mutex::new(Reported {
                state,
                last_report: None,
            }),
            cancel: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            disc_returned: Mutex::new(false),
            changed: Condvar::new(),
            report,
        }
    }

    fn snapshot(&self) -> BurnState {
        lock(&self.state).state.clone()
    }

    /// Changes the state and tells the UI: at once if `change` returns `true`, or else only if it
    /// hasn't heard from us for a moment. Reports leave in order because the lock is held.
    fn update(&self, change: impl FnOnce(&mut BurnState) -> bool) {
        let mut reported = lock(&self.state);
        let news = change(&mut reported.state);
        let due = reported
            .last_report
            .is_none_or(|last| last.elapsed() >= REPORT_INTERVAL);
        if news || due {
            reported.last_report = Some(Instant::now());
            (self.report)(&reported.state);
        }
    }

    fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.update(|state| {
            state.cancelling = state.is_active();
            true
        });
        let _guard = lock(&self.disc_returned);
        self.changed.notify_all();
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Like [`cancel`](Self::cancel), but one that comes too late for the burn skips the checks.
    fn quit(&self) {
        // First, so that `forget_late_cancel` sees it if it drops the cancel below.
        self.quitting.store(true, Ordering::SeqCst);
        self.cancel();
    }

    /// The disc is burned: a request to stop that came too late for that isn't about the checks,
    /// unless the user is quitting.
    fn forget_late_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
        if self.quitting.load(Ordering::SeqCst) {
            self.cancel.store(true, Ordering::SeqCst);
        }
        self.update(|state| {
            state.cancelling = self.is_cancelled();
            true
        });
    }

    fn disc_returned(&self) {
        *lock(&self.disc_returned) = true;
        self.changed.notify_all();
    }

    /// Waits up to `limit` for the user to say the disc is back, or to cancel. Whether they said so.
    fn wait_for_user(&self, limit: Duration) -> bool {
        let (mut returned, _) = self
            .changed
            .wait_timeout_while(lock(&self.disc_returned), limit, |returned| {
                !*returned && !self.is_cancelled()
            })
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *returned)
    }
}

/// A panic elsewhere leaves nothing here that can't be used.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

static CURRENT: Mutex<Option<Arc<Handle>>> = Mutex::new(None);

fn burner_for(drive_id: &str) -> Box<dyn Burner> {
    #[cfg(all(debug_assertions, not(test)))]
    if drive_id == simulated::DRIVE_ID {
        return Box::new(simulated::SimulatedBurner::of_the_app());
    }
    let _ = drive_id;
    Box::new(SystemBurner::default())
}

/// What a burn on this drive would be. Changes nothing, and leaves a drive that is burning alone:
/// not every system keeps our own questions away from it.
pub fn check(drive_id: &str) -> Result<BurnerCheck, BurnError> {
    if is_burning(drive_id) {
        return Err(early_failure(
            BurnErrorCode::DriveInUse,
            "Spiral is burning a disc in this drive.",
        ));
    }
    BurnerCheck::new(&burner_for(drive_id).check(drive_id)?)
}

/// What has to be changed or left out to write this text on a disc.
pub fn preview_text(text: &DiscText) -> Result<Vec<CdTextChange>, String> {
    Ok(encode_cd_text(&text.album())?.changes)
}

/// Swaps each file of the list for the one that `allow` lets it open. The list comes from the web
/// view, which may only name files that Spiral may play.
pub fn allow_files(
    request: &mut BurnRequest,
    allow: impl Fn(&str) -> Result<PathBuf, String>,
) -> Result<(), BurnError> {
    for (track, number) in request.groups.iter_mut().flatten().zip(1usize..) {
        track.path = allow(&track.path.to_string_lossy()).map_err(|message| BurnError {
            track: u8::try_from(number).ok(),
            ..failure(
                BurnPhase::PreparingAudio,
                BurnErrorCode::TrackUnreadable,
                message,
            )
        })?;
    }
    Ok(())
}

/// Starts a burn, unless one is running.
pub fn start(app: AppHandle, request: BurnRequest) -> Result<BurnState, BurnError> {
    let mut current = lock(&CURRENT);
    if current
        .as_ref()
        .is_some_and(|job| job.snapshot().is_active())
    {
        return Err(early_failure(
            BurnErrorCode::DriveInUse,
            "Spiral is already burning a disc.",
        ));
    }
    let hold_app = app.clone();
    let report = move |state: &BurnState| {
        if let Err(err) = app.emit(BURN_STATE_EVENT, state) {
            eprintln!("cd burn: emit failed: {err}");
        }
    };
    let handle = Arc::new(Handle::new(first_state(&request), Box::new(report)));
    let job_handle = Arc::clone(&handle);
    std::thread::Builder::new()
        .name("cd-burn".into())
        .spawn(move || {
            // Dropped however the burn ends, a panic included.
            let _hold = SessionHold::new(&hold_app, &request.shutdown_reason);
            let mut burner = burner_for(&request.drive_id);
            run(&job_handle, burner.as_mut(), &request);
        })
        .map_err(|err| early_failure(BurnErrorCode::Unknown, err.to_string()))?;
    let state = handle.snapshot();
    *current = Some(handle);
    Ok(state)
}

/// The burn that is running, or the last one until it is [dismissed](dismiss).
pub fn current() -> Option<BurnState> {
    Some(lock(&CURRENT).as_ref()?.snapshot())
}

/// Asks the burn to stop. It goes on until the drive has wound down.
pub fn cancel() {
    if let Some(job) = lock(&CURRENT).as_ref() {
        job.cancel();
    }
}

/// Asks the burn to end as soon as it can because Spiral is about to quit.
pub fn quit() {
    if let Some(job) = lock(&CURRENT).as_ref() {
        job.quit();
    }
}

/// The disc the drive pushed out after the test burn is back in.
pub fn disc_returned() {
    if let Some(job) = lock(&CURRENT).as_ref() {
        job.disc_returned();
    }
}

/// Forgets a burn that is over.
pub fn dismiss() {
    let mut current = lock(&CURRENT);
    if current
        .as_ref()
        .is_some_and(|job| !job.snapshot().is_active())
    {
        *current = None;
    }
}

/// Whether quitting now would cut a burn short.
pub fn is_active() -> bool {
    current().is_some_and(|state| state.is_active())
}

fn first_state(request: &BurnRequest) -> BurnState {
    BurnState {
        id: uuid::Uuid::now_v7().to_string(),
        drive_id: request.drive_id.clone(),
        drive_name: request.drive_id.clone(),
        disc_title: request.text.title.clone(),
        track_count: request.groups.iter().map(Vec::len).sum(),
        test_first: request.test_first,
        verify_audio: request.verify_audio,
        status: BurnStatus::Running,
        pass: if request.test_first {
            BurnPass::Test
        } else {
            BurnPass::Burn
        },
        phase: BurnPhase::Checking,
        progress: None,
        seconds_left: None,
        buffer: None,
        underrun_pauses: 0,
        speed: None,
        downgrades: Vec::new(),
        text_changes: Vec::new(),
        cancelling: false,
        can_cancel: true,
        cancel_spoils_disc: false,
        disc_problem: None,
        error: None,
        verification: None,
        log: Vec::new(),
    }
}

/// Runs the whole job. Whatever happens, the state ends up inactive.
fn run(handle: &Handle, burner: &mut dyn Burner, request: &BurnRequest) {
    let _awake = KeepAwake::new();
    let mut job = Job {
        handle,
        burner,
        request,
        drive_id: request.drive_id.clone(),
        start: Instant::now(),
        pace: Pace::default(),
    };
    let result = catch_unwind(AssertUnwindSafe(|| job.run())).unwrap_or_else(|_| {
        let state = handle.snapshot();
        Err(BurnError::new(
            BurnErrorCode::Unknown,
            "Spiral ran into an internal error.",
            Position {
                phase: state.phase,
                sector: None,
                disc_spoiled: state.cancel_spoils_disc,
            },
        ))
    });
    job.finish(result);
}

struct Job<'a> {
    handle: &'a Handle,
    burner: &'a mut dyn Burner,
    request: &'a BurnRequest,
    drive_id: String,
    start: Instant,
    pace: Pace,
}

impl Job<'_> {
    fn run(&mut self) -> Result<Verification, BurnError> {
        let name = self.burner.drive_name(&self.drive_id);
        self.handle.update(|state| {
            if let Some(name) = name {
                state.drive_name = name;
            }
            true
        });
        self.log_start();
        self.enter(BurnPhase::Checking);
        // Before the slow part, find out what can't work anyway.
        let report = self.burner.check(&self.drive_id)?;
        self.check_drive(&report)?;

        let disc = self.prepare_audio()?;
        let album = self.request.text.album();
        let text = encode_cd_text(&album).map_err(|message| {
            failure(
                BurnPhase::PreparingAudio,
                BurnErrorCode::InvalidPlan,
                message,
            )
        })?;
        self.handle.update(|state| {
            state.text_changes = text.changes.clone();
            true
        });
        check_length(&report, &disc)?;
        let plan = BurnPlan {
            layout: disc.layout.clone(),
            pcm_path: disc.pcm_path.clone(),
            cd_text_packs: text.packs.clone(),
            catalog_number: None,
        };

        if self.request.test_first {
            self.burn_pass(&plan, BurnPass::Test)?;
        }
        let outcome = self.burn_pass(&plan, BurnPass::Burn)?;
        Ok(self.verify(&disc, &album, &text, outcome.mode))
    }

    fn check_drive(&self, report: &DriveReport) -> Result<(), BurnError> {
        let check = BurnerCheck::new(report)?;
        if self.request.test_first && !check.can_test_burn {
            return Err(early_failure(
                BurnErrorCode::TestBurnUnsupported,
                "This drive can't do a test burn.",
            ));
        }
        Ok(())
    }

    fn prepare_audio(&mut self) -> Result<PreparedDisc, BurnError> {
        self.enter(BurnPhase::PreparingAudio);
        let groups: Vec<BurnGroup> = self
            .request
            .groups
            .iter()
            .map(|group| BurnGroup {
                tracks: group
                    .iter()
                    .map(|track| BurnTrack {
                        path: track.path.clone(),
                        isrc: None,
                        recorded_seconds: track.duration_seconds,
                    })
                    .collect(),
            })
            .collect();
        let expected = self.expected_bytes();
        let (handle, start, pace) = (self.handle, self.start, &mut self.pace);
        let mut watch = |written: u64| {
            if let Some(expected) = expected {
                handle.update(|state| {
                    state.advance(written as f64 / expected, start.elapsed(), pace);
                    false
                });
            }
            !handle.is_cancelled()
        };
        prepare_disc_audio(&groups, &mut watch).map_err(prepare_failure)
    }

    /// About how long the prepared audio will be. `None` if a track's length isn't known.
    fn expected_bytes(&self) -> Option<f64> {
        let mut seconds = 0.0;
        for track in self.request.groups.iter().flatten() {
            seconds += track.duration_seconds?;
        }
        let gaps = self.request.groups.len() as u64 * GROUP_GAP_FRAMES * 4;
        Some(seconds * 176_400.0 + gaps as f64)
    }

    fn burn_pass(&mut self, plan: &BurnPlan, pass: BurnPass) -> Result<BurnOutcome, BurnError> {
        let at = self.start.elapsed();
        self.handle.update(|state| {
            state.start_pass(pass, at);
            true
        });
        let options = BurnOptions {
            speed: self.request.speed,
            test_burn: pass == BurnPass::Test,
            trace: std::env::var_os(TRACE_VARIABLE).is_some(),
        };
        let (handle, start, pace) = (self.handle, self.start, &mut self.pace);
        let mut events = |event: BurnEvent| {
            log_event(&event);
            handle.update(|state| state.apply(event, start.elapsed(), pace));
        };
        let Burned { result, drive_id } =
            self.burner
                .burn(&self.drive_id, plan, &options, &handle.cancel, &mut events);
        if let Some(drive_id) = &drive_id {
            self.move_to(drive_id.clone());
        }
        let outcome = result?;
        if pass == BurnPass::Test && (outcome.ejected || drive_id.is_none()) {
            self.wait_for_disc(outcome.ejected)?;
        }
        Ok(outcome)
    }

    /// The drive goes by this id now.
    fn move_to(&mut self, drive_id: String) {
        self.handle.update(|state| {
            state.drive_id.clone_from(&drive_id);
            true
        });
        self.drive_id = drive_id;
    }

    /// After a test burn: has the user put the disc back, until there is one that can be burned.
    fn wait_for_disc(&mut self, ejected: bool) -> Result<(), BurnError> {
        // It may only be taking its time.
        let mut problem = if ejected {
            None
        } else {
            self.take_disc().err()
        };
        if !ejected && problem.is_none() {
            return Ok(());
        }
        self.log_line(LogEvent::DiscEjected);
        loop {
            // Nothing new can be learned from this disc until it has been taken out.
            let refused = problem
                .as_ref()
                .is_some_and(|problem| problem.code != BurnErrorCode::NoDisc);
            self.handle.update(|state| {
                state.status = BurnStatus::NeedsDisc;
                state.can_cancel = true;
                state.disc_problem = problem.take();
                state.progress = None;
                state.seconds_left = None;
                true
            });
            let returned = self.wait_for_return(refused);
            self.handle.update(|state| {
                state.status = BurnStatus::Running;
                state.disc_problem = None;
                true
            });
            if !returned {
                return Err(self.cancelled());
            }
            self.enter(BurnPhase::Checking);
            match self.take_disc() {
                Ok(()) => break,
                Err(_) if self.handle.is_cancelled() => return Err(self.cancelled()),
                Err(err) => problem = Some(err),
            }
        }
        self.log_line(LogEvent::DiscReturned);
        Ok(())
    }

    /// Blocks until a disc is put in, or the user says there is one. `false` if they cancelled.
    /// A `refused` disc has to come out first.
    fn wait_for_return(&mut self, mut refused: bool) -> bool {
        loop {
            let told = self.handle.wait_for_user(DISC_POLL);
            if self.handle.is_cancelled() {
                return false;
            }
            if told {
                return true;
            }
            let present = self.find_disc(Duration::ZERO).is_some();
            if present && !refused {
                // Pressing Continue at the same moment says nothing about a later disc.
                self.handle.wait_for_user(Duration::ZERO);
                return !self.handle.is_cancelled();
            }
            if !present && refused {
                refused = false;
                self.handle.update(|state| {
                    state.disc_problem = None;
                    true
                });
            }
        }
    }

    fn cancelled(&self) -> BurnError {
        early_failure(BurnErrorCode::Cancelled, "The burn was cancelled.")
    }

    /// Finds the drive with the disc back in, and makes sure it can be burned.
    fn take_disc(&mut self) -> Result<(), BurnError> {
        let mut attempt = 1;
        loop {
            let drive_id = self.find_disc(DISC_WAIT).ok_or_else(|| {
                early_failure(BurnErrorCode::NoDisc, "There is no disc in the drive.")
            })?;
            // Even if the disc is no good: it is ejected by this id.
            self.move_to(drive_id);
            let checked = self
                .burner
                .check(&self.drive_id)
                .and_then(|report| BurnerCheck::new(&report));
            match checked {
                Ok(_) => return Ok(()),
                // The system may still be looking at a disc that was only just put in.
                Err(err)
                    if err.retry != RetryHint::NewDisc
                        && attempt < READ_ATTEMPTS
                        && !self.handle.is_cancelled() =>
                {
                    log_debug(format!("The disc can't be checked yet: {err}"));
                }
                Err(err) => return Err(err),
            }
            attempt += 1;
            self.burner.pause(READ_RETRY);
        }
    }

    fn find_disc(&mut self, limit: Duration) -> Option<String> {
        let name = self.handle.snapshot().drive_name;
        self.burner
            .find_disc(&self.drive_id, &name, limit, &self.handle.cancel)
    }

    /// Reads the finished disc back. The disc is burned by now, so nothing in here fails the job,
    /// and cancelling only skips the rest.
    fn verify(
        &mut self,
        disc: &PreparedDisc,
        album: &CdTextAlbum,
        text: &EncodedCdText,
        mode: BurnMode,
    ) -> Verification {
        self.handle.forget_late_cancel();
        self.enter(BurnPhase::Verifying);
        let mut verification = Verification {
            track_list: Check::Unreadable,
            cd_text: Check::Skipped,
            audio: Check::Skipped,
        };
        let found = match self.read_disc() {
            Ok(found) => found,
            Err(check) => {
                verification.track_list = check;
                return verification;
            }
        };
        let expected = expected_tracks(&disc.layout, mode);
        verification.track_list = check_track_list(&found, &expected);
        if mode == BurnMode::GaplessWithCdText {
            verification.cd_text = self.verify_text(album, &text.changes);
        }
        if self.request.verify_audio && verification.track_list == Check::Passed {
            verification.audio = self.verify_audio(disc, &expected);
        }
        verification
    }

    /// The disc, once the system has got to know it. A blank one is what it was before the burn.
    /// Without one, what to say about it.
    fn read_disc(&mut self) -> Result<CdDisc, Check> {
        /// A good disc can take a moment. After this many failures, giving up is no reason to
        /// call it fine.
        const SUSPICIOUS: u32 = 2;
        for attempt in 0..READ_ATTEMPTS {
            if attempt > 0 {
                self.burner.pause(READ_RETRY);
            }
            if self.handle.is_cancelled() {
                return Err(if attempt < SUSPICIOUS {
                    Check::Skipped
                } else {
                    Check::Unreadable
                });
            }
            let Some(drive_id) = self.find_disc(DISC_WAIT) else {
                // Not there, or not waited for.
                return Err(if self.handle.is_cancelled() && attempt < SUSPICIOUS {
                    Check::Skipped
                } else {
                    Check::Unreadable
                });
            };
            self.move_to(drive_id);
            match self.burner.read_disc(&self.drive_id) {
                Ok(Some(disc)) if disc.state == CdDiscState::Audio => return Ok(disc),
                Ok(_) => {}
                Err(err) => log_debug(format!("The new disc can't be read yet: {err}")),
            }
        }
        Err(Check::Unreadable)
    }

    fn verify_text(&mut self, album: &CdTextAlbum, changes: &[CdTextChange]) -> Check {
        const ATTEMPTS: u32 = 3;
        let mut check = Check::Unreadable;
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                self.burner.pause(READ_RETRY);
            }
            let read = self.burner.read_text(&self.drive_id).unwrap_or_else(|err| {
                log_debug(format!("CD-Text can't be read yet: {err}"));
                None
            });
            check = check_cd_text(read.as_ref(), album, changes);
            if matches!(check, Check::Passed | Check::Skipped) {
                break;
            }
            if self.handle.is_cancelled() {
                // Text that was read and is wrong stays wrong.
                return match check {
                    Check::Failed => Check::Failed,
                    _ => Check::Skipped,
                };
            }
        }
        check
    }

    fn verify_audio(&mut self, disc: &PreparedDisc, expected: &[verify::ExpectedTrack]) -> Check {
        let (handle, start) = (self.handle, self.start);
        self.pace.restart();
        let pace = &mut self.pace;
        let (burner, drive_id) = (&mut *self.burner, &self.drive_id);
        let mut read = |number| burner.read_track(drive_id, number);
        let mut keep_going = |done: f64| {
            handle.update(|state| {
                state.advance(done, start.elapsed(), pace);
                true
            });
            !handle.is_cancelled()
        };
        match check_audio(&disc.pcm_path, expected, &mut read, &mut keep_going) {
            Ok((check, comparison)) => {
                activity_log::log(
                    LogLevel::Info,
                    LOG_DOMAIN,
                    "Compared the disc's audio with the prepared audio",
                    Some(json!({
                        "result": check,
                        "readOffsetFrames": comparison.offset,
                        "comparedFrames": comparison.compared,
                        "differentFrames": comparison.different,
                    })),
                );
                check
            }
            Err(err) => {
                activity_log::log(
                    LogLevel::Warn,
                    LOG_DOMAIN,
                    format!("Couldn't read the disc's audio back: {err}"),
                    None,
                );
                Check::Unreadable
            }
        }
    }

    fn enter(&mut self, phase: BurnPhase) {
        let at = self.start.elapsed();
        self.handle
            .update(|state| state.apply(BurnEvent::Phase { phase }, at, &mut self.pace));
    }

    fn log_line(&self, event: LogEvent) {
        let at = self.start.elapsed();
        self.handle.update(|state| {
            state.push_log(at, event);
            true
        });
    }

    fn log_start(&self) {
        let state = self.handle.snapshot();
        activity_log::log(
            LogLevel::Info,
            LOG_DOMAIN,
            format!(
                "Burning {} tracks on {}",
                state.track_count, state.drive_name
            ),
            Some(json!({
                "driveId": state.drive_id,
                "testFirst": self.request.test_first,
                "verifyAudio": self.request.verify_audio,
                "speed": self.request.speed,
            })),
        );
    }

    fn finish(&mut self, result: Result<Verification, BurnError>) {
        match &result {
            Ok(verification) if verification.passed() => {
                log_result(LogLevel::Info, "The disc is burned", verification);
            }
            Ok(verification) => log_result(
                LogLevel::Warn,
                "The disc is burned, but it isn't all as it should be",
                verification,
            ),
            Err(err) if err.code == BurnErrorCode::Cancelled => {
                log_result(LogLevel::Info, "The burn was cancelled", err);
            }
            Err(err) => log_result(LogLevel::Error, &err.message, err),
        }
        let at = self.start.elapsed();
        self.handle.update(|state| {
            state.progress = None;
            state.seconds_left = None;
            state.buffer = None;
            state.cancelling = false;
            state.can_cancel = false;
            state.cancel_spoils_disc = false;
            state.disc_problem = None;
            match result {
                Ok(verification) => {
                    state.status = BurnStatus::Finished;
                    state.verification = Some(verification);
                    state.push_log(at, LogEvent::Verified(verification));
                }
                Err(err) => {
                    state.status = if err.code == BurnErrorCode::Cancelled {
                        BurnStatus::Cancelled
                    } else {
                        BurnStatus::Failed
                    };
                    state.error = Some(err.clone());
                    state.push_log(at, LogEvent::Error(err));
                }
            }
            true
        });
    }
}

/// With the real lengths known, catch a disc that is too short before the drive is taken over.
fn check_length(report: &DriveReport, disc: &PreparedDisc) -> Result<(), BurnError> {
    let (mode, _) = choose_mode(report, true)
        .map_err(|refusal| early_failure(refusal.code, refusal.message))?;
    let needed = sectors_needed(mode, &disc.layout);
    match report.disc.capacity_sectors {
        Some(capacity) if needed > capacity => Err(failure(
            BurnPhase::PreparingAudio,
            BurnErrorCode::TooLong,
            format!(
                "The disc holds {} but this burn needs {}.",
                minutes(capacity),
                minutes(needed)
            ),
        )),
        _ => Ok(()),
    }
}

fn log_debug(message: String) {
    activity_log::log(LogLevel::Debug, LOG_DOMAIN, message, None);
}

fn log_result(level: LogLevel, message: &str, details: &impl Serialize) {
    let details = serde_json::to_value(details).ok();
    activity_log::log(level, LOG_DOMAIN, message, details);
}

fn log_event(event: &BurnEvent) {
    match event {
        // The burn's own log puts these in the activity log, once each.
        BurnEvent::Phase { .. } | BurnEvent::Downgrade(_) | BurnEvent::Speed { .. } => {}
        BurnEvent::Command {
            name, cdb, result, ..
        } => {
            // A burn sends tens of thousands of these; only a failure says anything.
            const ROUTINE: [&str; 3] = ["2A", "5C", "00"];
            let routine = ROUTINE.iter().any(|opcode| cdb.starts_with(opcode));
            if !routine || !result.starts_with("ok") {
                log_debug(format!("{name} [{cdb}]: {result}"));
            }
        }
        BurnEvent::Progress { .. } | BurnEvent::Buffer { .. } | BurnEvent::Error(_) => {}
    }
}
