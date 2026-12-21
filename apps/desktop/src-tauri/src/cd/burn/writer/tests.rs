//! Whole burns against the fake drive.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::capabilities::DiscReport;
use super::clock::Clock;
use super::commands as mmc;
use super::connection::{CommandError, DataPhase, SenseData};
use super::error::RetryHint;
use super::events::{DowngradeReason, DroppedFeature};
use super::fake::{FakeConfig, FakeDrive, Fault, LOST_STREAM};
use super::source::AUDIO_SECTOR_BYTES;
use super::*;
use crate::cd::burn::audio::layout::{plan_layout, PlannedTrack};
use crate::cd::cd_text_encode::{encode_cd_text, CdTextAlbum, CdTextTrack};
use crate::cd::platform::cd_text_packs::parse_cd_text_response;

const ISRC: &str = "USRC17607839";
const LEAD_IN_START: i32 = -11_634;
const WRITE_ERROR: SenseData = SenseData::new(3, 0x0C, 0x00);

/// Two gapless tracks, then a single one whose group starts part-way through a sector. Every
/// sample of the PCM file is different from its neighbours, silence included.
struct Fixture {
    plan: BurnPlan,
    pcm: Vec<u8>,
    _folder: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let track = |frames, isrc: Option<&str>| PlannedTrack {
            frames,
            isrc: isrc.map(str::to_string),
        };
        let layout = plan_layout(&[
            vec![
                track(300_123, Some("us-rc1-76-07839")),
                track(250_000, None),
            ],
            vec![track(200_000, Some("not an isrc"))],
        ])
        .unwrap();
        let pcm: Vec<u8> = (0..layout.total_bytes() as u32 / 4)
            .flat_map(|frame| frame.wrapping_mul(2_654_435_761).to_le_bytes())
            .collect();
        let folder = tempfile::tempdir().unwrap();
        let pcm_path = folder.path().join("disc.pcm");
        std::fs::write(&pcm_path, &pcm).unwrap();
        let text = |title: &str| CdTextTrack {
            title: title.to_string(),
            performer: "The Fakes".to_string(),
            ..Default::default()
        };
        let encoded = encode_cd_text(&CdTextAlbum {
            title: "Test Disc".to_string(),
            performer: "The Fakes".to_string(),
            tracks: vec![text("One"), text("Two"), text("Three")],
            ..Default::default()
        })
        .unwrap();
        Self {
            plan: BurnPlan {
                layout,
                pcm_path,
                cd_text_packs: encoded.packs,
                catalog_number: Some("012345678905".to_string()),
            },
            pcm,
            _folder: folder,
        }
    }

    fn sectors(&self, from: u32, to: u32) -> &[u8] {
        &self.pcm[from as usize * AUDIO_SECTOR_BYTES..to as usize * AUDIO_SECTOR_BYTES]
    }
}

struct Burned {
    fixture: Fixture,
    drive: FakeDrive,
    result: Result<BurnOutcome, BurnError>,
    events: Vec<BurnEvent>,
}

impl Burned {
    fn outcome(&self) -> &BurnOutcome {
        self.result.as_ref().unwrap()
    }

    /// The error, after checking that it was reported and the drive was left usable.
    fn error(&self) -> &BurnError {
        let error = self.result.as_ref().unwrap_err();
        assert_eq!(self.events.last(), Some(&BurnEvent::Error(error.clone())));
        error
    }

    fn phases(&self) -> Vec<BurnPhase> {
        let phase = |event: &BurnEvent| match event {
            BurnEvent::Phase { phase } => Some(*phase),
            _ => None,
        };
        self.events.iter().filter_map(phase).collect()
    }

    fn downgrades(&self) -> Vec<&Downgrade> {
        let mut downgrades = Vec::new();
        for event in &self.events {
            if let BurnEvent::Downgrade(downgrade) = event {
                downgrades.push(downgrade);
            }
        }
        downgrades
    }

    fn assert_session_matches_plan(&self) {
        assert!(
            self.drive.recording.audio == self.fixture.pcm,
            "the audio on the disc differs from the plan"
        );
    }

    fn assert_nothing_written(&self) {
        assert_eq!(self.drive.count(mmc::WRITE_10), 0);
        assert!(!self.drive.recording.burned);
    }
}

fn burn_with(config: FakeConfig, options: BurnOptions) -> Burned {
    burn_changed(config, options, |_| {})
}

fn burn_changed(
    config: FakeConfig,
    options: BurnOptions,
    change: impl FnOnce(&mut BurnPlan),
) -> Burned {
    let mut fixture = Fixture::new();
    change(&mut fixture.plan);
    let mut drive = FakeDrive::new(config);
    let clock = drive.clock.clone();
    let mut events = Vec::new();
    let result = burn_with_clock(
        &mut drive,
        &fixture.plan,
        &options,
        &AtomicBool::new(false),
        &mut |event| events.push(event),
        &clock,
    );
    Burned {
        fixture,
        drive,
        result,
        events,
    }
}

fn burn_faulty(fault: Fault) -> Burned {
    burn_with(
        FakeConfig {
            faults: vec![fault],
            ..Default::default()
        },
        BurnOptions::default(),
    )
}

fn sao_only() -> FakeConfig {
    FakeConfig {
        cd_text: false,
        ..Default::default()
    }
}

fn tao_only() -> FakeConfig {
    FakeConfig {
        session_at_once: false,
        cd_text: false,
        ..Default::default()
    }
}

const TEST_BURN: BurnOptions = BurnOptions {
    speed: None,
    test_burn: true,
    trace: false,
};

/// The packs in a lead-in, put back together from their six-bit symbols.
fn unpack(lead_in: &[u8]) -> Vec<u8> {
    lead_in
        .chunks_exact(4)
        .flat_map(|s| {
            assert!(s.iter().all(|symbol| *symbol < 64));
            let bits = s.iter().fold(0u32, |bits, s| bits << 6 | u32::from(*s));
            [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]
        })
        .collect()
}

