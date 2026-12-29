//! Burning audio CDs.

pub mod audio;
mod compare;
#[cfg(all(
    feature = "dev-bins",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
pub mod dev_tool;
pub mod drive;
pub mod job;
pub mod writer;
