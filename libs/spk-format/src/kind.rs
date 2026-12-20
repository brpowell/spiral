//! Kinds: how an installed item reaches a device.
//!
//! Devices never receive `.spk` packs. A host resolves an item into a payload shaped by its
//! kind, `<item type>@<major>`, and a device renders the kinds it knows. A new major is a new
//! kind: a device that lacks it falls back to a built-in item, so older apps keep working when
//! new kinds appear.
//!
//! The kind strings live here so the host, the wire types and every client spell them the same.

/// Separates a kind's item type from its major version.
pub const KIND_SEPARATOR: char = '@';

/// A theme as authored tokens and a font id.
pub const THEME_KIND_V1: &str = "theme@1";

/// A visualizer as a cleaned layer list and files by hash.
pub const VISUALIZER_KIND_V1: &str = "visualizer@1";

/// Every kind this build defines.
pub const KNOWN_KINDS: &[&str] = &[THEME_KIND_V1, VISUALIZER_KIND_V1];

/// The kind string for an item type at a major version: `theme`, 1 → `theme@1`.
pub fn item_kind(item_type: &str, major: u32) -> String {
    format!("{item_type}{KIND_SEPARATOR}{major}")
}

/// Splits a kind string into its item type and major version. `None` for anything not shaped
/// `<type>@<major>`, such as a kind from a later format this build can't read.
pub fn parse_item_kind(kind: &str) -> Option<(&str, u32)> {
    let (item_type, major) = kind.split_once(KIND_SEPARATOR)?;
    if item_type.is_empty() || major.is_empty() || !major.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // No leading zeros: one spelling per kind.
    if major.len() > 1 && major.starts_with('0') {
        return None;
    }
    Some((item_type, major.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CONTRIBUTION_TYPE_FOLDERS;

    #[test]
    fn known_kinds_are_item_types_at_a_major() {
        assert_eq!(item_kind("theme", 1), THEME_KIND_V1);
        assert_eq!(item_kind("visualizer", 1), VISUALIZER_KIND_V1);
        for kind in KNOWN_KINDS {
            let (item_type, _) = parse_item_kind(kind).unwrap();
            assert!(
                CONTRIBUTION_TYPE_FOLDERS
                    .iter()
                    .any(|(_, ty, _)| *ty == item_type),
                "{kind} is not an item type"
            );
        }
    }

    #[test]
    fn parses_a_kind() {
        assert_eq!(parse_item_kind("theme@1"), Some(("theme", 1)));
        assert_eq!(parse_item_kind("sound@12"), Some(("sound", 12)));
        for bad in [
            "",
            "theme",
            "theme@",
            "@1",
            "theme@x",
            "theme@-1",
            "theme@01",
            "theme@1.0",
            "theme@+1",
        ] {
            assert_eq!(parse_item_kind(bad), None, "{bad}");
        }
    }

    #[test]
    fn round_trips() {
        for kind in KNOWN_KINDS {
            let (item_type, major) = parse_item_kind(kind).unwrap();
            assert_eq!(item_kind(item_type, major), *kind);
        }
    }
}
