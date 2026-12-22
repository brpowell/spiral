//! Encode CD-Text packs for the lead-in of a session-at-once audio burn.
//!
//! Layout follows MMC-3 Annex J ("CD-Text format in the lead-in"): 18-byte packs made of a pack
//! type, a track number, a sequence number, a block / character-position byte, 12 bytes of
//! payload and a CRC-16 (polynomial x^16 + x^12 + x^5 + 1, stored inverted, big-endian). Text for
//! the disc (track 0) and every track is written back to back as null-terminated strings, split
//! across packs as needed. Each language block ends with three size-information packs (0x8F).
//!
//! # Size limit
//!
//! The sequence number is one byte and is counted per block, so a block holds at most 256 packs.
//! Three of them are the size-information packs, which leaves [`MAX_TEXT_PACKS_PER_BLOCK`] = 253
//! text packs, or 3,036 payload bytes, per language block (8 blocks, 2,048 packs in all). Source:
//! MMC-3 (T10/1363-D, rev 10g) Annex J, as summarised in libburn's `doc/cdtext.txt`
//! (<https://dev.lovelyhq.com/libburnia/libburn/src/branch/master/doc/cdtext.txt>), which also
//! draws on Sony's CD-TEXT specification: "up to 8 blocks of at most 256 packs".
//!
//! v1 writes one ISO-8859-1 block in English. The encoder works on a list of [`BlockText`]s so
//! more languages can be added as further blocks later.

use serde::Serialize;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Bytes in one CD-Text pack.
pub const PACK_LEN: usize = 18;
const PAYLOAD_LEN: usize = 12;
const CRC_OFFSET: usize = 16;

/// Packs one block can hold: the sequence number is a single byte.
pub const MAX_PACKS_PER_BLOCK: usize = 256;
const SIZE_INFO_PACKS: usize = 3;
/// Text packs one block can hold once its size-information packs are counted.
pub const MAX_TEXT_PACKS_PER_BLOCK: usize = MAX_PACKS_PER_BLOCK - SIZE_INFO_PACKS;
const MAX_BLOCKS: usize = 8;
/// Audio tracks a CD can hold.
pub const MAX_TRACKS: usize = 99;

const PACK_TITLE: u8 = 0x80;
const PACK_PERFORMER: u8 = 0x81;
const PACK_SONGWRITER: u8 = 0x82;
const PACK_COMPOSER: u8 = 0x83;
const PACK_GENRE: u8 = 0x87;
/// UPC/EAN for the disc (track 0), ISRC for each track.
const PACK_CODES: u8 = 0x8E;
const PACK_SIZE_INFO: u8 = 0x8F;

/// Character code byte of the size information for ISO-8859-1.
const CHAR_CODE_ISO_8859_1: u8 = 0x00;
/// EBU Tech 3264 language code for English.
const LANGUAGE_ENGLISH: u8 = 0x09;

/// The genre codes CD-Text defines: 0x0001 "not defined" through 0x001B "world music".
const GENRE_CODES: std::ops::RangeInclusive<u16> = 0x0001..=0x001B;

/// The disc's text, as the burn queue knows it. Empty strings mean "not set".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CdTextAlbum {
    pub title: String,
    pub performer: String,
    pub songwriter: Option<String>,
    pub composer: Option<String>,
    /// CD-Text genre code: 0x0001 (not defined) to 0x001B (world music).
    pub genre: Option<u16>,
    /// UPC/EAN catalogue number, 12 or 13 digits.
    pub catalog_number: Option<String>,
    pub tracks: Vec<CdTextTrack>,
}

/// One track's text. Empty strings mean "not set".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CdTextTrack {
    pub title: String,
    pub performer: String,
    pub songwriter: Option<String>,
    pub composer: Option<String>,
    pub isrc: Option<String>,
}

/// A field of the disc or of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CdTextField {
    Title,
    Performer,
    Songwriter,
    Composer,
    Genre,
    CatalogNumber,
    Isrc,
}

/// What happened to a field on its way to the disc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CdTextChangeKind {
    /// Characters outside ISO-8859-1 were replaced or left out; `written` is what goes on disc.
    Transliterated { written: String },
    /// The text could not be made readable in ISO-8859-1, so the field was left out.
    DroppedUnreadable,
    /// The value is not a valid code (ISRC, UPC/EAN, genre), so it was left out.
    DroppedInvalid,
    /// Left out so the rest fits in the lead-in.
    DroppedForSpace,
    /// Shortened so the rest fits in the lead-in; `written` is what goes on disc.
    TruncatedForSpace { written: String },
}

/// One entry of the report returned with the packs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CdTextChange {
    /// 0 for the disc, 1–99 for a track.
    pub track: u8,
    pub field: CdTextField,
    #[serde(flatten)]
    pub kind: CdTextChangeKind,
}

/// Raw packs for the lead-in, and what was changed to produce them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodedCdText {
    /// A whole number of 18-byte packs, CRCs filled in. Empty when there is no text to write.
    pub packs: Vec<u8>,
    pub changes: Vec<CdTextChange>,
}

/// Encode the album's text as CD-Text packs (one ISO-8859-1 block, English).
///
/// Fields that need transliteration, are unreadable or invalid, or do not fit are reported in
/// [`EncodedCdText::changes`]. When the text is too long, songwriters go first, then composers,
/// then per-track performers (and, if still needed, ISRCs, the catalogue number and the genre);
/// titles are always kept, shortened if nothing else is left to drop.
pub fn encode_cd_text(album: &CdTextAlbum) -> Result<EncodedCdText, String> {
    let track_count = album.tracks.len();
    if track_count == 0 {
        return Err("CD-Text needs at least one track".to_string());
    }
    if track_count > MAX_TRACKS {
        return Err(format!(
            "CD-Text covers at most {MAX_TRACKS} tracks, got {track_count}"
        ));
    }

    let mut changes = Vec::new();
    let mut block = BlockText::from_album(album, LANGUAGE_ENGLISH, &mut changes);
    block.fit(&mut changes);
    let packs = encode_blocks(&[block], track_count as u8);
    Ok(EncodedCdText { packs, changes })
}

