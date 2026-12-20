//! Colour maths: sRGB hex in and out, OKLCH and sRGB mixing, WCAG contrast.
//!
//! Mixing follows CSS `color-mix()`: values stay unclipped between steps, so a
//! mix of mixes matches the browser, and only the final hex is clipped to sRGB.

/// Linear-light sRGB, each channel nominally 0..1. Mixes in OKLCH can stray a
/// little outside that range; it is kept until the colour is written out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Linear(pub [f64; 3]);

/// A colour as the app paints it: 8-bit sRGB plus 8-bit alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// 255 is opaque.
    pub a: u8,
}

impl Color {
    /// `#rrggbb`, or `#rrggbbaa` when not opaque. Lower case.
    pub fn hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    /// Channels as 0..1 floats, for platform colour types.
    pub fn components(&self) -> [f64; 4] {
        [self.r, self.g, self.b, self.a].map(|c| f64::from(c) / 255.0)
    }
}

fn to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Gamma-encodes one channel. Out-of-range values keep their sign, as CSS
/// does for unclipped `color(srgb …)`.
fn to_gamma(c: f64) -> f64 {
    let abs = c.abs();
    if abs <= 0.0031308 {
        12.92 * c
    } else {
        c.signum() * (1.055 * abs.powf(1.0 / 2.4) - 0.055)
    }
}

fn byte(c: f64) -> u8 {
    // In range after the clamp, so the cast cannot truncate.
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Parses `#rgb` or `#rrggbb` (either case, surrounding space allowed).
pub(crate) fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |s: &str| u8::from_str_radix(s, 16).ok();
    match digits.len() {
        3 => {
            let mut out = [0; 3];
            for (i, c) in digits.chars().enumerate() {
                out[i] = channel(&format!("{c}{c}"))?;
            }
            Some(out)
        }
        6 => Some([
            channel(&digits[0..2])?,
            channel(&digits[2..4])?,
            channel(&digits[4..6])?,
        ]),
        _ => None,
    }
}

impl Linear {
    pub(crate) const WHITE: Linear = Linear([1.0, 1.0, 1.0]);
    pub(crate) const BLACK: Linear = Linear([0.0, 0.0, 0.0]);

    pub(crate) fn from_bytes(rgb: [u8; 3]) -> Self {
        Linear(rgb.map(|c| to_linear(f64::from(c) / 255.0)))
    }

    /// Gamma-encoded sRGB channels, unclipped.
    pub(crate) fn gamma(self) -> [f64; 3] {
        self.0.map(to_gamma)
    }

    pub(crate) fn opaque(self) -> Color {
        self.with_alpha(1.0)
    }

    pub(crate) fn with_alpha(self, alpha: f64) -> Color {
        let [r, g, b] = self.gamma().map(byte);
        Color {
            r,
            g,
            b,
            a: byte(alpha),
        }
    }

    pub(crate) fn to_oklch(self) -> Oklch {
        let [r, g, b] = self.0;
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
        let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
        let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
        Oklch {
            l: lightness,
            c: a.hypot(bb),
            h: bb.atan2(a).to_degrees(),
        }
    }

    /// WCAG relative luminance, channels clipped to 0..1.
    pub(crate) fn luminance(self) -> f64 {
        let [r, g, b] = self.0.map(|c| c.clamp(0.0, 1.0));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
}

/// OKLCH with the hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

impl Oklch {
    pub(crate) fn to_linear(self) -> Linear {
        let (sin, cos) = self.h.to_radians().sin_cos();
        let (a, b) = (self.c * cos, self.c * sin);
        let l = (self.l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (self.l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (self.l - 0.0894841775 * a - 1.291485548 * b).powi(3);
        Linear([
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
        ])
    }
}

/// Chroma below this has no meaningful hue: the other side's hue is used.
const ACHROMATIC_CHROMA: f64 = 1e-4;

/// CSS `color-mix(in oklch, a <weight>, b)`: `weight` of `a` (0..1), the rest
/// `b`, hue along the shorter arc, an achromatic side taking the other's hue.
pub(crate) fn mix_oklch(a: Linear, b: Linear, weight: f64) -> Linear {
    let x = a.to_oklch();
    let y = b.to_oklch();
    let mut hue_a = x.h;
    let mut hue_b = y.h;
    if x.c < ACHROMATIC_CHROMA {
        hue_a = hue_b;
    }
    if y.c < ACHROMATIC_CHROMA {
        hue_b = hue_a;
    }
    let mut delta = hue_b - hue_a;
    if delta > 180.0 {
        delta -= 360.0;
    }
    if delta < -180.0 {
        delta += 360.0;
    }
    Oklch {
        l: x.l * weight + y.l * (1.0 - weight),
        c: x.c * weight + y.c * (1.0 - weight),
        h: hue_a + delta * (1.0 - weight),
    }
    .to_linear()
}

/// `color-mix(in oklch, a <weight>, b)` where `b` has alpha `b_alpha` and `a`
/// is opaque: lightness and chroma premultiplied by alpha, hue not, as CSS
/// mixes alpha in a polar space.
pub(crate) fn mix_oklch_over_alpha(a: Linear, b: Linear, b_alpha: f64, weight: f64) -> Color {
    let x = a.to_oklch();
    let y = b.to_oklch();
    let alpha = weight + b_alpha * (1.0 - weight);
    let premultiplied = |p: f64, q: f64| (p * weight + q * b_alpha * (1.0 - weight)) / alpha;
    let hue = if y.c < ACHROMATIC_CHROMA {
        x.h
    } else if x.c < ACHROMATIC_CHROMA {
        y.h
    } else {
        let mut delta = y.h - x.h;
        if delta > 180.0 {
            delta -= 360.0;
        }
        if delta < -180.0 {
            delta += 360.0;
        }
        x.h + delta * (1.0 - weight)
    };
    Oklch {
        l: premultiplied(x.l, y.l),
        c: premultiplied(x.c, y.c),
        h: hue,
    }
    .to_linear()
    .with_alpha(alpha)
}

/// A colour with alpha, gamma-encoded sRGB channels, for `in srgb` mixes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Srgba {
    pub rgb: [f64; 3],
    pub alpha: f64,
}

impl Srgba {
    pub(crate) fn opaque(color: Linear) -> Self {
        Srgba {
            rgb: color.gamma(),
            alpha: 1.0,
        }
    }