fn msf(sector: u32) -> [u8; 3] {
    [
        (sector / 4500) as u8,
        (sector / 75 % 60) as u8,
        (sector % 75) as u8,
    ]
}

// --- One burn per row of the downgrade table -------------------------------------------------

#[test]
fn full_burn_is_gapless_with_cd_text() {
    let burned = burn_with(
        FakeConfig::default(),
        BurnOptions {
            speed: Some(7056),
            ..Default::default()
        },
    );
    assert_eq!(burned.outcome().mode, BurnMode::GaplessWithCdText);
    assert!(burned.outcome().downgrades.is_empty());
    burned.assert_session_matches_plan();

    // The cue sheet, entry by entry.
    let tracks = &burned.fixture.plan.layout.tracks;
    let [m1, s1, f1] = msf(tracks[1].start_sector);
    let [mp, sp, fp] = msf(tracks[2].start_sector - 150);
    let [m2, s2, f2] = msf(tracks[2].start_sector);
    let [ml, sl, fl] = msf(burned.fixture.plan.layout.total_sectors);
    assert_eq!(
        burned.drive.recording.cue,
        [
            *b"\x020012345",
            *b"\x02678905\0",
            [1, 0, 0, 0x41, 0, 0, 0, 0],
            *b"\x03\x01USRC17",
            *b"\x03\x01607839",
            [1, 1, 0, 0, 0, 0, 0, 0],
            [1, 1, 1, 0, 0, 0, 2, 0],
            [1, 2, 1, 0, 0, m1, s1, f1],
            [1, 3, 0, 0, 0, mp, sp, fp],
            [1, 3, 1, 0, 0, m2, s2, f2],
            [1, 0xAA, 1, 1, 0, ml, sl, fl],
        ]
    );

    // The lead-in: the packs over and over, from its first sector to the pregap.
    let lead_in = &burned.drive.recording.lead_in;
    assert_eq!(lead_in.len(), (-150 - LEAD_IN_START) as usize * 96);
    let packs = &burned.fixture.plan.cd_text_packs;
    let written = unpack(lead_in);
    assert!(written
        .chunks(packs.len())
        .all(|copy| packs.starts_with(copy)));
    let mut response = (packs.len() as u16 + 2).to_be_bytes().to_vec();
    response.extend([0, 0]);
    response.extend(&written[..packs.len()]);
    let text = parse_cd_text_response(&response);
    assert_eq!(text.album.as_deref(), Some("Test Disc"));
    assert_eq!(text.track_titles[&3], "Three");

    assert!(burned.drive.recording.burned && burned.drive.recording.closed);
    assert!(!burned.drive.locked);
    assert_eq!(burned.drive.speed_set, Some(7056));
    assert_eq!(burned.drive.calibrations, 1);
    // The drive closed the disc itself.
    assert_eq!(burned.drive.count(mmc::CLOSE_TRACK_SESSION), 0);
}

#[test]
fn without_cd_text_support_the_burn_is_still_gapless() {
    let burned = burn_with(sao_only(), BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::Gapless);
    burned.assert_session_matches_plan();
    assert!(burned.drive.recording.lead_in.is_empty());
    let lead_in = burned.drive.recording.cue[2];
    assert_eq!(lead_in, [1, 0, 0, 0x01, 0, 0, 0, 0]);
    let downgrades = burned.downgrades();
    assert_eq!(downgrades.len(), 1);
    assert_eq!(downgrades[0].dropped, [DroppedFeature::CdText]);
    assert_eq!(downgrades[0].reason, DowngradeReason::Unsupported);
}

#[test]
fn track_at_once_writes_each_track_without_losing_audio() {
    let burned = burn_with(tao_only(), BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::TrackAtOnce);
    assert_eq!(
        burned.downgrades()[0].dropped,
        [DroppedFeature::Gapless, DroppedFeature::CdText]
    );
    assert_eq!(burned.drive.count(mmc::SEND_CUE_SHEET), 0);

    let fixture = &burned.fixture;
    let layout = &fixture.plan.layout;
    let [first, second, third] = &layout.tracks[..] else {
        panic!("three tracks")
    };
    let recorded = &burned.drive.recording.tracks;
    assert_eq!(recorded.len(), 3);
    // Emptying the buffer between tracks is not running out of data.
    assert_eq!(burned.outcome().underrun_pauses, 0);
    assert!(recorded[0].audio == fixture.sectors(first.start_sector, second.start_sector));
    // Groups meet part-way through a sector, so one more sector goes with each side.
    let gap = third.start_sector - 150;
    assert!(recorded[1].audio == fixture.sectors(second.start_sector, gap + 1));
    assert!(recorded[2].audio == fixture.sectors(third.start_sector - 1, layout.total_sectors));

    assert_eq!(recorded[0].start, 0);
    let first_length = second.start_sector - first.start_sector;
    assert_eq!(recorded[1].start, first_length as i32 + 152);
    assert_eq!(&recorded[0].parameters[33..45], ISRC.as_bytes());
    assert_eq!(recorded[1].parameters[32..48], [0; 16]);
    assert_eq!(&recorded[2].parameters[17..30], b"0012345678905");
    assert!(burned.drive.recording.closed);
}

#[test]
fn emptying_the_buffer_between_tracks_is_not_an_underrun() {
    // Slow and small enough for the buffer to be seen both full and empty in a flush.
    let config = FakeConfig {
        sectors_per_second: 600,
        buffer_bytes: 1024 * 1024,
        ..tao_only()
    };
    let burned = burn_with(config, BurnOptions::default());
    assert_eq!(burned.outcome().underrun_pauses, 0);
}