/// One language block's text, already in the block's character set.
///
/// Every list has one entry for the disc (index 0) and one per track; an empty entry is written
/// as an empty string, and a list that is empty throughout is left out of the block.
#[derive(Debug, Clone)]
struct BlockText {
    language: u8,
    char_code: u8,
    titles: Vec<Vec<u8>>,
    performers: Vec<Vec<u8>>,
    songwriters: Vec<Vec<u8>>,
    composers: Vec<Vec<u8>>,
    /// UPC/EAN at index 0, ISRCs after it.
    codes: Vec<Vec<u8>>,
    genre: Option<u16>,
}

impl BlockText {
    fn from_album(album: &CdTextAlbum, language: u8, changes: &mut Vec<CdTextChange>) -> Self {
        let n = album.tracks.len() + 1;
        let mut block = BlockText {
            language,
            char_code: CHAR_CODE_ISO_8859_1,
            titles: Vec::with_capacity(n),
            performers: Vec::with_capacity(n),
            songwriters: Vec::with_capacity(n),
            composers: Vec::with_capacity(n),
            codes: Vec::with_capacity(n),
            genre: None,
        };

        let mut text = |value: &str, track: u8, field| latin1_field(value, track, field, changes);
        block.titles.push(text(&album.title, 0, CdTextField::Title));
        block
            .performers
            .push(text(&album.performer, 0, CdTextField::Performer));
        block.songwriters.push(text(
            album.songwriter.as_deref().unwrap_or(""),
            0,
            CdTextField::Songwriter,
        ));
        block.composers.push(text(
            album.composer.as_deref().unwrap_or(""),
            0,
            CdTextField::Composer,
        ));
        for (i, t) in album.tracks.iter().enumerate() {
            let track = (i + 1) as u8;
            block.titles.push(text(&t.title, track, CdTextField::Title));
            block
                .performers
                .push(text(&t.performer, track, CdTextField::Performer));
            block.songwriters.push(text(
                t.songwriter.as_deref().unwrap_or(""),
                track,
                CdTextField::Songwriter,
            ));
            block.composers.push(text(
                t.composer.as_deref().unwrap_or(""),
                track,
                CdTextField::Composer,
            ));
        }

        block.codes.push(code_field(
            album.catalog_number.as_deref(),
            0,
            CdTextField::CatalogNumber,
            normalize_catalog_number,
            changes,
        ));
        for (i, t) in album.tracks.iter().enumerate() {
            block.codes.push(code_field(
                t.isrc.as_deref(),
                (i + 1) as u8,
                CdTextField::Isrc,
                normalize_isrc,
                changes,
            ));
        }

        block.genre = match album.genre {
            None | Some(0) => None,
            Some(code) if GENRE_CODES.contains(&code) => Some(code),
            Some(_) => {
                changes.push(change(
                    0,
                    CdTextField::Genre,
                    CdTextChangeKind::DroppedInvalid,
                ));
                None
            }
        };
        block
    }

    /// Text pack types in the order they are written, with whether the TAB "same as the
    /// previous track" shorthand applies. Genre (0x87) sits between composer and codes.
    fn text_lists(&self) -> [(u8, &[Vec<u8>], bool); 4] {
        [
            (PACK_TITLE, &self.titles, true),
            (PACK_PERFORMER, &self.performers, true),
            (PACK_SONGWRITER, &self.songwriters, true),
            (PACK_COMPOSER, &self.composers, true),
        ]
    }

    fn text_pack_count(&self) -> usize {
        let lists: usize = self
            .text_lists()
            .iter()
            .map(|(_, entries, tab)| list_pack_count(entries, *tab))
            .sum();
        lists + usize::from(self.genre.is_some()) + list_pack_count(&self.codes, false)
    }

    fn fits(&self) -> bool {
        self.text_pack_count() <= MAX_TEXT_PACKS_PER_BLOCK
    }

    /// Drop and shorten fields until the block fits, reporting each one.
    fn fit(&mut self, changes: &mut Vec<CdTextChange>) {
        if self.fits() {
            return;
        }
        drop_for_space(&mut self.songwriters, 0, CdTextField::Songwriter, changes);
        if self.fits() {
            return;
        }
        drop_for_space(&mut self.composers, 0, CdTextField::Composer, changes);
        if self.fits() {
            return;
        }
        drop_for_space(&mut self.performers, 1, CdTextField::Performer, changes);
        if self.fits() {
            return;
        }
        // Beyond the agreed order: codes and genre go before any title is shortened.
        drop_for_space(&mut self.codes, 1, CdTextField::Isrc, changes);
        if self.fits() {
            return;
        }
        drop_for_space(&mut self.codes[..1], 0, CdTextField::CatalogNumber, changes);
        if self.genre.take().is_some() {
            changes.push(change(
                0,
                CdTextField::Genre,
                CdTextChangeKind::DroppedForSpace,
            ));
        }
        if self.fits() {
            return;
        }

        // Only titles and the disc performer are left: shorten the longest one at a time.
        let original_titles = self.titles.clone();
        let original_performer = self.performers[0].clone();
        while !self.fits() {
            let longest_title = (0..self.titles.len()).max_by_key(|&t| self.titles[t].len());
            let Some(t) = longest_title else { break };
            let target = if self.performers[0].len() > self.titles[t].len() {
                &mut self.performers[0]
            } else {
                &mut self.titles[t]
            };
            if target.is_empty() {
                break;
            }
            target.pop();
            while target.last() == Some(&b' ') {
                target.pop();
            }
        }
        for (t, original) in original_titles.iter().enumerate() {
            if *original != self.titles[t] {
                changes.push(change(
                    t as u8,
                    CdTextField::Title,
                    CdTextChangeKind::TruncatedForSpace {
                        written: decode_latin1(&self.titles[t]),
                    },
                ));
            }
        }
        if original_performer != self.performers[0] {
            changes.push(change(
                0,
                CdTextField::Performer,
                CdTextChangeKind::TruncatedForSpace {
                    written: decode_latin1(&self.performers[0]),
                },
            ));
        }
    }