    pub(crate) fn color(self) -> Color {
        let [r, g, b] = self.rgb.map(byte);
        Color {
            r,
            g,
            b,
            a: byte(self.alpha),
        }
    }
}

/// CSS `color-mix(in srgb, a <weight>, b)`, premultiplied as CSS mixes alpha.
/// `b` of `None` is `transparent`.
pub(crate) fn mix_srgb(a: Srgba, b: Option<Srgba>, weight: f64) -> Srgba {
    let Some(b) = b else {
        return Srgba {
            rgb: a.rgb,
            alpha: a.alpha * weight,
        };
    };
    let alpha = a.alpha * weight + b.alpha * (1.0 - weight);
    let mut rgb = [0.0; 3];
    for (i, out) in rgb.iter_mut().enumerate() {
        let premultiplied = a.rgb[i] * a.alpha * weight + b.rgb[i] * b.alpha * (1.0 - weight);
        *out = if alpha == 0.0 {
            0.0
        } else {
            premultiplied / alpha
        };
    }
    Srgba { rgb, alpha }
}

/// `color-mix(in srgb, a <weight>, b)` on opaque colours, as the desktop's
/// contrast code does it: each side clipped to sRGB first.
pub(crate) fn mix_srgb_clipped(a: Linear, b: Linear, weight: f64) -> Linear {
    let a = a.gamma().map(|c| c.clamp(0.0, 1.0));
    let b = b.gamma().map(|c| c.clamp(0.0, 1.0));
    Linear([0, 1, 2].map(|i| to_linear(a[i] * weight + b[i] * (1.0 - weight))))
}

/// WCAG contrast ratio, 1 to 21.
pub(crate) fn contrast_ratio(a: Linear, b: Linear) -> f64 {
    let x = a.luminance();
    let y = b.luminance();
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_short_and_long_hex_in_either_case() {
        assert_eq!(parse_hex("#fC0"), Some([0xff, 0xcc, 0x00]));
        assert_eq!(parse_hex(" #1A1c12 "), Some([0x1a, 0x1c, 0x12]));
        assert_eq!(parse_hex("1a1c12"), None);
        assert_eq!(parse_hex("#1a1c1"), None);
        assert_eq!(parse_hex("#1a1c12ff"), None);
        assert_eq!(parse_hex("#ggg"), None);
        assert_eq!(parse_hex("rgb(0 0 0)"), None);
    }

    #[test]
    fn oklch_round_trips_to_the_same_bytes() {
        for rgb in [
            [0x1a, 0x1c, 0x12],
            [0xff, 0xff, 0xff],
            [0, 0, 0xff],
            [0x96, 0xc8, 0x36],
        ] {
            let color = Linear::from_bytes(rgb);
            let back = color.to_oklch().to_linear().opaque();
            assert_eq!([back.r, back.g, back.b], rgb);
        }
    }

    #[test]
    fn writes_alpha_only_when_not_opaque() {
        let color = Linear::from_bytes([0x96, 0xc8, 0x36]);
        assert_eq!(color.opaque().hex(), "#96c836");
        assert_eq!(color.with_alpha(0.07).hex(), "#96c83612");
    }

    #[test]
    fn contrast_of_black_on_white_is_21() {
        assert!((contrast_ratio(Linear::BLACK, Linear::WHITE) - 21.0).abs() < 1e-9);
    }
}
