//! Burning audio CDs.

// The UI doesn't burn yet: only the `cd_burn` developer tool does.
#[allow(dead_code)]
pub mod audio;
#[cfg(all(feature = "dev-bins", target_os = "macos"))]
pub mod dev_tool;
#[allow(dead_code, unused_imports)]
pub mod drive;
#[allow(dead_code)]
pub mod writer;