#[test]
fn drives_and_discs_that_cant_be_burned_are_refused() {
    use BurnErrorCode as C;
    let config = FakeConfig::default;
    let read_only = FakeConfig {
        track_at_once: false,
        ..tao_only()
    };
    let with_disc = |disc_status, profile| FakeConfig {
        disc_status,
        profile,
        ..config()
    };
    let small = FakeConfig {
        capacity: 1000,
        ..config()
    };
    for (config, code) in [
        (read_only, C::DriveCantBurn),
        (with_disc(None, 0), C::NoDisc),
        (with_disc(Some(0x0E), 0x0009), C::DiscNotBlank),
        (with_disc(Some(0x05), 0x0009), C::DiscNotBlank),
        (with_disc(Some(0x1E), 0x000A), C::DiscNotBlank),
        (with_disc(Some(0x00), 0x0011), C::NotACd),
        (small, C::TooLong),
    ] {
        let burned = burn_with(config, BurnOptions::default());
        assert_eq!(burned.error().code, code);
        assert!(!burned.error().disc_spoiled);
        burned.assert_nothing_written();
        assert_eq!(burned.drive.count(mmc::MODE_SELECT_10), 0);
    }
}

#[test]
fn a_blank_cd_rw_is_burned() {
    let config = FakeConfig {
        disc_status: Some(0x10),
        profile: 0x000A,
        ..Default::default()
    };
    let burned = burn_with(config, BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::GaplessWithCdText);
}

#[test]
fn a_disc_without_text_loses_nothing_on_a_drive_without_cd_text() {
    let burned = burn_changed(sao_only(), BurnOptions::default(), |plan| {
        plan.cd_text_packs.clear();
    });
    assert_eq!(burned.outcome().mode, BurnMode::Gapless);
    assert!(burned.downgrades().is_empty());
}

#[test]
fn an_unknown_lead_in_start_drops_cd_text() {
    let config = FakeConfig {
        lead_in_start: None,
        ..Default::default()
    };
    let burned = burn_with(config, BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::Gapless);
    assert_eq!(
        burned.downgrades()[0].reason,
        DowngradeReason::LeadInUnknown
    );
    burned.assert_session_matches_plan();
}

// --- Falling back when the cue sheet is refused ----------------------------------------------

#[test]
fn a_refused_cd_text_cue_sheet_falls_back_to_no_cd_text() {
    let burned = burn_faulty(Fault::RejectCueSheet(1));
    assert_eq!(burned.outcome().mode, BurnMode::Gapless);
    assert_eq!(burned.outcome().downgrades.len(), 1);
    let downgrade = burned.downgrades()[0];
    assert_eq!(downgrade.reason, DowngradeReason::CueSheetRejected);
    assert_eq!(downgrade.dropped, [DroppedFeature::CdText]);
    assert_eq!(downgrade.sense, Some(SenseData::new(5, 0x26, 0)));
    assert!(burned.drive.recording.lead_in.is_empty());
    burned.assert_session_matches_plan();
}

#[test]
fn it_falls_back_only_once() {
    let burned = burn_faulty(Fault::RejectCueSheet(2));
    assert_eq!(burned.error().code, BurnErrorCode::CueSheetRejected);
    assert!(!burned.error().disc_spoiled);
    assert_eq!(burned.drive.count(mmc::SEND_CUE_SHEET), 2);
    burned.assert_nothing_written();
    assert!(!burned.drive.locked);
}

#[test]
fn a_refused_plain_cue_sheet_falls_back_to_track_at_once() {
    let config = FakeConfig {
        faults: vec![Fault::RejectCueSheet(1)],
        ..sao_only()
    };
    let burned = burn_with(config.clone(), BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::TrackAtOnce);
    assert_eq!(burned.downgrades()[1].dropped, [DroppedFeature::Gapless]);
    assert_eq!(burned.drive.recording.tracks.len(), 3);
    assert_eq!(
        &burned.drive.recording.tracks[0].parameters[33..45],
        ISRC.as_bytes()
    );

    let no_track_at_once = FakeConfig {
        track_at_once: false,
        ..config
    };
    let burned = burn_with(no_track_at_once, BurnOptions::default());
    assert_eq!(burned.error().code, BurnErrorCode::CueSheetRejected);
    burned.assert_nothing_written();
}

const REFUSED_WRITE: SenseData = SenseData::new(5, 0x64, 0x00);

#[test]
fn a_refused_cd_text_lead_in_falls_back_to_no_cd_text() {
    for options in [BurnOptions::default(), TEST_BURN] {
        let config = FakeConfig {
            faults: vec![Fault::WriteFailsAt(LEAD_IN_START, REFUSED_WRITE)],
            ..Default::default()
        };
        let burned = burn_with(config, options);
        assert_eq!(burned.outcome().mode, BurnMode::Gapless);
        let [downgrade] = burned.downgrades()[..] else {
            panic!("one downgrade")
        };
        assert_eq!(downgrade.dropped, [DroppedFeature::CdText]);
        assert_eq!(downgrade.reason, DowngradeReason::LeadInRejected);
        assert_eq!(downgrade.sense, Some(REFUSED_WRITE));
        // The parameters and a cue sheet without CD-Text were sent again.
        assert_eq!(burned.drive.count(mmc::MODE_SELECT_10), 2);
        assert_eq!(burned.drive.count(mmc::SEND_CUE_SHEET), 2);
        assert_eq!(burned.drive.recording.cue[2][3], 0x01);
        assert!(burned.drive.recording.lead_in.is_empty());
        burned.assert_session_matches_plan();
    }
}

