//! Whether this build ships Settings › Devices, decided at compile time.
//!
//! Debug builds (`npm run dev`, `tauri dev`) always do. A release build
//! does only when it was built with `SPIRAL_ENABLE_DEVICES=1` (or `true`),
//! which release builds leave unset until there are clients to pair. See
//! `docs/contributing/release.md`.
//!
//! When it's off the host never starts, whatever `settings.json` says, and
//! every devices command answers [`HostError::Disabled`](super::HostError).

/// Whether this build ships the library host and Settings › Devices.
pub fn devices_available() -> bool {
    cfg!(debug_assertions) || flag_is_on(option_env!("SPIRAL_ENABLE_DEVICES"))
}

/// `1` or `true`, in any case and with spaces around it.
fn flag_is_on(value: Option<&str>) -> bool {
    value
        .map(str::trim)
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_or_true_turns_it_on() {
        for on in ["1", "true", "TRUE", " True "] {
            assert!(flag_is_on(Some(on)), "{on:?}");
        }
        for off in [
            None,
            Some(""),
            Some("0"),
            Some("false"),
            Some("yes"),
            Some("11"),
        ] {
            assert!(!flag_is_on(off), "{off:?}");
        }
    }

    #[test]
    fn debug_builds_have_devices() {
        if cfg!(debug_assertions) {
            assert!(devices_available());
        }
    }
}
