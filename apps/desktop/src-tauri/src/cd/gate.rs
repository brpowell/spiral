//! Whether this build ships CD burning, decided at compile time.
//!
//! Off by default, debug builds included, until the writer lands. A build
//! has it only when it was built with `SPIRAL_ENABLE_CD_BURNING=1` (or
//! `true`) in the environment, as in `SPIRAL_ENABLE_CD_BURNING=1 npm run
//! dev`. It is read at compile time, so it changes the binary, and Cargo
//! rebuilds when it changes. The frontend asks
//! [`get_cd_burning_available`](crate::commands::cd::get_cd_burning_available)
//! before it shows anything about burning; it has no flag of its own.

/// Whether this build ships CD burning.
pub fn cd_burning_available() -> bool {
    flag_is_on(option_env!("SPIRAL_ENABLE_CD_BURNING"))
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
        for off in [None, Some(""), Some("0"), Some("false"), Some("yes")] {
            assert!(!flag_is_on(off), "{off:?}");
        }
    }
}