#[test]
fn a_refusal_after_an_accepted_write_never_falls_back() {
    for lba in [LEAD_IN_START + 200, -150, 100] {
        let burned = burn_faulty(Fault::WriteFailsAt(lba, REFUSED_WRITE));
        assert_eq!(burned.error().sense, Some(REFUSED_WRITE));
        assert!(burned.error().disc_spoiled);
        assert!(burned.downgrades().is_empty());
        assert_eq!(burned.drive.count(mmc::SEND_CUE_SHEET), 1);
    }
}

#[test]
fn a_refused_lead_in_is_the_only_fallback() {
    let config = FakeConfig {
        faults: vec![Fault::WriteFailsAt(LEAD_IN_START, REFUSED_WRITE)],
        ..Default::default()
    };
    let second_cue_sheet = Moment(mmc::SEND_CUE_SHEET, 2);
    let sense = SenseData::new(5, 0x26, 0);
    let burned = burn_interrupted(config, second_cue_sheet, mmc::SEND_CUE_SHEET, sense);
    assert_eq!(burned.error().code, BurnErrorCode::CueSheetRejected);
    assert_eq!(burned.downgrades().len(), 1);
    assert!(!burned.error().disc_spoiled);
    assert!(!burned.drive.recording.burned);
}

#[test]
fn refused_session_at_once_parameters_fall_back_to_track_at_once() {
    let refusal = SenseData::new(5, 0x26, 0);
    let config = |track_at_once| FakeConfig {
        track_at_once,
        faults: vec![Fault::CommandFails {
            opcode: mmc::MODE_SELECT_10,
            sense: refusal,
            times: 1,
        }],
        ..Default::default()
    };
    // Not to session-at-once without CD-Text: that takes the same parameters.
    let burned = burn_with(config(true), BurnOptions::default());
    assert_eq!(burned.outcome().mode, BurnMode::TrackAtOnce);
    assert_eq!(burned.drive.recording.tracks.len(), 3);
    let [downgrade] = burned.downgrades()[..] else {
        panic!("one downgrade")
    };
    assert_eq!(
        downgrade.dropped,
        [DroppedFeature::Gapless, DroppedFeature::CdText]
    );
    assert_eq!(downgrade.reason, DowngradeReason::ParametersRejected);
    assert_eq!(downgrade.sense, Some(refusal));

    let burned = burn_with(config(false), BurnOptions::default());
    assert_eq!(burned.error().code, BurnErrorCode::CommandRejected);
    assert!(!burned.error().disc_spoiled);
    burned.assert_nothing_written();
}

#[test]
fn only_a_refusal_falls_back() {
    let burned = burn_faulty(Fault::CommandFails {
        opcode: mmc::SEND_CUE_SHEET,
        sense: SenseData::new(4, 0x44, 0),
        times: 1,
    });
    assert_eq!(burned.error().code, BurnErrorCode::DriveFault);
    assert!(burned.downgrades().is_empty());
    burned.assert_nothing_written();
}

// --- Failures while writing ------------------------------------------------------------------

#[test]
fn a_write_error_stops_the_burn() {
    for (lba, phase) in [
        (LEAD_IN_START, BurnPhase::LeadIn),
        (LEAD_IN_START + 5000, BurnPhase::LeadIn),
        (900, BurnPhase::Track { number: 2, of: 3 }),
    ] {
        // A tiny buffer keeps the reported phase close to the sector being sent.
        let config = FakeConfig {
            buffer_bytes: 128 * 1024,
            faults: vec![Fault::WriteFailsAt(lba, WRITE_ERROR)],
            ..Default::default()
        };
        let burned = burn_with(config, BurnOptions::default());
        let error = burned.error();
        assert_eq!(error.code, BurnErrorCode::WriteFailed);
        assert_eq!(error.sense, Some(WRITE_ERROR));
        assert_eq!(error.phase, phase);
        assert!((lba - 128..=lba).contains(&error.sector.unwrap()));
        assert_eq!(error.retry, RetryHint::NewDiscOrLowerSpeed);
        assert!(error.disc_spoiled);
        assert!(burned.downgrades().is_empty());
        assert!(!burned.drive.locked);
        // Nothing is written after the failure.
        let last = |opcode| {
            burned
                .drive
                .opcodes
                .iter()
                .rposition(|&seen| seen == opcode)
        };
        assert!(last(mmc::WRITE_10) < last(mmc::SYNCHRONIZE_CACHE));
        assert!(!burned.drive.recording.closed);
    }
}

#[test]
fn a_write_error_in_track_at_once_stops_the_burn() {
    let config = FakeConfig {
        faults: vec![Fault::WriteFailsAt(700, WRITE_ERROR)],
        ..tao_only()
    };
    let burned = burn_with(config, BurnOptions::default());
    assert_eq!(burned.error().code, BurnErrorCode::WriteFailed);
    assert_eq!(burned.drive.recording.tracks.len(), 2);
    assert!(!burned.drive.recording.closed);
}

#[test]
fn losing_the_drive_mid_burn_stops_at_once() {
    let burned = burn_faulty(Fault::DropOutAt(500));
    let error = burned.error();
    assert_eq!(error.code, BurnErrorCode::DriveGone);
    assert_eq!(error.retry, RetryHint::CheckDrive);
    assert!(error.disc_spoiled);
    // No point in winding down a drive that isn't there.
    assert_eq!(burned.drive.count(mmc::SYNCHRONIZE_CACHE), 0);
}

#[test]
fn an_empty_buffer_pauses_a_protected_drive() {
    let burned = burn_faulty(Fault::HostStallAt(400, Duration::from_secs(5)));
    assert_eq!(burned.outcome().underrun_pauses, 1);
    assert_eq!(burned.drive.laser_pauses, 1);
    burned.assert_session_matches_plan();
    let reported = burned.events.iter().any(|event| {
        matches!(
            event,
            BurnEvent::Buffer {
                drive_percent: Some(0..5),
                underrun_pauses: 1,
                ..
            }
        )
    });
    assert!(reported);
}

