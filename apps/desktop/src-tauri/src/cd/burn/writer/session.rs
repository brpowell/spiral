//! One conversation with a drive: sends commands, traces them, and knows where the burn is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::clock::Clock;
use super::commands;
use super::connection::{CommandError, DataPhase, DriveConnection, SenseData};
use super::error::{BurnError, BurnErrorCode, Position};
use super::events::{BurnEvent, BurnPhase};

pub(super) struct Session<'a> {
    connection: &'a mut dyn DriveConnection,
    pub clock: &'a dyn Clock,
    sink: &'a mut dyn FnMut(BurnEvent),
    cancel: &'a AtomicBool,
    trace: bool,
    writing: bool,
    expects_new_disc: bool,
    at: Position,
}

/// Notices in a row before a command counts as failed.
const MAX_NOTICES: u32 = 5;

/// Whether to stop waiting when the user cancels. Once all data is sent, finishing is quicker
/// and safer than stopping.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cancel {
    Allowed,
    Ignored,
}

impl<'a> Session<'a> {
    pub fn new(
        connection: &'a mut dyn DriveConnection,
        clock: &'a dyn Clock,
        sink: &'a mut dyn FnMut(BurnEvent),
        cancel: &'a AtomicBool,
        trace: bool,
    ) -> Self {
        Self {
            connection,
            clock,
            sink,
            cancel,
            trace,
            writing: false,
            expects_new_disc: false,
            at: Position {
                phase: BurnPhase::Checking,
                sector: None,
                disc_spoiled: false,
            },
        }
    }

    pub fn emit(&mut self, event: BurnEvent) {
        (self.sink)(event);
    }

    /// Report `phase` unless it is the current one.
    pub fn enter(&mut self, phase: BurnPhase) {
        if self.at.phase != phase {
            self.at.phase = phase;
            self.emit(BurnEvent::Phase { phase });
        }
    }

    pub fn phase(&self) -> BurnPhase {
        self.at.phase
    }

    pub fn set_sector(&mut self, sector: Option<i32>) {
        self.at.sector = sector;
    }

    /// The drive has begun to work on a write, even if it hasn't taken any data yet.
    pub fn started_writing(&mut self) {
        self.writing = true;
    }

    /// Data went to the drive, or may have.
    pub fn spoil_disc(&mut self) {
        self.at.disc_spoiled = true;
    }

    /// Whether the drive may be in the middle of writing.
    pub fn is_writing(&self) -> bool {
        self.writing
    }

    /// From here on, a disc being announced as new is the one we just finished.
    pub fn expect_new_disc(&mut self) {
        self.expects_new_disc = true;
    }

    pub fn fail(&self, error: &CommandError) -> BurnError {
        BurnError::from_command(error, self.at)
    }

    pub fn error(&self, code: BurnErrorCode, message: impl Into<String>) -> BurnError {
        BurnError::new(code, message, self.at)
    }

    pub fn check_cancelled(&self) -> Result<(), BurnError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(self.error(BurnErrorCode::Cancelled, "The burn was cancelled."));
        }
        Ok(())
    }

    pub fn max_transfer_bytes(&self) -> usize {
        self.connection.max_transfer_bytes()
    }

    /// Send one command. Recovered errors count as success.
    pub fn command(
        &mut self,
        cdb: &[u8],
        mut data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let full = match &data {
            DataPhase::None => 0,
            DataPhase::In(buf) => buf.len(),
            DataPhase::Out(buf) => buf.len(),
        };
        let mut notices = 0;
        loop {
            match self.traced(cdb, data.reborrow(), timeout) {
                Err(CommandError::Sense(sense)) if sense.is_success() => return Ok(full),
                Err(CommandError::Sense(sense))
                    if self.is_notice(&sense) && notices < MAX_NOTICES =>
                {
                    notices += 1;
                }
                other => return other,
            }
        }
    }

    /// The drive had something harmless to say and dropped the command to say it, so the command
    /// was not run and can be sent again.
    fn is_notice(&self, sense: &SenseData) -> bool {
        if sense.deferred {
            return sense.is_late_success();
        }
        match (sense.key, sense.asc) {
            // Parameters changed.
            (6, 0x2A) => true,
            // The medium may have changed.
            (6, 0x28) => self.expects_new_disc,
            _ => false,
        }
    }

    fn traced(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError> {
        let start = self.clock.now();
        let result = self.connection.execute(cdb, data, timeout);
        if self.trace {
            let micros = (self.clock.now() - start).as_micros() as u64;
            self.emit(BurnEvent::Command {
                name: commands::command_name(cdb[0]),
                cdb: cdb
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                result: match &result {
                    Ok(bytes) => format!("ok, {bytes} bytes"),
                    Err(err) => err.to_string(),
                },
                micros,
            });
        }
        result
    }

    /// Send a command the burn can do without: the drive may refuse it, but nothing worse.
    pub fn optional_command(&mut self, cdb: &[u8], timeout: Duration) -> Result<(), BurnError> {
        match self.command(cdb, DataPhase::None, timeout) {
            Err(err) if !err.is_rejection() => Err(self.fail(&err)),
            _ => Ok(()),
        }
    }

    /// Wait for the drive to be ready for the next command, calling `tick` while it isn't.
    ///
    /// Notices that the medium changed or the drive was reset are expected, once each, when
    /// `forgive_attention` is set: right after a disc was inserted, or after a finished burn.
    pub fn wait_ready(
        &mut self,
        limit: Duration,
        cancel: Cancel,
        forgive_attention: bool,
        tick: &mut dyn FnMut(&mut Self) -> Result<(), BurnError>,
    ) -> Result<(), BurnError> {
        const POLL: Duration = Duration::from_millis(250);
        const MAX_ATTENTIONS: u32 = 5;
        let start = self.clock.now();
        let mut attentions = 0;
        loop {
            if cancel == Cancel::Allowed {
                self.check_cancelled()?;
            }
            let result = self.command(
                &commands::test_unit_ready(),
                DataPhase::None,
                Duration::from_secs(20),
            );
            let Err(err) = result else { return Ok(()) };
            let attention = err.sense().is_some_and(|sense| sense.key == 6);
            if attention && forgive_attention && attentions < MAX_ATTENTIONS {
                attentions += 1;
                continue;
            }
            if !err.is_busy() {
                return Err(self.fail(&err));
            }
            if self.clock.now() - start > limit {
                return Err(self.fail(&CommandError::Timeout));
            }
            tick(self)?;
            self.clock.sleep(POLL);
        }
    }
}
