//! CD-Text in the lead-in.
//!
//! CD-Text lives in the R-W subchannel, which is six bits wide. Each 18-byte pack becomes 24
//! six-bit symbols, and every lead-in sector carries four packs (96 bytes). The packs repeat from
//! the start of the lead-in up to the first pregap, so a player can start reading anywhere.

use crate::cd::cd_text_encode::PACK_LEN;

pub const LEAD_IN_SECTOR_BYTES: usize = 96;
const SYMBOLS_PER_PACK: usize = 24;

/// Packs spread over six-bit symbols, ready to be repeated through the lead-in.
pub struct LeadInText {
    symbols: Vec<u8>,
}

impl LeadInText {
    /// `packs` is a whole number of 18-byte packs, at least one.
    pub fn new(packs: &[u8]) -> Self {
        let symbols = packs
            .chunks_exact(3)
            .flat_map(|b| {
                [
                    b[0] >> 2,
                    (b[0] & 0x03) << 4 | b[1] >> 4,
                    (b[1] & 0x0F) << 2 | b[2] >> 6,
                    b[2] & 0x3F,
                ]
            })
            .collect();
        debug_assert!(packs.len().is_multiple_of(PACK_LEN) && !packs.is_empty());
        Self { symbols }
    }

    /// Lead-in sectors `first..first + count`, counted from the start of the lead-in.
    pub fn sectors(&self, first: usize, count: usize) -> Vec<u8> {
        self.symbols
            .iter()
            .cycle()
            .skip(first * LEAD_IN_SECTOR_BYTES % self.symbols.len())
            .take(count * LEAD_IN_SECTOR_BYTES)
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_become_six_bit_symbols() {
        let pack = [
            0x8F, 0x00, 0x2A, 0x00, 0x01, 0x01, 0x03, 0x00, 0x06, 0x05, 0x04, 0x05, 0x07, 0x06,
            0x01, 0x02, 0x48, 0x65,
        ];
        let expected = [
            0x23, 0x30, 0x00, 0x2A, 0x00, 0x00, 0x04, 0x01, 0x00, 0x30, 0x00, 0x06, 0x01, 0x10,
            0x10, 0x05, 0x01, 0x30, 0x18, 0x01, 0x00, 0x24, 0x21, 0x25,
        ];
        assert_eq!(LeadInText::new(&pack).sectors(0, 1), expected.repeat(4));
    }

    #[test]
    fn packs_run_on_across_sectors() {
        // 5 packs over 4-pack sectors: sector 1 starts with pack 4, then wraps to pack 0.
        let packs: Vec<u8> = (0..5u8).flat_map(|n| [n; PACK_LEN]).collect();
        let text = LeadInText::new(&packs);
        let all = text.sectors(0, 5);
        assert_eq!(text.sectors(1, 2), all[96..288]);
        assert_eq!(all[96 + 23], 4);
        assert_eq!(all[96 + 24 + 23], 0);
    }
}