#[test]
fn an_empty_buffer_ruins_the_disc_without_protection() {
    let config = FakeConfig {
        underrun_protection: false,
        faults: vec![Fault::HostStallAt(400, Duration::from_secs(5))],
        ..Default::default()
    };
    let burned = burn_with(config, BurnOptions::default());
    let error = burned.error();
    assert_eq!(error.code, BurnErrorCode::Underrun);
    assert_eq!(error.sense, Some(LOST_STREAM));
    assert!(error.disc_spoiled);
}

#[test]
fn a_drive_that_is_busy_forever_times_out() {
    let burned = burn_faulty(Fault::CommandFails {
        opcode: mmc::WRITE_10,
        sense: SenseData::new(2, 0x04, 0x08),
        times: u32::MAX,
    });
    assert_eq!(burned.error().code, BurnErrorCode::Timeout);
}

#[test]
fn write_errors_that_arrive_with_the_flush_are_not_missed() {
    for opcode in [mmc::SYNCHRONIZE_CACHE, mmc::TEST_UNIT_READY] {
        let burned = burn_interrupted(FakeConfig::default(), LAST_FLUSH, opcode, DEFERRED_ERROR);
        assert_eq!(burned.error().code, BurnErrorCode::WriteFailed);
        assert!(burned.error().disc_spoiled);
    }
}

#[test]
fn a_write_error_reported_to_the_buffer_poll_is_not_missed() {
    // While writing, and while the last data is flushed.
    for after in [Moment(mmc::WRITE_10, 60), LAST_FLUSH] {
        let burned = burn_interrupted(
            FakeConfig::default(),
            after,
            mmc::READ_BUFFER_CAPACITY,
            DEFERRED_ERROR,
        );
        let error = burned.error();
        assert_eq!(error.code, BurnErrorCode::WriteFailed);
        assert_eq!(error.sense, Some(DEFERRED_ERROR));
        assert!(error.disc_spoiled);
    }
}

#[test]
fn a_busy_buffer_poll_is_ignored() {
    let burned = burn_interrupted(
        FakeConfig::default(),
        Moment(mmc::WRITE_10, 60),
        mmc::READ_BUFFER_CAPACITY,
        SenseData::new(2, 0x04, 0x08),
    );
    burned.outcome();
    burned.assert_session_matches_plan();
}

#[test]
fn a_finished_disc_announced_as_new_is_not_a_failure() {
    for config in [FakeConfig::default(), tao_only()] {
        let last_flush = if config.session_at_once {
            LAST_FLUSH
        } else {
            // Two per track.
            Moment(mmc::SYNCHRONIZE_CACHE, 5)
        };
        let blocking = Moment(mmc::SYNCHRONIZE_CACHE, last_flush.1 + 1);
        for (after, opcode) in [
            (last_flush, mmc::TEST_UNIT_READY),
            (last_flush, mmc::READ_BUFFER_CAPACITY),
            (blocking, mmc::SYNCHRONIZE_CACHE),
        ] {
            let interrupt = |sense| burn_interrupted(config.clone(), after, opcode, sense);
            let burned = interrupt(SenseData::new(6, 0x28, 0));
            burned.outcome();
            assert!(burned.drive.recording.closed);

            // A reset loses what was in the buffer.
            let burned = interrupt(SenseData::new(6, 0x29, 0));
            assert_eq!(burned.error().code, BurnErrorCode::DriveReset);
        }
    }
}

#[test]
fn a_new_disc_notice_between_tracks_is_a_failure() {
    let burned = burn_interrupted(
        tao_only(),
        Moment(mmc::SYNCHRONIZE_CACHE, 1),
        mmc::TEST_UNIT_READY,
        SenseData::new(6, 0x28, 0),
    );
    assert_eq!(burned.error().code, BurnErrorCode::DiscChanged);
}

#[test]
fn a_busy_answer_to_a_flush_is_waited_out() {
    let blocking = Moment(mmc::SYNCHRONIZE_CACHE, 2);
    for after in [LAST_FLUSH, blocking] {
        for ascq in [0x07, 0x08] {
            let burned = burn_interrupted(
                FakeConfig::default(),
                after,
                mmc::SYNCHRONIZE_CACHE,
                SenseData::new(2, 0x04, ascq),
            );
            burned.outcome();
            burned.assert_session_matches_plan();
            assert!(burned.drive.recording.closed);
        }
    }
}

#[test]
fn a_late_recovered_error_doesnt_stop_the_burn() {
    for key in [0, 1] {
        let notice = SenseData {
            deferred: true,
            ..SenseData::new(key, 0x0C, 0x01)
        };
        let after = Moment(mmc::WRITE_10, 60);
        let burned = burn_interrupted(FakeConfig::default(), after, mmc::WRITE_10, notice);
        burned.outcome();
        // The interrupted write was sent again, so no sector is missing.
        burned.assert_session_matches_plan();
    }
}

const DEFERRED_ERROR: SenseData = SenseData {
    deferred: true,
    ..WRITE_ERROR
};

/// The nth command (from 1) with this opcode.
#[derive(Clone, Copy)]
struct Moment(u8, usize);

/// The immediate flush of a session-at-once burn.
const LAST_FLUSH: Moment = Moment(mmc::SYNCHRONIZE_CACHE, 1);