    /// The block's text packs, sequence-numbered from 0, CRCs not yet filled in.
    fn text_packs(&self, block: u8) -> Vec<[u8; PACK_LEN]> {
        let mut writer = PackWriter {
            block,
            packs: Vec::new(),
        };
        for (pack_type, entries, tab) in self.text_lists() {
            writer.push_list(pack_type, entries, tab);
        }
        if let Some(code) = self.genre {
            // Two-byte big-endian code, then an (empty) null-terminated supplementary text.
            let [hi, lo] = code.to_be_bytes();
            writer.push_stream(PACK_GENRE, &[(hi, 0, 0), (lo, 0, 1), (0, 0, 2)]);
        }
        writer.push_list(PACK_CODES, &self.codes, false);
        writer.packs
    }
}

struct PackWriter {
    block: u8,
    packs: Vec<[u8; PACK_LEN]>,
}

impl PackWriter {
    fn push_list(&mut self, pack_type: u8, entries: &[Vec<u8>], tab: bool) {
        if entries.iter().all(Vec::is_empty) {
            return;
        }
        // (byte, track it belongs to, its position in that track's string)
        let mut stream = Vec::new();
        for t in 0..entries.len() {
            let text = written_text(entries, t, tab);
            for (pos, &b) in text.iter().chain(std::iter::once(&0)).enumerate() {
                stream.push((b, t as u8, pos));
            }
        }
        self.push_stream(pack_type, &stream);
    }

    fn push_stream(&mut self, pack_type: u8, stream: &[(u8, u8, usize)]) {
        for chunk in stream.chunks(PAYLOAD_LEN) {
            let (_, track, pos) = chunk[0];
            let mut pack = [0u8; PACK_LEN];
            pack[0] = pack_type;
            // The track the first character belongs to; bit 7 (extension) stays clear.
            pack[1] = track;
            pack[2] = self.packs.len() as u8;
            // Bit 7 clear: single-byte characters. Character position: characters of the
            // current string carried over from earlier packs, 15 meaning "15 or more".
            pack[3] = ((self.block & 0x07) << 4) | pos.min(15) as u8;
            for (i, &(b, _, _)) in chunk.iter().enumerate() {
                pack[4 + i] = b;
            }
            self.packs.push(pack);
        }
    }
}

/// Encode every block, append each block's size information and fill in the CRCs.
fn encode_blocks(blocks: &[BlockText], last_track: u8) -> Vec<u8> {
    debug_assert!(blocks.len() <= MAX_BLOCKS);
    let text: Vec<Vec<[u8; PACK_LEN]>> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| b.text_packs(i as u8))
        .collect();
    if text.iter().all(Vec::is_empty) {
        return Vec::new();
    }

    let mut last_sequence = [0u8; MAX_BLOCKS];
    let mut languages = [0u8; MAX_BLOCKS];
    for (i, (packs, block)) in text.iter().zip(blocks).enumerate() {
        debug_assert!(packs.len() <= MAX_TEXT_PACKS_PER_BLOCK);
        last_sequence[i] = (packs.len() + SIZE_INFO_PACKS - 1) as u8;
        languages[i] = block.language;
    }

    let mut out = Vec::new();
    for (i, (packs, block)) in text.iter().zip(blocks).enumerate() {
        let size_info = size_info_packs(
            i as u8,
            packs,
            block.char_code,
            last_track,
            &last_sequence,
            &languages,
        );
        for mut pack in packs.iter().copied().chain(size_info) {
            seal(&mut pack);
            out.extend_from_slice(&pack);
        }
    }
    out
}

/// The three 0x8F packs describing a block: 36 bytes split over the packs' payloads.
///
/// Byte 0 character code; 1 first track; 2 last track; 3 copyright flags; 4–19 packs of each
/// type 0x80–0x8F (these three included); 20–27 last sequence number of blocks 0–7; 28–35
/// language code of blocks 0–7. The three packs carry 0, 1 and 2 in their track byte.
fn size_info_packs(
    block: u8,
    text_packs: &[[u8; PACK_LEN]],
    char_code: u8,
    last_track: u8,
    last_sequence: &[u8; MAX_BLOCKS],
    languages: &[u8; MAX_BLOCKS],
) -> [[u8; PACK_LEN]; SIZE_INFO_PACKS] {
    let mut info = [0u8; PAYLOAD_LEN * SIZE_INFO_PACKS];
    info[0] = char_code;
    info[1] = 1;
    info[2] = last_track;
    info[3] = 0;
    for pack in text_packs {
        info[4 + usize::from(pack[0] - PACK_TITLE)] += 1;
    }
    info[4 + usize::from(PACK_SIZE_INFO - PACK_TITLE)] = SIZE_INFO_PACKS as u8;
    info[20..28].copy_from_slice(last_sequence);
    info[28..36].copy_from_slice(languages);

    std::array::from_fn(|i| {
        let mut pack = [0u8; PACK_LEN];
        pack[0] = PACK_SIZE_INFO;
        pack[1] = i as u8;
        pack[2] = (text_packs.len() + i) as u8;
        pack[3] = (block & 0x07) << 4;
        pack[4..CRC_OFFSET].copy_from_slice(&info[i * PAYLOAD_LEN..(i + 1) * PAYLOAD_LEN]);
        pack
    })
}

