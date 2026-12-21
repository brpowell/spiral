//! The drive connection: the only part of the writer each platform provides.

use std::time::Duration;

use serde::Serialize;

/// Data that travels with a command.
pub enum DataPhase<'a> {
    None,
    /// Drive to host.
    In(&'a mut [u8]),
    /// Host to drive.
    Out(&'a [u8]),
}

impl DataPhase<'_> {
    pub fn reborrow(&mut self) -> DataPhase<'_> {
        match self {
            DataPhase::None => DataPhase::None,
            DataPhase::In(buf) => DataPhase::In(buf),
            DataPhase::Out(buf) => DataPhase::Out(buf),
        }
    }
}

/// Why a command failed, as the drive reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SenseData {
    /// Sense key (SK).
    pub key: u8,
    /// Additional sense code (ASC).
    pub asc: u8,
    /// Additional sense code qualifier (ASCQ).
    pub ascq: u8,
    /// The failure belongs to an earlier command whose data was still in the drive's buffer.
    pub deferred: bool,
}

impl SenseData {
    #[cfg(any(test, all(debug_assertions, feature = "fake-cd-drive")))]
    pub const fn new(key: u8, asc: u8, ascq: u8) -> Self {
        Self {
            key,
            asc,
            ascq,
            deferred: false,
        }
    }

    /// Parse the sense bytes a command returned, in fixed (70h/71h) or descriptor (72h/73h)
    /// format.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        let response = raw.first()? & 0x7F;
        let (key, asc, ascq) = match response {
            0x70 | 0x71 => (
                raw.get(2)?,
                raw.get(12).unwrap_or(&0),
                raw.get(13).unwrap_or(&0),
            ),
            0x72 | 0x73 => (raw.get(1)?, raw.get(2)?, raw.get(3)?),
            _ => return None,
        };
        Some(Self {
            key: key & 0x0F,
            asc: *asc,
            ascq: *ascq,
            deferred: response & 1 == 1,
        })
    }

    /// The command worked: "no sense" or "recovered error".
    pub fn is_success(&self) -> bool {
        self.key <= 1 && !self.deferred
    }

    /// A recovered error of an earlier command, which only interrupted this one.
    pub fn is_late_success(&self) -> bool {
        self.key <= 1 && self.deferred
    }

    /// The drive refused the command or its parameters without acting on them.
    pub fn is_rejection(&self) -> bool {
        self.key == 5 && !self.deferred
    }

    /// Not ready yet, but will be: becoming ready, operation or long write in progress.
    pub fn is_busy(&self) -> bool {
        self.key == 2 && self.asc == 0x04 && matches!(self.ascq, 0x01 | 0x07 | 0x08)
    }
}

impl std::fmt::Display for SenseData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:X}/{:02X}/{:02X}", self.key, self.asc, self.ascq)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// CHECK CONDITION, with what the drive said.
    Sense(SenseData),
    Timeout,
    /// The drive is no longer there.
    Gone,
    /// The operating system could not deliver the command.
    Transport(String),
}

impl CommandError {
    pub fn sense(&self) -> Option<SenseData> {
        match self {
            Self::Sense(sense) => Some(*sense),
            _ => None,
        }
    }

    pub fn is_rejection(&self) -> bool {
        self.sense().is_some_and(|sense| sense.is_rejection())
    }

    pub fn is_busy(&self) -> bool {
        self.sense().is_some_and(|sense| sense.is_busy())
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sense(sense) => write!(f, "sense {sense}"),
            Self::Timeout => write!(f, "timed out"),
            Self::Gone => write!(f, "drive gone"),
            Self::Transport(message) => write!(f, "transport error: {message}"),
        }
    }
}

/// A drive the writer has to itself for the whole burn.
pub trait DriveConnection {
    /// Send one command and wait for it to finish. Returns the bytes transferred.
    ///
    /// A CHECK CONDITION is [`CommandError::Sense`], recovered errors included (the writer
    /// decides those are fine). Never retry here: repeating a WRITE ruins the disc.
    fn execute(
        &mut self,
        cdb: &[u8],
        data: DataPhase<'_>,
        timeout: Duration,
    ) -> Result<usize, CommandError>;

    /// Most bytes one command can carry. 64 KiB is safe for USB bridges and SG_IO.
    fn max_transfer_bytes(&self) -> usize {
        64 * 1024
    }
}