/// Burn on a drive that, from `after` on, answers the first `opcode` with `sense` instead of
/// running it.
fn burn_interrupted(config: FakeConfig, after: Moment, opcode: u8, sense: SenseData) -> Burned {
    let fixture = Fixture::new();
    let mut interrupted = Interrupted {
        drive: FakeDrive::new(config),
        after,
        interrupt: Some((opcode, sense)),
    };
    let clock = interrupted.drive.clock.clone();
    let mut events = Vec::new();
    let result = burn_with_clock(
        &mut interrupted,
        &fixture.plan,
        &BurnOptions::default(),
        &AtomicBool::new(false),
        &mut |event| events.push(event),
        &clock,
    );
    assert_eq!(
        interrupted.interrupt, None,
        "the drive was never interrupted"
    );
    Burned {
        fixture,
        drive: interrupted.drive,
        result,
        events,
    }
}

struct Interrupted {
    drive: FakeDrive,
    after: Moment,
    interrupt: Option<(u8, SenseData)>,
}

impl DriveConnection for Interrupted {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let Moment(opcode, nth) = self.after;
        // When both opcodes match, it is the nth command itself that is hit.
        let seen = self.drive.count(opcode) + usize::from(cdb[0] == opcode);
        if seen >= nth {
            if let Some((_, sense)) = self.interrupt.take_if(|(hit, _)| *hit == cdb[0]) {
                return Err(CommandError::Sense(sense));
            }
        }
        self.drive.execute(cdb, data, timeout)
    }
}

#[test]
fn a_failed_calibration_leaves_the_disc_unwritten() {
    let burned = burn_faulty(Fault::CommandFails {
        opcode: mmc::SEND_OPC_INFORMATION,
        sense: SenseData::new(3, 0x73, 0x03),
        times: 1,
    });
    let error = burned.error();
    assert_eq!(error.code, BurnErrorCode::Calibration);
    assert_eq!(error.phase, BurnPhase::Calibrating);
    assert!(!error.disc_spoiled);
    burned.assert_nothing_written();
}

#[test]
fn commands_a_drive_may_not_know_dont_stop_the_burn() {
    for opcode in [
        mmc::SEND_OPC_INFORMATION,
        mmc::SET_CD_SPEED,
        mmc::GET_PERFORMANCE,
        mmc::PREVENT_ALLOW_MEDIUM_REMOVAL,
    ] {
        let burned = burn_faulty(Fault::CommandFails {
            opcode,
            sense: SenseData::new(5, 0x20, 0),
            times: u32::MAX,
        });
        burned.outcome();
        burned.assert_session_matches_plan();
    }
}

#[test]
fn a_drive_that_hides_its_buffer_still_reports_progress() {
    let burned = burn_faulty(Fault::HidesBuffer);
    burned.assert_session_matches_plan();
    assert_eq!(burned.outcome().underrun_pauses, 0);
    assert_eq!(burned.drive.count(mmc::READ_BUFFER_CAPACITY), 1);
}

#[test]
fn a_buffer_that_never_reads_empty_doesnt_hold_up_the_finish() {
    let burned = burn_faulty(Fault::NeverEmpty);
    burned.assert_session_matches_plan();
    assert!(burned.drive.recording.closed);
    assert!(burned.drive.clock.now() < Duration::from_secs(60));
}

#[test]
fn a_new_disc_notice_is_expected_before_the_burn_but_not_during_it() {
    let attention = |opcode| Fault::CommandFails {
        opcode,
        sense: SenseData::new(6, 0x28, 0),
        times: 1,
    };
    burn_faulty(attention(mmc::TEST_UNIT_READY)).outcome();
    let burned = burn_faulty(attention(mmc::WRITE_10));
    assert_eq!(burned.error().code, BurnErrorCode::DiscChanged);
}

#[test]
fn an_open_session_is_closed() {
    let burned = burn_faulty(Fault::LeavesSessionOpen);
    burned.outcome();
    assert_eq!(burned.drive.count(mmc::CLOSE_TRACK_SESSION), 1);
    assert!(burned.drive.recording.closed);
}

#[test]
fn a_failed_close_is_reported() {
    let config = FakeConfig {
        faults: vec![Fault::CommandFails {
            opcode: mmc::CLOSE_TRACK_SESSION,
            sense: SenseData::new(3, 0x72, 0x01),
            times: 1,
        }],
        ..tao_only()
    };
    let burned = burn_with(config, BurnOptions::default());
    assert_eq!(burned.error().code, BurnErrorCode::FinishingFailed);
    assert_eq!(burned.error().phase, BurnPhase::Finishing);
}

// --- Test burns ------------------------------------------------------------------------------

#[test]
fn a_test_burn_sends_everything_and_changes_nothing() {
    for config in [FakeConfig::default(), sao_only(), tao_only()] {
        let burned = burn_with(config, TEST_BURN);
        assert!(burned.outcome().test_burn);
        assert!(!burned.drive.recording.burned);
        assert_eq!(burned.drive.calibrations, 0);
        assert_eq!(burned.drive.count(mmc::CLOSE_TRACK_SESSION), 0);
        if burned.outcome().mode == BurnMode::TrackAtOnce {
            assert_eq!(burned.drive.recording.tracks.len(), 3);
        } else {
            burned.assert_session_matches_plan();
        }
    }
}

/// Seen on an HL-DT-ST BP60NB10.
#[test]
fn a_drive_that_believes_the_test_burn_gets_its_disc_reloaded() {
    let burn = |faults, options| {
        let config = FakeConfig {
            faults,
            ..Default::default()
        };
        burn_with(config, options)
    };
    let fooled = burn(vec![Fault::BelievesTestBurn], TEST_BURN);
    assert!(fooled.outcome().ejected && fooled.drive.ejected);

    let failed = burn(
        vec![
            Fault::BelievesTestBurn,
            Fault::WriteFailsAt(400, WRITE_ERROR),
        ],
        TEST_BURN,
    );
    assert!(failed.result.is_err() && failed.drive.ejected);

    // Not when the drive knows better, and never after a real burn.
    let honest = burn(vec![], TEST_BURN);
    assert!(!honest.outcome().ejected && !honest.drive.ejected);
    let real = burn(vec![Fault::BelievesTestBurn], BurnOptions::default());
    assert!(!real.outcome().ejected && !real.drive.ejected);

    // Nor when the disc was refused for having something on it.
    let used = FakeConfig {
        disc_status: Some(0x01),
        ..Default::default()
    };
    let refused = burn_with(used, TEST_BURN);
    assert_eq!(refused.error().code, BurnErrorCode::DiscNotBlank);
    assert!(!refused.drive.ejected);
}

