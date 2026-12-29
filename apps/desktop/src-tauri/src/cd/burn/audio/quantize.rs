//! Float samples to 16-bit CD samples, exactly or with TPDF dither.

/// Full scale of a 16-bit sample, matching Symphonia's `i16 -> f32` conversion
/// (`s / 32768`), so 16-bit sources come back bit for bit.
const SCALE: f64 = 32_768.0;

/// Rounds without dither. Exact for any source that was 16-bit (or shallower) PCM.
pub fn quantize_exact(sample: f32) -> i16 {
    to_i16(f64::from(sample) * SCALE)
}

/// Triangular (TPDF) dither of ±1 LSB, for requantizing deeper or resampled audio.
///
/// Uses its own small PRNG so a burn is reproducible and needs no extra dependency.
pub struct TpdfDither {
    state: u64,
}

impl Default for TpdfDither {
    fn default() -> Self {
        Self::new(0x5EED_CD00_D17E_u64)
    }
}

impl TpdfDither {
    pub fn new(seed: u64) -> Self {
        Self { state: seed | 1 }
    }

    pub fn quantize(&mut self, sample: f64) -> i16 {
        let noise = self.uniform() - self.uniform();
        to_i16(sample * SCALE + noise)
    }

    /// Uniform in [0, 1), from xorshift64*.
    fn uniform(&mut self) -> f64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        let value = self.state.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (value >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn to_i16(scaled: f64) -> i16 {
    scaled
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_bit_values_round_trip_exactly() {
        for value in [i16::MIN, -12_345, -1, 0, 1, 777, i16::MAX] {
            assert_eq!(quantize_exact(f32::from(value) / 32_768.0), value);
        }
    }

    #[test]
    fn clips_instead_of_wrapping() {
        assert_eq!(quantize_exact(1.5), i16::MAX);
        assert_eq!(quantize_exact(-1.5), i16::MIN);
        assert_eq!(TpdfDither::default().quantize(2.0), i16::MAX);
    }

    #[test]
    fn dither_stays_within_one_and_a_half_lsb_and_averages_out() {
        let mut dither = TpdfDither::default();
        // A level a quarter of the way between two 16-bit steps.
        let target = 100.25;
        let mut sum = 0.0;
        let n = 100_000;
        for _ in 0..n {
            let out = f64::from(dither.quantize(target / SCALE));
            assert!((out - target).abs() <= 1.5, "{out}");
            sum += out;
        }
        let mean = sum / f64::from(n);
        assert!((mean - target).abs() < 0.01, "mean {mean}");
    }
}