/// CRC-16/CCITT (polynomial 0x1021, initial value 0), as CD-Text and Q subchannel use.
fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Fill in a pack's CRC: inverted, big-endian.
fn seal(pack: &mut [u8; PACK_LEN]) {
    let crc = !crc16(&pack[..CRC_OFFSET]);
    pack[CRC_OFFSET..].copy_from_slice(&crc.to_be_bytes());
}

/// The bytes written for entry `t`: a lone TAB when it repeats the previous track's text.
///
/// The shorthand is only used from track 2 on, so it never refers back to the disc's text.
fn written_text(entries: &[Vec<u8>], t: usize, tab: bool) -> &[u8] {
    if tab && t >= 2 && entries[t].len() > 1 && entries[t] == entries[t - 1] {
        b"\t"
    } else {
        &entries[t]
    }
}

/// Packs a list takes: its strings with their terminators, 12 bytes to a pack.
fn list_pack_count(entries: &[Vec<u8>], tab: bool) -> usize {
    if entries.iter().all(Vec::is_empty) {
        return 0;
    }
    let bytes: usize = (0..entries.len())
        .map(|t| written_text(entries, t, tab).len() + 1)
        .sum();
    bytes.div_ceil(PAYLOAD_LEN)
}

fn drop_for_space(
    entries: &mut [Vec<u8>],
    first_track: usize,
    field: CdTextField,
    changes: &mut Vec<CdTextChange>,
) {
    for (t, entry) in entries.iter_mut().enumerate().skip(first_track) {
        if !entry.is_empty() {
            entry.clear();
            changes.push(change(t as u8, field, CdTextChangeKind::DroppedForSpace));
        }
    }
}

fn change(track: u8, field: CdTextField, kind: CdTextChangeKind) -> CdTextChange {
    CdTextChange { track, field, kind }
}

fn latin1_field(
    value: &str,
    track: u8,
    field: CdTextField,
    changes: &mut Vec<CdTextChange>,
) -> Vec<u8> {
    if value.trim().is_empty() {
        return Vec::new();
    }
    match to_latin1(value) {
        Latin1::Exact(bytes) => bytes,
        Latin1::Changed(bytes) => {
            let written = decode_latin1(&bytes);
            changes.push(change(
                track,
                field,
                CdTextChangeKind::Transliterated { written },
            ));
            bytes
        }
        Latin1::Unreadable => {
            changes.push(change(track, field, CdTextChangeKind::DroppedUnreadable));
            Vec::new()
        }
    }
}

fn code_field(
    value: Option<&str>,
    track: u8,
    field: CdTextField,
    normalize: fn(&str) -> Option<String>,
    changes: &mut Vec<CdTextChange>,
) -> Vec<u8> {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return Vec::new();
    };
    match normalize(value) {
        Some(code) => code.into_bytes(),
        None => {
            changes.push(change(track, field, CdTextChangeKind::DroppedInvalid));
            Vec::new()
        }
    }
}

/// UPC-A (12 digits) or EAN-13; spaces and hyphens are ignored.
pub(crate) fn normalize_catalog_number(value: &str) -> Option<String> {
    let digits: String = value.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    let valid = matches!(digits.len(), 12 | 13) && digits.bytes().all(|b| b.is_ascii_digit());
    valid.then_some(digits)
}

/// ISRC: 5 letters or digits (country and registrant), then 7 digits (year and designation).
/// Spaces and hyphens are ignored and letters are uppercased.
pub(crate) fn normalize_isrc(value: &str) -> Option<String> {
    let code: String = value
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let bytes = code.as_bytes();
    let valid = bytes.len() == 12
        && bytes[..5].iter().all(u8::is_ascii_alphanumeric)
        && bytes[5..].iter().all(u8::is_ascii_digit);
    valid.then_some(code)
}

#[derive(Debug, PartialEq, Eq)]
enum Latin1 {
    /// Every character was already in ISO-8859-1.
    Exact(Vec<u8>),
    /// Some characters were transliterated or left out.
    Changed(Vec<u8>),
    /// A letter or digit has no ISO-8859-1 spelling, so the text would be misleading.
    Unreadable,
}

/// Convert text to ISO-8859-1: keep what fits, transliterate punctuation and accented letters,
/// leave out symbols (emoji and the like). Text with a letter or digit that cannot be spelled
/// in ISO-8859-1 (CJK, Cyrillic, …) is unreadable as a whole. Whitespace is collapsed.
fn to_latin1(value: &str) -> Latin1 {
    let mut out = String::with_capacity(value.len());
    let mut changed = false;
    for c in value.chars() {
        if c.is_whitespace() {
            out.push(' ');
            continue;
        }
        if c.is_control() {
            changed = true;
            continue;
        }
        if u32::from(c) <= 0xFF {
            out.push(c);
            continue;
        }
        changed = true;
        if let Some(text) = transliteration(c) {
            out.push_str(text);
        } else if let Some(text) = decomposed(c) {
            out.push_str(&text);
        } else if c.is_alphanumeric() {
            return Latin1::Unreadable;
        }
        // Anything else (emoji, arrows, other symbols) is left out.
    }

    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Latin1::Unreadable;
    }
    let bytes = collapsed.chars().map(|c| c as u8).collect();
    if changed {
        Latin1::Changed(bytes)
    } else {
        Latin1::Exact(bytes)
    }
}

