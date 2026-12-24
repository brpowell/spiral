//! What a burn looks like from outside: one snapshot that the burn screen and the toasts share.

use std::time::Duration;

use serde::Serialize;

use super::verify::Verification;
use crate::activity_log::{self, LogLevel};
use crate::cd::burn::writer::error::BurnError;
use crate::cd::burn::writer::events::{BurnEvent, BurnPhase, Downgrade};
use crate::cd::cd_text_encode::CdTextChange;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BurnStatus {
    Running,
    /// The drive pushed the disc out after the test burn. Waits until the user has put it back.
    NeedsDisc,
    /// The disc is burned; [`BurnState::verification`] tells whether it is as it should be.
    Finished,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BurnPass {
    /// With the laser off.
    Test,
    Burn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferLevel {
    pub drive_percent: Option<u8>,
    pub our_percent: u8,
}

/// Units of 1000 bytes/s; 1x is 176.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnSpeed {
    pub requested: Option<u16>,
    pub actual: u32,
}

impl BurnSpeed {
    /// As drives are labelled, 1x being real time.
    fn times(self) -> u32 {
        (f64::from(self.actual) / 176.4).round() as u32
    }
}

/// A line of the burn's log. It goes to the activity log; the tests read it here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LogEvent {
    Pass { pass: BurnPass },
    Phase { phase: BurnPhase },
    Speed(BurnSpeed),
    Downgrade(Downgrade),
    UnderrunPauses { count: u32 },
    DiscEjected,
    DiscReturned,
    Error(BurnError),
    Verified(Verification),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    /// Milliseconds since the burn was started.
    pub at_ms: u64,
    pub event: LogEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnState {
    pub id: String,
    /// The drive's id, which can change while it works.
    pub drive_id: String,
    pub drive_name: String,
    pub disc_title: String,
    pub track_count: usize,
    pub test_first: bool,
    pub verify_audio: bool,
    pub status: BurnStatus,
    pub pass: BurnPass,
    pub phase: BurnPhase,
    /// Share of the current step that is done, 0 to 1. `None` when that can't be told.
    pub progress: Option<f64>,
    /// How long the current step is likely to take from here.
    pub seconds_left: Option<u32>,
    pub buffer: Option<BufferLevel>,
    pub underrun_pauses: u32,
    pub speed: Option<BurnSpeed>,
    pub downgrades: Vec<Downgrade>,
    pub text_changes: Vec<CdTextChange>,
    /// The user asked to stop, and the drive is winding down.
    pub cancelling: bool,
    /// Too late to stop: the drive is closing the disc.
    pub can_cancel: bool,
    /// Stopping now makes the disc unusable.
    pub cancel_spoils_disc: bool,
    /// Why the disc the user put back can't be used, while waiting for the right one.
    pub disc_problem: Option<BurnError>,
    pub error: Option<BurnError>,
    pub verification: Option<Verification>,
    /// Not for the burn screen: it reads in the activity log.
    #[serde(skip)]
    pub log: Vec<LogLine>,
}

impl BurnState {
    pub fn is_active(&self) -> bool {
        matches!(self.status, BurnStatus::Running | BurnStatus::NeedsDisc)
    }

    /// Take in what the writer (or the job itself) reports, `at` being the time since the start.
    /// Returns whether that is news, as opposed to a gauge that moved a little.
    pub fn apply(&mut self, event: BurnEvent, at: Duration, pace: &mut Pace) -> bool {
        match event {
            BurnEvent::Phase { phase } => {
                if !(is_writing(phase) && is_writing(self.phase)) {
                    self.set_progress(None);
                    pace.restart();
                }
                self.phase = phase;
                if !is_writing(phase) {
                    self.buffer = None;
                }
                self.update_cancel();
                self.push_log(at, LogEvent::Phase { phase });
            }
            BurnEvent::Progress { written, total } => {
                let progress = f64::from(written) / f64::from(total.max(1));
                self.advance(progress, at, pace);
                return false;
            }
            BurnEvent::Buffer {
                drive_percent,
                our_percent,
                underrun_pauses,
            } => {
                self.buffer = Some(BufferLevel {
                    drive_percent,
                    our_percent,
                });
                if underrun_pauses <= self.underrun_pauses {
                    return false;
                }
                self.underrun_pauses = underrun_pauses;
                self.push_log(
                    at,
                    LogEvent::UnderrunPauses {
                        count: underrun_pauses,
                    },
                );
            }
            BurnEvent::Speed { requested, actual } => {
                let speed = BurnSpeed { requested, actual };
                let before = self.speed.replace(speed);
                // Drives report the speed of the moment, which is never quite the same.
                if before.is_some_and(|before| before.times() == speed.times()) {
                    return false;
                }
                self.push_log(at, LogEvent::Speed(speed));
            }
            BurnEvent::Downgrade(downgrade) => {
                // The real burn repeats what the test burn already said.
                if self.downgrades.contains(&downgrade) {
                    return false;
                }
                self.downgrades.push(downgrade.clone());
                self.push_log(at, LogEvent::Downgrade(downgrade));
            }
            // Logged when the job ends with it.
            BurnEvent::Error(_) | BurnEvent::Command { .. } => return false,
        }
        true
    }

    /// The current step is this far along.
    pub fn advance(&mut self, progress: f64, at: Duration, pace: &mut Pace) {
        self.set_progress(Some(progress.clamp(0.0, 1.0)));
        self.seconds_left = pace.seconds_left(progress, at);
    }

    fn set_progress(&mut self, progress: Option<f64>) {
        self.progress = progress;
        self.seconds_left = None;
    }

    pub fn start_pass(&mut self, pass: BurnPass, at: Duration) {
        self.pass = pass;
        self.phase = BurnPhase::Checking;
        self.underrun_pauses = 0;
        self.update_cancel();
        self.push_log(at, LogEvent::Pass { pass });
    }

    fn update_cancel(&mut self) {
        let real = self.pass == BurnPass::Burn;
        self.can_cancel = !matches!(self.phase, BurnPhase::LeadOut | BurnPhase::Finishing);
        self.cancel_spoils_disc = real
            && (is_writing(self.phase)
                || matches!(self.phase, BurnPhase::Calibrating | BurnPhase::Finishing));
    }

    pub fn push_log(&mut self, at: Duration, event: LogEvent) {
        log_to_activity(&event, self.pass);
        self.log.push(LogLine {
            at_ms: at.as_millis() as u64,
            event,
        });
    }
}

/// The ending has its own entry, with the details: see the job's `finish`.
fn log_to_activity(event: &LogEvent, pass: BurnPass) {
    let test = pass == BurnPass::Test;
    let (level, message) = match event {
        LogEvent::Pass {
            pass: BurnPass::Test,
        } => (LogLevel::Info, "Test burn, with the laser off".to_string()),
        LogEvent::Pass {
            pass: BurnPass::Burn,
        } => (LogLevel::Info, "Burning the disc".to_string()),
        LogEvent::Phase { phase } => (LogLevel::Info, phase_text(*phase, test)),
        LogEvent::Speed(speed) => (
            LogLevel::Info,
            match speed.requested {
                None => format!("Writing at {}x, the drive's maximum", speed.times()),
                Some(_) => format!("Writing at {}x", speed.times()),
            },
        ),
        LogEvent::Downgrade(downgrade) => (LogLevel::Warn, downgrade.message.clone()),
        LogEvent::UnderrunPauses { count } => (
            LogLevel::Warn,
            format!("The drive waited for audio {count} times without spoiling the disc"),
        ),
        LogEvent::DiscEjected => (
            LogLevel::Info,
            "The drive pushed the disc out; waiting for it to be put back".to_string(),
        ),
        LogEvent::DiscReturned => (LogLevel::Info, "The disc is back in the drive".to_string()),
        LogEvent::Error(_) | LogEvent::Verified(_) => return,
    };
    activity_log::log(level, "cd", message, None);
}

fn phase_text(phase: BurnPhase, test: bool) -> String {
    match phase {
        BurnPhase::Checking => "Checking the drive and the disc".to_string(),
        BurnPhase::PreparingAudio => "Preparing the audio".to_string(),
        BurnPhase::Calibrating => "Calibrating the laser".to_string(),
        BurnPhase::LeadIn if test => "Test writing the lead-in".to_string(),
        BurnPhase::LeadIn => "Writing the lead-in".to_string(),
        BurnPhase::Track { number, of } if test => format!("Test writing track {number} of {of}"),
        BurnPhase::Track { number, of } => format!("Writing track {number} of {of}"),
        BurnPhase::LeadOut if test => "Test writing the lead-out".to_string(),
        BurnPhase::LeadOut => "Writing the lead-out".to_string(),
        BurnPhase::Finishing if test => "Finishing the test".to_string(),
        BurnPhase::Finishing => "Closing the disc".to_string(),
        BurnPhase::Verifying => "Reading the disc back".to_string(),
    }
}

/// The phases that share one progress count.
fn is_writing(phase: BurnPhase) -> bool {
    matches!(
        phase,
        BurnPhase::LeadIn | BurnPhase::Track { .. } | BurnPhase::LeadOut
    )
}

/// Works out the time left from how fast the step went so far.
#[derive(Debug, Default)]
pub struct Pace {
    start: Option<(Duration, f64)>,
}

impl Pace {
    /// Anything sooner is a guess.
    const LEAST_TIME: Duration = Duration::from_secs(5);
    const LEAST_PROGRESS: f64 = 0.02;

    pub fn restart(&mut self) {
        self.start = None;
    }

    pub fn seconds_left(&mut self, progress: f64, at: Duration) -> Option<u32> {
        let (start, from) = *self.start.get_or_insert((at, progress));
        let (took, done) = (at.saturating_sub(start), progress - from);
        if took < Self::LEAST_TIME || done < Self::LEAST_PROGRESS {
            return None;
        }
        let left = took.as_secs_f64() / done * (1.0 - progress);
        Some(left.max(0.0).round() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_only_has_speeds_that_look_different() {
        let request = serde_json::from_value(serde_json::json!({
            "driveId": "disk6",
            "text": { "title": "", "performer": "", "tracks": [] },
            "groups": [],
            "testFirst": false,
            "verifyAudio": false,
            "speed": null,
            "shutdownReason": "",
        }));
        let mut state = super::super::first_state(&request.unwrap());
        for actual in [1411, 1420, 1390, 4234] {
            let event = BurnEvent::Speed {
                requested: None,
                actual,
            };
            state.apply(event, Duration::ZERO, &mut Pace::default());
        }
        assert_eq!(state.log.len(), 2);
        assert_eq!(state.speed.unwrap().actual, 4234);
    }

    #[test]
    fn the_time_left_follows_the_pace_so_far() {
        let mut pace = Pace::default();
        let at = Duration::from_secs;
        assert_eq!(pace.seconds_left(0.0, at(10)), None);
        assert_eq!(pace.seconds_left(0.1, at(12)), None, "too soon");
        assert_eq!(pace.seconds_left(0.25, at(35)), Some(75));
        assert_eq!(pace.seconds_left(1.0, at(110)), Some(0));
        pace.restart();
        assert_eq!(pace.seconds_left(0.5, at(200)), None);
    }

    #[test]
    fn its_log_goes_to_the_activity_log() {
        let track = LogEvent::Phase {
            phase: BurnPhase::Track { number: 2, of: 9 },
        };
        log_to_activity(&track, BurnPass::Test);
        log_to_activity(&track, BurnPass::Burn);
        // Other tests write to the same log at the same time.
        let messages: Vec<_> = activity_log::get_recent(500, Some("cd"))
            .into_iter()
            .map(|entry| entry.message)
            .collect();
        for message in ["Test writing track 2 of 9", "Writing track 2 of 9"] {
            assert!(messages.iter().any(|m| m == message), "{message}");
        }
    }
}
