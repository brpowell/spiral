//! Real drives for the [writer](super::writer): one connection per platform.
//!
//! - `query_drive(drive_id)` asks what the drive and disc can do while others keep using it.
//! - `ClaimedDrive::claim(drive_id)` takes the drive over for a burn, and gives it back when
//!   dropped, however the burn ended.
//! - `ClaimedDrive::release` does the same and returns the drive's id from then on, `None` if its
//!   disc is gone.

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod common;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod unsupported;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{query_drive, ClaimedDrive};
#[cfg(target_os = "macos")]
pub use macos::{query_drive, ClaimedDrive};
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub use unsupported::{query_drive, ClaimedDrive};
#[cfg(target_os = "windows")]
pub use windows::{query_drive, ClaimedDrive};