/// Compatibility decomposition without the combining marks: "ā" → "a", "ﬁ" → "fi", "™" → "TM".
fn decomposed(c: char) -> Option<String> {
    let mut out = String::new();
    for d in std::iter::once(c).nfkd() {
        if is_combining_mark(d) {
            continue;
        }
        if u32::from(d) <= 0xFF && !d.is_control() {
            out.push(d);
        } else if let Some(text) = transliteration(d) {
            out.push_str(text);
        } else {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Characters outside ISO-8859-1 that do not decompose into it.
fn transliteration(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' | '\u{02BC}' => "'",
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => "\"",
        '\u{2010}'..='\u{2015}' | '\u{2212}' => "-",
        '\u{2022}' | '\u{2027}' => "\u{B7}",
        '\u{2039}' => "<",
        '\u{203A}' => ">",
        '\u{20AC}' => "EUR",
        'ł' => "l",
        'Ł' => "L",
        'đ' => "d",
        'Đ' => "D",
        'ħ' => "h",
        'Ħ' => "H",
        'ŧ' => "t",
        'Ŧ' => "T",
        'ı' => "i",
        'ĸ' => "k",
        'ŋ' => "ng",
        'Ŋ' => "NG",
        'œ' => "oe",
        'Œ' => "OE",
        'ƒ' => "f",
        _ => return None,
    })
}

fn decode_latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cd::platform::cd_text_packs::parse_cd_text_response;
    use std::collections::BTreeMap;

    fn track(title: &str, performer: &str) -> CdTextTrack {
        CdTextTrack {
            title: title.into(),
            performer: performer.into(),
            ..Default::default()
        }
    }

    fn full_album() -> CdTextAlbum {
        CdTextAlbum {
            title: "Spiral Sessions".into(),
            performer: "The Spirals".into(),
            songwriter: Some("A. Writer".into()),
            composer: Some("B. Composer".into()),
            genre: Some(0x0017),
            catalog_number: Some("0123456789012".into()),
            tracks: vec![
                CdTextTrack {
                    title: "Opening".into(),
                    performer: "The Spirals".into(),
                    songwriter: Some("A. Writer".into()),
                    composer: Some("B. Composer".into()),
                    isrc: Some("USRC17607839".into()),
                },
                CdTextTrack {
                    title: "Café Noir".into(),
                    performer: "The Spirals feat. Zoë".into(),
                    songwriter: Some("Zoë Ångström".into()),
                    composer: None,
                    isrc: Some("GBAYE0601498".into()),
                },
                CdTextTrack {
                    title: "Finale (Reprise)".into(),
                    performer: "The Spirals".into(),
                    songwriter: Some("A. Writer".into()),
                    composer: Some("B. Composer".into()),
                    isrc: None,
                },
            ],
        }
    }

    /// Repeated values, including non-ASCII ones, exercise the TAB shorthand.
    fn repeats_album() -> CdTextAlbum {
        CdTextAlbum {
            title: "Ça Va".into(),
            performer: "Les Répétés".into(),
            tracks: vec![
                track("Ça Va", "Les Répétés"),
                track("Ça Va", "Les Répétés"),
                track("Ça Va", "Les Répétés"),
                track("Autre", "Les Répétés"),
                track("Autre", "Les Répétés"),
            ],
            ..Default::default()
        }
    }

    /// Strings longer than a pack, so text runs across several packs (character position 15).
    fn long_album() -> CdTextAlbum {
        CdTextAlbum {
            title: "An Album Title That Runs Well Past Two Packs Of Text".into(),
            performer: "Orchestra of the Extremely Long Ensemble Name".into(),
            tracks: (1..=7)
                .map(|n| {
                    track(
                        &format!("Movement {n}: A Rather Long Title For Movement {n}"),
                        "",
                    )
                })
                .collect(),
            ..Default::default()
        }
    }

    fn max_tracks_album() -> CdTextAlbum {
        CdTextAlbum {
            title: "Ninety-Nine".into(),
            performer: "Counter".into(),
            tracks: (1..=99)
                .map(|n| CdTextTrack {
                    title: format!("T{n}"),
                    isrc: Some(format!("USABC26{n:05}")),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    /// Only some tracks have a performer; no songwriters, composers or codes.
    fn sparse_album() -> CdTextAlbum {
        CdTextAlbum {
            title: "Sparse".into(),
            performer: String::new(),
            tracks: vec![track("One", ""), track("Two", "Guest"), track("Three", "")],
            ..Default::default()
        }
    }

    fn fixtures() -> Vec<CdTextAlbum> {
        vec![
            full_album(),
            repeats_album(),
            long_album(),
            max_tracks_album(),
            sparse_album(),
        ]
    }

    fn encode(album: &CdTextAlbum) -> EncodedCdText {
        encode_cd_text(album).expect("encodes")
    }

    fn packs(encoded: &EncodedCdText) -> Vec<[u8; PACK_LEN]> {
        assert_eq!(encoded.packs.len() % PACK_LEN, 0);
        encoded
            .packs
            .chunks(PACK_LEN)
            .map(|c| c.try_into().unwrap())
            .collect()
    }

    /// Wrap packs in a READ TOC format 5 response, as the drive returns them.
    fn toc_response(packs: &[u8]) -> Vec<u8> {
        let mut raw = ((packs.len() + 2) as u16).to_be_bytes().to_vec();
        raw.extend_from_slice(&[0, 0]);
        raw.extend_from_slice(packs);
        raw
    }

    /// Decode every text list independently of the app's parser, checking each pack's track
    /// number and character position against the strings as they are read.
    fn decode_lists(packs: &[[u8; PACK_LEN]], entries: usize) -> BTreeMap<u8, Vec<String>> {
        let mut lists = BTreeMap::new();
        for pack_type in [
            PACK_TITLE,
            PACK_PERFORMER,
            PACK_SONGWRITER,
            PACK_COMPOSER,
            PACK_CODES,
        ] {
            let of_type: Vec<_> = packs.iter().filter(|p| p[0] == pack_type).collect();
            if of_type.is_empty() {
                continue;
            }
            let mut strings: Vec<String> = Vec::new();
            let mut current: Vec<u8> = Vec::new();
            for pack in of_type {
                if strings.len() < entries {
                    assert_eq!(usize::from(pack[1]), strings.len(), "track byte");
                    assert_eq!(
                        usize::from(pack[3] & 0x0F),
                        current.len().min(15),
                        "char pos"
                    );
                }
                for &b in &pack[4..CRC_OFFSET] {
                    if b != 0 {
                        current.push(b);
                        continue;
                    }
                    if strings.len() < entries {
                        let text = if current == b"\t" {
                            strings.last().cloned().expect("TAB after a previous entry")
                        } else {
                            decode_latin1(&current)
                        };
                        strings.push(text);
                    }
                    current.clear();
                }
            }
            assert_eq!(
                strings.len(),
                entries,
                "every entry present for {pack_type:#x}"
            );
            lists.insert(pack_type, strings);
        }
        lists
    }

    fn expected_list(disc: &str, tracks: impl Iterator<Item = String>) -> Vec<String> {
        std::iter::once(disc.to_string()).chain(tracks).collect()
    }

    fn expected_lists(album: &CdTextAlbum) -> BTreeMap<u8, Vec<String>> {
        let t = &album.tracks;
        let opt = |o: &Option<String>| o.clone().unwrap_or_default();
        let mut lists = BTreeMap::new();
        lists.insert(
            PACK_TITLE,
            expected_list(&album.title, t.iter().map(|t| t.title.clone())),
        );
        lists.insert(
            PACK_PERFORMER,
            expected_list(&album.performer, t.iter().map(|t| t.performer.clone())),
        );
        lists.insert(
            PACK_SONGWRITER,
            expected_list(
                &opt(&album.songwriter),
                t.iter().map(|t| opt(&t.songwriter)),
            ),
        );
        lists.insert(
            PACK_COMPOSER,
            expected_list(&opt(&album.composer), t.iter().map(|t| opt(&t.composer))),
        );
        lists.insert(
            PACK_CODES,
            expected_list(&opt(&album.catalog_number), t.iter().map(|t| opt(&t.isrc))),
        );
        lists.retain(|_, v| v.iter().any(|s| !s.is_empty()));
        lists
    }

    #[test]
    fn fixtures_round_trip_through_the_parser() {
        for album in fixtures() {
            let encoded = encode(&album);
            assert!(encoded.changes.is_empty(), "{:?}", encoded.changes);

            let parsed = parse_cd_text_response(&toc_response(&encoded.packs));
            assert_eq!(parsed.album.as_deref(), Some(album.title.as_str()));
            let artist = Some(album.performer.as_str()).filter(|s| !s.is_empty());
            assert_eq!(parsed.artist.as_deref(), artist);
            assert_eq!(parsed.track_titles.len(), album.tracks.len());
            for (i, t) in album.tracks.iter().enumerate() {
                let n = (i + 1) as u32;
                assert_eq!(parsed.track_titles.get(&n), Some(&t.title), "track {n}");
                let artist = Some(&t.performer).filter(|s| !s.is_empty());
                assert_eq!(parsed.track_artists.get(&n), artist, "track {n}");
            }
        }
    }

    #[test]
    fn fixtures_round_trip_every_text_field() {
        for album in fixtures() {
            let encoded = encode(&album);
            let lists = decode_lists(&packs(&encoded), album.tracks.len() + 1);
            assert_eq!(lists, expected_lists(&album), "{}", album.title);
        }
    }

    #[test]
    fn every_pack_has_a_valid_crc_and_sequence() {
        assert_eq!(crc16(b"123456789"), 0x31C3, "CRC-16/CCITT check value");
        for album in fixtures() {
            for (seq, pack) in packs(&encode(&album)).iter().enumerate() {
                let stored = u16::from_be_bytes([pack[16], pack[17]]);
                assert_eq!(stored, !crc16(&pack[..CRC_OFFSET]));
                assert_eq!(usize::from(pack[2]), seq);
                assert_eq!(pack[3] & 0xF0, 0, "block 0, single-byte characters");
                assert_eq!(pack[1] & 0x80, 0, "no extension flag");
            }
        }
    }

    #[test]
    fn pack_types_are_in_ascending_order() {
        for album in fixtures() {
            let packs = packs(&encode(&album));
            assert!(packs.windows(2).all(|w| w[0][0] <= w[1][0]));
        }
    }

    #[test]
    fn size_info_describes_the_block() {
        let album = full_album();
        let packs = packs(&encode(&album));
        let (text, size) = packs.split_at(packs.len() - 3);
        assert!(text.iter().all(|p| p[0] != PACK_SIZE_INFO));
        assert!(size.iter().all(|p| p[0] == PACK_SIZE_INFO));
        assert_eq!(size.iter().map(|p| p[1]).collect::<Vec<_>>(), [0, 1, 2]);

        let info: Vec<u8> = size.iter().flat_map(|p| p[4..16].to_vec()).collect();
        assert_eq!(info[0], CHAR_CODE_ISO_8859_1);
        assert_eq!(info[1], 1, "first track");
        assert_eq!(info[2], 3, "last track");
        assert_eq!(info[3], 0, "copyright flags");
        for pack_type in 0x80u8..=0x8E {
            let count = text.iter().filter(|p| p[0] == pack_type).count();
            assert_eq!(usize::from(info[4 + usize::from(pack_type - 0x80)]), count);
        }
        assert_eq!(info[19], 3, "the 0x8F packs count themselves");
        assert_eq!(
            usize::from(info[20]),
            packs.len() - 1,
            "last sequence of block 0"
        );
        assert_eq!(info[21..28], [0; 7]);
        assert_eq!(info[28], LANGUAGE_ENGLISH);
        assert_eq!(info[29..36], [0; 7]);
    }

    #[test]
    fn genre_pack_holds_the_code_and_an_empty_text() {
        let packs = packs(&encode(&full_album()));
        let genre: Vec<_> = packs.iter().filter(|p| p[0] == PACK_GENRE).collect();
        assert_eq!(genre.len(), 1);
        assert_eq!(genre[0][1], 0, "disc-level");
        assert_eq!(genre[0][4..16], [0x00, 0x17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn repeated_text_uses_the_tab_shorthand() {
        let packs = packs(&encode(&repeats_album()));
        let titles: Vec<u8> = packs
            .iter()
            .filter(|p| p[0] == PACK_TITLE)
            .flat_map(|p| p[4..16].to_vec())
            .collect();
        let expected = b"\xC7a Va\0\xC7a Va\0\t\0\t\0Autre\0\t\0";
        assert_eq!(&titles[..expected.len()], expected);
    }

    #[test]
    fn no_text_writes_no_packs() {
        let album = CdTextAlbum {
            tracks: vec![CdTextTrack::default(); 3],
            ..Default::default()
        };
        assert!(encode(&album).packs.is_empty());
    }

    #[test]
    fn track_count_limits() {
        assert!(encode_cd_text(&CdTextAlbum::default()).is_err());
        let album = CdTextAlbum {
            tracks: vec![track("x", ""); MAX_TRACKS + 1],
            ..Default::default()
        };
        assert!(encode_cd_text(&album).is_err());
    }

    #[test]
    fn transliterates_to_latin1() {
        let cases = [
            (
                "Don\u{2019}t Stop \u{2014} Now\u{2026}",
                "Don't Stop - Now...",
            ),
            ("\u{201C}Quoted\u{201D}", "\"Quoted\""),
            ("Łódź", "Lódz"),
            ("Dvořák", "Dvorák"),
            ("Œuvre ﬁnale", "OEuvre finale"),
            ("Track\u{2122}", "TrackTM"),
            ("Ｆｕｌｌ", "Full"),
            ("Song 🎵", "Song"),
            ("Tab\tand  spaces", "Tab and spaces"),
            ("Price \u{20AC}5", "Price EUR5"),
        ];
        for (input, expected) in cases {
            let want: Vec<u8> = expected.chars().map(|c| c as u8).collect();
            match to_latin1(input) {
                Latin1::Changed(bytes) | Latin1::Exact(bytes) => {
                    assert_eq!(bytes, want, "{input}")
                }
                Latin1::Unreadable => panic!("{input} unreadable"),
            }
        }
        assert_eq!(
            to_latin1("Björk Guðmundsdóttir"),
            Latin1::Exact("Björk Guðmundsdóttir".chars().map(|c| c as u8).collect())
        );
        assert_eq!(
            to_latin1("Ich Liebe Dich"),
            Latin1::Exact(b"Ich Liebe Dich".to_vec())
        );
    }

    #[test]
    fn unreadable_text_is_left_out_not_questioned() {
        for input in ["東京", "Live in 東京", "Кино", "🎵🎶"] {
            assert_eq!(to_latin1(input), Latin1::Unreadable, "{input}");
        }

        let mut album = full_album();
        album.tracks[0].title = "東京".into();
        album.tracks[1].performer = "The Spirals \u{2013} Live".into();
        let encoded = encode(&album);
        assert_eq!(
            encoded.changes,
            [
                change(1, CdTextField::Title, CdTextChangeKind::DroppedUnreadable),
                change(
                    2,
                    CdTextField::Performer,
                    CdTextChangeKind::Transliterated {
                        written: "The Spirals - Live".into()
                    }
                ),
            ]
        );
        assert!(!encoded.packs.contains(&b'?'));
        let lists = decode_lists(&packs(&encoded), 4);
        assert_eq!(lists[&PACK_TITLE][1], "");
        assert_eq!(lists[&PACK_PERFORMER][2], "The Spirals - Live");
    }

    #[test]
    fn invalid_codes_are_dropped_and_reported() {
        let mut album = full_album();
        album.catalog_number = Some("12345".into());
        album.genre = Some(0x0100);
        album.tracks[0].isrc = Some("us-rc1-76-07839".into());
        album.tracks[1].isrc = Some("NOT AN ISRC".into());
        let encoded = encode(&album);
        assert_eq!(
            encoded.changes,
            [
                change(
                    0,
                    CdTextField::CatalogNumber,
                    CdTextChangeKind::DroppedInvalid
                ),
                change(2, CdTextField::Isrc, CdTextChangeKind::DroppedInvalid),
                change(0, CdTextField::Genre, CdTextChangeKind::DroppedInvalid),
            ]
        );
        let lists = decode_lists(&packs(&encoded), 4);
        assert_eq!(lists[&PACK_CODES], ["", "USRC17607839", "", ""]);
        assert!(packs(&encoded).iter().all(|p| p[0] != PACK_GENRE));
    }

    /// `tracks` tracks with distinct text of the given lengths (0 leaves the field out).
    fn sized_album(
        tracks: usize,
        title: usize,
        performer: usize,
        songwriter: usize,
        composer: usize,
    ) -> CdTextAlbum {
        let text = |kind: &str, n: usize, len: usize| -> String {
            let mut s = format!("{kind}{n:02} ");
            while s.len() < len {
                s.push('x');
            }
            s.truncate(len);
            s
        };
        let opt = |kind, n, len| (len > 0).then(|| text(kind, n, len));
        CdTextAlbum {
            title: text("Album", 0, title.max(8)),
            performer: text("Artist", 0, performer.max(8)),
            songwriter: opt("Writer", 0, songwriter),
            composer: opt("Composer", 0, composer),
            tracks: (1..=tracks)
                .map(|n| CdTextTrack {
                    title: text("Title", n, title),
                    performer: if performer > 0 {
                        text("Artist", n, performer)
                    } else {
                        String::new()
                    },
                    songwriter: opt("Writer", n, songwriter),
                    composer: opt("Composer", n, composer),
                    isrc: Some(format!("USABC26{n:05}")),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn dropped(encoded: &EncodedCdText, field: CdTextField) -> usize {
        encoded
            .changes
            .iter()
            .filter(|c| c.field == field && c.kind == CdTextChangeKind::DroppedForSpace)
            .count()
    }

    fn text_pack_count(encoded: &EncodedCdText) -> usize {
        packs(encoded).len() - SIZE_INFO_PACKS
    }

    #[test]
    fn overflow_drops_songwriters_first() {
        let album = sized_album(20, 10, 20, 80, 40);
        let encoded = encode(&album);
        assert!(text_pack_count(&encoded) <= MAX_TEXT_PACKS_PER_BLOCK);
        assert_eq!(dropped(&encoded, CdTextField::Songwriter), 21);
        assert_eq!(encoded.changes.len(), 21);
        let lists = decode_lists(&packs(&encoded), 21);
        assert!(!lists.contains_key(&PACK_SONGWRITER));
        assert_eq!(
            lists[&PACK_COMPOSER],
            expected_lists(&album)[&PACK_COMPOSER]
        );
        assert_eq!(lists[&PACK_TITLE], expected_lists(&album)[&PACK_TITLE]);
    }

    #[test]
    fn overflow_drops_composers_next() {
        let album = sized_album(20, 10, 20, 80, 200);
        let encoded = encode(&album);
        assert!(text_pack_count(&encoded) <= MAX_TEXT_PACKS_PER_BLOCK);
        assert_eq!(dropped(&encoded, CdTextField::Songwriter), 21);
        assert_eq!(dropped(&encoded, CdTextField::Composer), 21);
        assert_eq!(encoded.changes.len(), 42);
        let lists = decode_lists(&packs(&encoded), 21);
        assert_eq!(
            lists[&PACK_PERFORMER],
            expected_lists(&album)[&PACK_PERFORMER]
        );
    }

    #[test]
    fn overflow_drops_track_performers_but_keeps_the_disc_performer() {
        let album = sized_album(99, 10, 30, 0, 0);
        let encoded = encode(&album);
        assert!(text_pack_count(&encoded) <= MAX_TEXT_PACKS_PER_BLOCK);
        assert_eq!(dropped(&encoded, CdTextField::Performer), 99);
        assert_eq!(encoded.changes.len(), 99);
        assert!(encoded.changes.iter().all(|c| c.track >= 1));
        let lists = decode_lists(&packs(&encoded), 100);
        assert_eq!(lists[&PACK_PERFORMER][0], album.performer);
        assert_eq!(lists[&PACK_TITLE], expected_lists(&album)[&PACK_TITLE]);
        assert_eq!(lists[&PACK_CODES], expected_lists(&album)[&PACK_CODES]);
    }

    #[test]
    fn overflow_shortens_titles_only_as_a_last_resort() {
        let album = sized_album(99, 40, 0, 0, 0);
        let encoded = encode(&album);
        assert!(text_pack_count(&encoded) <= MAX_TEXT_PACKS_PER_BLOCK);
        assert!(packs(&encoded).len() <= MAX_PACKS_PER_BLOCK);
        assert_eq!(dropped(&encoded, CdTextField::Isrc), 99);
        assert_eq!(dropped(&encoded, CdTextField::Title), 0);

        let lists = decode_lists(&packs(&encoded), 100);
        let titles = &lists[&PACK_TITLE];
        let original = &expected_lists(&album)[&PACK_TITLE];
        for (written, original) in titles.iter().zip(original) {
            assert!(!written.is_empty());
            assert!(
                original.starts_with(written.as_str()),
                "{written} / {original}"
            );
        }
        let truncated: Vec<_> = encoded
            .changes
            .iter()
            .filter_map(|c| match &c.kind {
                CdTextChangeKind::TruncatedForSpace { written } => Some((c.track, written)),
                _ => None,
            })
            .collect();
        assert!(!truncated.is_empty());
        for (track, written) in truncated {
            assert_eq!(&titles[usize::from(track)], written);
        }

        let parsed = parse_cd_text_response(&toc_response(&encoded.packs));
        assert_eq!(parsed.track_titles.len(), 99);
    }

    #[test]
    fn report_serializes_for_the_ui() {
        let change = change(
            3,
            CdTextField::Title,
            CdTextChangeKind::Transliterated {
                written: "x".into(),
            },
        );
        assert_eq!(
            serde_json::to_value(change).unwrap(),
            serde_json::json!({"track": 3, "field": "title", "kind": "transliterated", "written": "x"})
        );
    }
}
