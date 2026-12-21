pub mod burn;
pub mod events;
pub mod gate;
pub mod monitor;
pub mod platform;
pub mod playback;
pub mod types;

// Nothing calls the encoder yet: PR 7 (the burn job) feeds its packs to the writer.
#[allow(dead_code)]
pub(crate) mod cd_text_encode;

pub mod disc_id;
mod rip;

#[cfg(target_os = "macos")]
pub mod aiff_path;

pub use rip::{cleanup_rip_temp, rip_cd_track};