#[test]
fn a_failed_test_burn_doesnt_spoil_the_disc() {
    let config = FakeConfig {
        faults: vec![Fault::WriteFailsAt(400, WRITE_ERROR)],
        ..Default::default()
    };
    let burned = burn_with(config, TEST_BURN);
    assert!(!burned.error().disc_spoiled);
}

#[test]
fn a_test_burn_never_runs_with_the_laser_on() {
    let unsupported = FakeConfig {
        test_burn: false,
        ..Default::default()
    };
    let lying = FakeConfig {
        faults: vec![Fault::IgnoresTestBit],
        ..Default::default()
    };
    for config in [unsupported, lying] {
        let burned = burn_with(config, TEST_BURN);
        assert_eq!(burned.error().code, BurnErrorCode::TestBurnUnsupported);
        burned.assert_nothing_written();
        assert_eq!(burned.drive.calibrations, 0);
    }
}

// --- Events ----------------------------------------------------------------------------------

#[test]
fn phases_come_in_order() {
    let track = |number| BurnPhase::Track { number, of: 3 };
    for config in [FakeConfig::default(), sao_only(), tao_only()] {
        // 8x: at 40x these few seconds of audio go by between two looks at the drive.
        let config = FakeConfig {
            sectors_per_second: 600,
            ..config
        };
        let burned = burn_with(config, BurnOptions::default());
        assert_eq!(
            burned.phases(),
            [
                BurnPhase::Checking,
                BurnPhase::Calibrating,
                BurnPhase::LeadIn,
                track(1),
                track(2),
                track(3),
                BurnPhase::LeadOut,
                BurnPhase::Finishing,
            ]
        );
    }
}

#[test]
fn progress_follows_the_laser() {
    let burned = burn_with(FakeConfig::default(), BurnOptions::default());
    let progress: Vec<(u32, u32)> = burned
        .events
        .iter()
        .filter_map(|event| match event {
            BurnEvent::Progress { written, total } => Some((*written, *total)),
            _ => None,
        })
        .collect();
    let all = burned.fixture.plan.layout.total_sectors + (-150 - LEAD_IN_START) as u32;
    assert!(progress.len() > 10);
    assert!(progress.is_sorted());
    assert_eq!(progress[0], (0, all));
    assert_eq!(progress[progress.len() - 1], (all, all));

    // 40x is 3000 sectors/s, or 7056 kB/s.
    let speeds: Vec<u32> = burned
        .events
        .iter()
        .filter_map(|event| match event {
            BurnEvent::Speed { actual, .. } => Some(*actual),
            _ => None,
        })
        .collect();
    assert!(!speeds.is_empty());
    assert!(
        speeds.iter().all(|speed| (6500..7600).contains(speed)),
        "{speeds:?}"
    );
}

/// Seen on an HL-DT-ST BP60NB10: 996 slots of 2816 bytes, for lead-in and audio sectors alike.
#[test]
fn a_buffer_of_equal_slots_doesnt_hide_the_lead_in() {
    let config = FakeConfig {
        buffer_bytes: 996 * 2816,
        buffer_slot: Some(2816),
        ..Default::default()
    };
    let burned = burn_with(config, BurnOptions::default());
    let lead_in = (-150 - LEAD_IN_START) as u32;
    let during_lead_in = burned
        .events
        .iter()
        .take_while(|event| {
            !matches!(
                event,
                BurnEvent::Phase {
                    phase: BurnPhase::Track { .. }
                }
            )
        })
        .filter_map(|event| match event {
            BurnEvent::Progress { written, .. } => Some(*written),
            _ => None,
        })
        .max();
    assert!(during_lead_in.unwrap() > lead_in * 9 / 10);
    for event in &burned.events {
        if let BurnEvent::Speed { actual, .. } = event {
            assert!((6500..7600).contains(actual), "{actual}");
        }
    }
}

#[test]
fn commands_are_traced_only_when_asked() {
    let traced = |trace| {
        let options = BurnOptions {
            trace,
            ..Default::default()
        };
        let burned = burn_with(FakeConfig::default(), options);
        let commands = burned
            .events
            .iter()
            .filter(|event| matches!(event, BurnEvent::Command { .. }))
            .count();
        (commands, burned.drive.opcodes.len())
    };
    assert_eq!(traced(false).0, 0);
    let (commands, sent) = traced(true);
    assert_eq!(commands, sent);
}

#[test]
fn events_serialize_for_the_frontend() {
    let event = BurnEvent::Phase {
        phase: BurnPhase::Track { number: 2, of: 9 },
    };
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "kind": "phase",
            "phase": { "name": "track", "number": 2, "of": 9 },
        })
    );
    let event = BurnEvent::Buffer {
        drive_percent: None,
        our_percent: 100,
        underrun_pauses: 0,
    };
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "kind": "buffer",
            "drivePercent": null,
            "ourPercent": 100,
            "underrunPauses": 0,
        })
    );
}

// --- Cancelling, checking and bad plans ------------------------------------------------------

