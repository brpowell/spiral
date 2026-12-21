//! Burning audio CDs.

pub mod audio;
mod compare;
#[cfg(all(feature = "dev-bins", target_os = "macos"))]
pub mod dev_tool;
pub mod drive;
pub mod job;
pub mod writer;
