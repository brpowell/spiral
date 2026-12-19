//! Name normalization and the unknown placeholder.

use unicode_normalization::UnicodeNormalization;

/// The key part for a missing or blank tag. It starts with a control
/// character, which [`normalize_name`] never leaves in a name, so no tag value
/// can produce it. UIs show their own translated text for it.
pub const UNKNOWN: &str = "\u{1}unknown";

/// Whether a key part is the [`UNKNOWN`] placeholder.
pub fn is_unknown(part: &str) -> bool {
    part == UNKNOWN
}

/// Characters that count as whitespace: Unicode `White_Space`, every control
/// character (so tab, newline and stray NULs read as spaces), and U+FEFF
/// (a byte-order mark left in a tag).
fn is_space(c: char) -> bool {
    c.is_whitespace() || c.is_control() || c == '\u{feff}'
}

/// A tag value as a key part: NFC, each run of whitespace or control
/// characters made one space, the ends trimmed. `None` when nothing is left.
/// Normalizing a result again returns it unchanged.
pub fn normalize_name(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    // NFC first: composing never yields whitespace, and a single U+0020
    // composes with nothing, so collapsing afterwards keeps the text NFC.
    for c in raw.nfc() {
        if is_space(c) {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// An artist field as names: split on `;`, each part normalized, blank parts
/// dropped. Order is kept and duplicates are not removed.
pub fn split_artist_field(raw: Option<&str>) -> Vec<String> {
    raw.map(|raw| raw.split(';').filter_map(normalize_name).collect())
        .unwrap_or_default()
}

/// A tag as a key part, or `None` when it is missing or blank.
pub(crate) fn tag_name(raw: Option<&str>) -> Option<String> {
    raw.and_then(normalize_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizing_is_idempotent() {
        for raw in [
            "  Café\u{301}  del\tMar ",
            "\u{feff}Björk",
            "a\u{0}b",
            "\u{2000}x\u{3000}y\u{85}",
            " \u{301}e",
        ] {
            let once = normalize_name(raw).unwrap();
            assert_eq!(
                normalize_name(&once).as_deref(),
                Some(once.as_str()),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn blank_is_none() {
        for raw in ["", "   ", "\t\n", "\u{feff}", "\u{1}"] {
            assert_eq!(normalize_name(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn unknown_is_unreachable_from_a_tag() {
        assert_eq!(normalize_name(UNKNOWN).as_deref(), Some("unknown"));
        assert!(!is_unknown("unknown"));
        assert!(is_unknown(UNKNOWN));
    }
}