#[test]
fn cancelling_mid_burn_stops_writing() {
    let fixture = Fixture::new();
    let mut drive = FakeDrive::new(FakeConfig::default());
    let clock = drive.clock.clone();
    let cancel = AtomicBool::new(false);
    let error = burn_with_clock(
        &mut drive,
        &fixture.plan,
        &BurnOptions::default(),
        &cancel,
        &mut |event| {
            if matches!(event, BurnEvent::Progress { written, .. } if written > 2000) {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &clock,
    )
    .unwrap_err();
    assert_eq!(error.code, BurnErrorCode::Cancelled);
    assert!(error.disc_spoiled);
    assert!(!drive.locked);
    assert!(drive.recording.audio.len() < fixture.pcm.len());
}

#[test]
fn cancelling_before_the_burn_leaves_the_disc_alone() {
    let fixture = Fixture::new();
    let mut drive = FakeDrive::new(FakeConfig::default());
    let clock = drive.clock.clone();
    let error = burn_with_clock(
        &mut drive,
        &fixture.plan,
        &BurnOptions::default(),
        &AtomicBool::new(true),
        &mut |_| {},
        &clock,
    )
    .unwrap_err();
    assert_eq!(error.code, BurnErrorCode::Cancelled);
    assert!(!error.disc_spoiled);
    assert_eq!(drive.count(mmc::WRITE_10), 0);
}

/// Burn, cancelling as soon as `when` says so.
fn burn_cancelled(config: FakeConfig, when: impl Fn(&BurnEvent) -> bool) -> (FakeDrive, BurnError) {
    let fixture = Fixture::new();
    let mut drive = FakeDrive::new(config);
    let clock = drive.clock.clone();
    let cancel = AtomicBool::new(false);
    let error = burn_with_clock(
        &mut drive,
        &fixture.plan,
        &BurnOptions::default(),
        &cancel,
        &mut |event| {
            if when(&event) {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &clock,
    )
    .unwrap_err();
    assert_eq!(error.code, BurnErrorCode::Cancelled);
    assert!(!drive.locked);
    (drive, error)
}

#[test]
fn cancelling_before_the_first_write_doesnt_spoil_the_disc() {
    for config in [FakeConfig::default(), sao_only(), tao_only()] {
        // The lead-in phase starts once the audio is buffered, just before the first write.
        let (drive, error) = burn_cancelled(config, |event| {
            matches!(
                event,
                BurnEvent::Phase {
                    phase: BurnPhase::LeadIn
                }
            )
        });
        assert!(!error.disc_spoiled);
        assert_eq!(error.retry, RetryHint::SameDisc);
        assert_eq!(drive.count(mmc::WRITE_10), 0);
        // There is nothing to wind down either.
        assert_eq!(drive.count(mmc::SYNCHRONIZE_CACHE), 0);
    }
}

#[test]
fn cancelling_while_the_first_write_is_busy_winds_the_drive_down() {
    let config = FakeConfig {
        faults: vec![Fault::CommandFails {
            opcode: mmc::WRITE_10,
            sense: SenseData::new(2, 0x04, 0x08),
            times: u32::MAX,
        }],
        ..Default::default()
    };
    let progress = std::cell::Cell::new(0);
    let (drive, error) = burn_cancelled(config, |event| {
        if matches!(event, BurnEvent::Progress { .. }) {
            progress.set(progress.get() + 1);
        }
        progress.get() == 3
    });
    assert!(!error.disc_spoiled);
    assert_eq!(drive.count(mmc::SYNCHRONIZE_CACHE), 1);
}

#[test]
fn a_refused_first_write_doesnt_spoil_the_disc() {
    for (config, lba) in [(sao_only(), -150), (tao_only(), 0)] {
        let config = FakeConfig {
            faults: vec![Fault::WriteFailsAt(lba, REFUSED_WRITE)],
            ..config
        };
        let burned = burn_with(config, BurnOptions::default());
        assert_eq!(burned.error().sense, Some(REFUSED_WRITE));
        assert!(!burned.error().disc_spoiled);
        assert_eq!(burned.drive.count(mmc::WRITE_10), 1);
        assert_eq!(burned.drive.count(mmc::SYNCHRONIZE_CACHE), 0);
    }
}

#[test]
fn check_drive_reports_the_drive_and_disc() {
    let mut drive = FakeDrive::new(FakeConfig::default());
    let report = check_drive(&mut drive).unwrap();
    assert!(report.cd_text);
    assert!(report.session_at_once.unwrap().test_burn);
    assert_eq!(report.write_speeds, [7056, 4234, 1764]);
    assert_eq!(
        report.disc,
        DiscReport {
            is_cd: true,
            blank: true,
            rewritable: false,
            capacity_sectors: Some(359_849),
            manufacturer: Some("CMC Magnetics"),
            lead_in_start: Some(LEAD_IN_START),
        }
    );
    assert_eq!(drive.count(mmc::MODE_SELECT_10), 0);
}

#[test]
fn a_plan_that_doesnt_match_its_audio_is_refused() {
    let shorten = |plan: &mut BurnPlan| std::fs::write(&plan.pcm_path, [0; 100]).unwrap();
    let burned = burn_changed(FakeConfig::default(), BurnOptions::default(), shorten);
    assert_eq!(burned.error().code, BurnErrorCode::InvalidPlan);
    assert!(burned.drive.opcodes.is_empty());

    let lose = |plan: &mut BurnPlan| plan.pcm_path = Path::new("/nowhere.pcm").to_path_buf();
    let burned = burn_changed(FakeConfig::default(), BurnOptions::default(), lose);
    assert_eq!(burned.error().code, BurnErrorCode::Source);
}

#[test]
fn the_public_entry_point_is_behind_the_flag() {
    if cd_burning_available() {
        return;
    }
    let fixture = Fixture::new();
    let mut drive = FakeDrive::new(FakeConfig::default());
    let error = burn(
        &mut drive,
        &fixture.plan,
        &BurnOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(error.code, BurnErrorCode::Unavailable);
    assert!(drive.opcodes.is_empty());
}
