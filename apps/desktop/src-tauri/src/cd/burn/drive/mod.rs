//! Real drives for the [writer](super::writer): one connection per platform.
//!
//! - `query_drive(drive_id)` asks what the drive and disc can do while others keep using it.
//! - `ClaimedDrive::claim(drive_id)` takes the drive over for a burn, and gives it back when
//!   dropped, however the burn ended.
//! - `ClaimedDrive::release` does the same and returns the drive's id from then on, `None` if its
//!   disc is gone.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "macos"))]
mod unsupported;

#[cfg(target_os = "macos")]
pub use macos::{query_drive, ClaimedDrive};
#[cfg(not(target_os = "macos"))]
pub use unsupported::{query_drive, ClaimedDrive};
