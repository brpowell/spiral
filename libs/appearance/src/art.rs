//! Visualizer colours from album art: the swatches a visualizer's
//! `trackMetadata.artColors` carries, the same on the desktop and every device.
//!
//! The swatches are picked as node-vibrant 4.0.4 picks them (its MMCQ quantizer
//! and default generator, ported below), then ordered and evened out as the
//! desktop's `extractPaletteFromImageUrl` does (`apps/desktop/src/lib/ui/palette.ts`).
//! `tests/art_spec.json` holds the values node-vibrant and that code compute;
//! the README says how to regenerate it.
//!
//! The quantizer and generator are a port of node-vibrant
//! (<https://github.com/Vibrant-Colors/node-vibrant>), MIT licence:
//! Copyright (c) 2015 Jari Zwarts, Copyright (c) 2015 AKFish. Permission is
//! hereby granted, free of charge, to any person obtaining a copy of this
//! software and associated documentation files (the "Software"), to deal in the
//! Software without restriction, including without limitation the rights to
//! use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
//! of the Software, and to permit persons to whom the Software is furnished to
//! do so, subject to the following conditions: The above copyright notice and
//! this permission notice shall be included in all copies or substantial
//! portions of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY
//! OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
//! OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
//! NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
//! OR OTHER DEALINGS IN THE SOFTWARE.

/// The longest side art is sampled at. node-vibrant samples the desktop's
/// covers at a fifth of their size; this keeps the work the same for any art.
pub const ART_SAMPLE_SIDE: u32 = 128;

/// Spiral green: the palette with neither art nor a usable accent.
const FALLBACK_PALETTE: [&str; 5] = ["#96c836", "#c4e070", "#7ab01c", "#3f6410", "#e4ecb4"];

/// The colours for a visualizer from album art: up to five swatches, or shades
/// of `fallback_accent` (Spiral green without one) when the art has no usable
/// colour. `rgba` is `width × height` pixels, 4 bytes each, unpremultiplied.
/// Art of any size is sampled down to [`ART_SAMPLE_SIDE`].
pub fn art_palette(
    rgba: &[u8],
    width: u32,
    height: u32,
    fallback_accent: Option<&str>,
) -> Vec<String> {
    palette_or_default(art_swatches(rgba, width, height), fallback_accent)
}

/// The art's own swatches, evened out, without the fallback: empty when the art
/// has no usable colour. For a client that picks the cover's colours once and
/// the accent later (see [`palette_or_default`]).
pub fn art_swatches(rgba: &[u8], width: u32, height: u32) -> Vec<String> {
    let colors = sample(rgba, width, height)
        .and_then(|pixels| vibrant_swatches(&pixels))
        .unwrap_or_default();
    if colors.is_empty() {
        colors
    } else {
        normalize_palette(&colors)
    }
}

/// `swatches` from [`art_swatches`], or shades of the accent when there are
/// none (no art, or none usable).
pub fn palette_or_default(swatches: Vec<String>, accent: Option<&str>) -> Vec<String> {
    if swatches.is_empty() {
        default_palette(accent)
    } else {
        swatches
    }
}
/// The palette without art: shades of the accent, or Spiral green when the
/// accent isn't `#rrggbb`. The desktop's `getDefaultPalette`.
pub fn default_palette(accent: Option<&str>) -> Vec<String> {
    let derived = accent.and_then(palette_from_accent);
    normalize_palette(
        &derived.unwrap_or_else(|| FALLBACK_PALETTE.iter().map(|s| s.to_string()).collect()),
    )
}

// MARK: Sampling

/// `rgba` area-averaged down so its longest side is at most
/// [`ART_SAMPLE_SIDE`]. None when the buffer doesn't match its size.
fn sample(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let longest = w.max(h);
    if longest <= ART_SAMPLE_SIDE as usize {
        return Some(rgba.to_vec());
    }
    let scale = ART_SAMPLE_SIDE as f64 / longest as f64;
    let (sw, sh) = (
        ((w as f64 * scale).round() as usize).max(1),
        ((h as f64 * scale).round() as usize).max(1),
    );
    let mut out = Vec::with_capacity(sw * sh * 4);
    for y in 0..sh {
        let (y0, y1) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1));
        for x in 0..sw {
            let (x0, x1) = (x * w / sw, ((x + 1) * w / sw).max(x * w / sw + 1));
            let mut sum = [0u64; 4];
            for row in y0..y1 {
                for col in x0..x1 {
                    let at = (row * w + col) * 4;
                    let a = rgba[at + 3] as u64;
                    // Colour weighted by alpha, so transparent pixels don't darken.
                    for c in 0..3 {
                        sum[c] += rgba[at + c] as u64 * a;
                    }
                    sum[3] += a;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            for c in 0..3 {
                out.push(((sum[c] + sum[3] / 2).checked_div(sum[3]).unwrap_or(0)) as u8);
            }
            out.push(((sum[3] + n / 2) / n) as u8);
        }
    }
    Some(out)
}

// MARK: node-vibrant

const SIGBITS: u32 = 5;
const RSHIFT: u32 = 8 - SIGBITS;
const COLOR_COUNT: usize = 64;
const FRACT_BY_POPULATIONS: f64 = 0.75;

fn color_index(r: usize, g: usize, b: usize) -> usize {
    (r << (2 * SIGBITS)) + (g << SIGBITS) + b
}

struct Histogram {
    hist: Vec<u32>,
}

#[derive(Clone, Copy)]
struct VBox {
    r1: usize,
    r2: usize,
    g1: usize,
    g2: usize,
    b1: usize,
    b2: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    R,
    G,
    B,
}

impl VBox {
    fn volume(&self) -> u64 {
        ((self.r2 - self.r1 + 1) * (self.g2 - self.g1 + 1) * (self.b2 - self.b1 + 1)) as u64
    }

    fn count(&self, h: &Histogram) -> u64 {
        let mut c = 0u64;
        for r in self.r1..=self.r2 {
            for g in self.g1..=self.g2 {
                for b in self.b1..=self.b2 {
                    c += h.hist[color_index(r, g, b)] as u64;
                }
            }
        }
        c
    }

    fn avg(&self, h: &Histogram) -> [f64; 3] {
        let mult = (1u32 << RSHIFT) as f64;
        let (mut ntot, mut rs, mut gs, mut bs) = (0f64, 0f64, 0f64, 0f64);
        for r in self.r1..=self.r2 {
            for g in self.g1..=self.g2 {
                for b in self.b1..=self.b2 {
                    let n = h.hist[color_index(r, g, b)] as f64;
                    if n == 0.0 {
                        continue;
                    }
                    ntot += n;
                    rs += n * (r as f64 + 0.5) * mult;
                    gs += n * (g as f64 + 0.5) * mult;
                    bs += n * (b as f64 + 0.5) * mult;
                }
            }
        }
        if ntot > 0.0 {
            [
                (rs / ntot).trunc(),
                (gs / ntot).trunc(),
                (bs / ntot).trunc(),
            ]
        } else {
            [
                (mult * (self.r1 + self.r2 + 1) as f64 / 2.0).trunc(),
                (mult * (self.g1 + self.g2 + 1) as f64 / 2.0).trunc(),
                (mult * (self.b1 + self.b2 + 1) as f64 / 2.0).trunc(),
            ]
        }
    }

    fn range(&self, axis: Axis) -> (usize, usize) {
        match axis {
            Axis::R => (self.r1, self.r2),
            Axis::G => (self.g1, self.g2),
            Axis::B => (self.b1, self.b2),
        }
    }

    fn with_range(mut self, axis: Axis, lo: usize, hi: usize) -> Self {
        match axis {
            Axis::R => (self.r1, self.r2) = (lo, hi),
            Axis::G => (self.g1, self.g2) = (lo, hi),
            Axis::B => (self.b1, self.b2) = (lo, hi),
        }
        self
    }

    /// node-vibrant's `VBox.split`: none, one (a copy) or two boxes.
    fn split(&self, h: &Histogram) -> Vec<VBox> {
        let count = self.count(h);
        if count == 0 {
            return vec![];
        }
        if count == 1 {
            return vec![*self];
        }
        let (rw, gw, bw) = (
            self.r2 - self.r1 + 1,
            self.g2 - self.g1 + 1,
            self.b2 - self.b1 + 1,
        );
        let maxw = rw.max(gw).max(bw);
        let axis = if maxw == rw {
            Axis::R
        } else if maxw == gw {
            Axis::G
        } else {
            Axis::B
        };
        let (d1, d2) = self.range(axis);
        let mut acc = vec![0u64; d2 + 1];
        let mut total = 0u64;
        for (d, slot) in acc.iter_mut().enumerate().skip(d1) {
            total += self.with_range(axis, d, d).count(h);
            *slot = total;
        }
        let mut split_point: i64 = -1;
        let mut reverse = vec![0u64; acc.len()];
        for (i, &d) in acc.iter().enumerate() {
            if d == 0 {
                continue;
            }
            if split_point < 0 && d as f64 > total as f64 / 2.0 {
                split_point = i as i64;
            }
            reverse[i] = total - d;
        }
        let (d1i, d2i) = (d1 as i64, d2 as i64);
        let left = split_point - d1i;
        let right = d2i - split_point;
        let mut cut = if left <= right {
            ((d2i - 1).min((split_point as f64 + right as f64 / 2.0).trunc() as i64)).max(0)
        } else {
            (d1i.max((split_point as f64 - 1.0 - left as f64 / 2.0).trunc() as i64)).min(d2i)
        };
        while (cut as usize) < acc.len() && acc[cut as usize] == 0 {
            cut += 1;
        }
        let mut c2 = reverse.get(cut as usize).copied().unwrap_or(0);
        while c2 == 0 && cut > 0 && acc[cut as usize - 1] != 0 {
            cut -= 1;
            c2 = reverse[cut as usize];
        }
        let cut = cut as usize;
        vec![
            self.with_range(axis, d1, cut),
            self.with_range(axis, cut + 1, d2),
        ]
    }
}

/// node-vibrant's `PQueue`: sorted (stably) on demand, popped from the end.
fn split_boxes(boxes: &mut Vec<VBox>, target: f64, h: &Histogram, key: &dyn Fn(&VBox) -> f64) {
    let mut last = boxes.len();
    while (boxes.len() as f64) < target {
        boxes.sort_by(|a, b| {
            key(a)
                .partial_cmp(&key(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let Some(vbox) = boxes.pop() else { break };
        if vbox.count(h) == 0 {
            break;
        }
        let parts = vbox.split(h);
        let Some(&first) = parts.first() else { break };
        boxes.push(first);
        if let Some(&second) = parts.get(1) {
            if second.count(h) > 0 {
                boxes.push(second);
            }
        }
        if boxes.len() == last {
            break;
        }
        last = boxes.len();
    }
}

struct Swatch {
    rgb: [f64; 3],
    population: u64,
}

impl Swatch {
    fn hsl(&self) -> [f64; 3] {
        vibrant_rgb_to_hsl(self.rgb)
    }

    /// node-vibrant's `rgbToHex`: channels truncated toward zero.
    fn hex(&self) -> String {
        let [r, g, b] = self.rgb.map(|c| (c.trunc() as i64).clamp(0, 255));
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

/// MMCQ over the pixels node-vibrant's default filter keeps. None when none
/// are kept.
fn quantize(rgba: &[u8]) -> Option<Vec<Swatch>> {
    let mut hist = vec![0u32; 1 << (3 * SIGBITS)];
    let (mut rmin, mut rmax, mut gmin, mut gmax, mut bmin, mut bmax) =
        (usize::MAX, 0, usize::MAX, 0, usize::MAX, 0);
    let mut kept = 0;
    for px in rgba.chunks_exact(4) {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        // The default filter: opaque enough, and not near-white.
        if a < 125 || (r > 250 && g > 250 && b > 250) {
            continue;
        }
        kept += 1;
        let (r, g, b) = (
            (r >> RSHIFT) as usize,
            (g >> RSHIFT) as usize,
            (b >> RSHIFT) as usize,
        );
        hist[color_index(r, g, b)] += 1;
        (rmin, rmax) = (rmin.min(r), rmax.max(r));
        (gmin, gmax) = (gmin.min(g), gmax.max(g));
        (bmin, bmax) = (bmin.min(b), bmax.max(b));
    }
    if kept == 0 {
        return None;
    }
    let h = Histogram { hist };
    let mut boxes = vec![VBox {
        r1: rmin,
        r2: rmax,
        g1: gmin,
        g2: gmax,
        b1: bmin,
        b2: bmax,
    }];
    split_boxes(
        &mut boxes,
        FRACT_BY_POPULATIONS * COLOR_COUNT as f64,
        &h,
        &|v| v.count(&h) as f64,
    );
    let target = COLOR_COUNT as f64 - boxes.len() as f64;
    split_boxes(&mut boxes, target, &h, &|v| {
        v.count(&h) as f64 * v.volume() as f64
    });
    boxes.sort_by(|a, b| {
        let (ka, kb) = (
            a.count(&h) as f64 * a.volume() as f64,
            b.count(&h) as f64 * b.volume() as f64,
        );
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    Some(
        boxes
            .iter()
            .rev()
            .map(|v| Swatch {
                rgb: v.avg(&h),
                population: v.count(&h),
            })
            .collect(),
    )
}

const TARGET_DARK_LUMA: f64 = 0.26;
const MAX_DARK_LUMA: f64 = 0.45;
const MIN_LIGHT_LUMA: f64 = 0.55;
const TARGET_LIGHT_LUMA: f64 = 0.74;
const MIN_NORMAL_LUMA: f64 = 0.3;
const TARGET_NORMAL_LUMA: f64 = 0.5;
const MAX_NORMAL_LUMA: f64 = 0.7;
const TARGET_MUTES_SATURATION: f64 = 0.3;
const MAX_MUTES_SATURATION: f64 = 0.4;
const TARGET_VIBRANT_SATURATION: f64 = 1.0;
const MIN_VIBRANT_SATURATION: f64 = 0.35;
const WEIGHT_SATURATION: f64 = 3.0;
const WEIGHT_LUMA: f64 = 6.5;
const WEIGHT_POPULATION: f64 = 0.5;

/// A palette slot: one of the quantized swatches, or a colour made up for an
/// empty slot.
#[derive(Clone, Copy)]
enum Pick {
    Found(usize),
    Made([f64; 3]),
}

#[derive(Default)]
struct Palette {
    vibrant: Option<Pick>,
    dark_vibrant: Option<Pick>,
    light_vibrant: Option<Pick>,
    muted: Option<Pick>,
    dark_muted: Option<Pick>,
    light_muted: Option<Pick>,
}

impl Palette {
    fn selected(&self, i: usize) -> bool {
        [
            self.vibrant,
            self.dark_vibrant,
            self.light_vibrant,
            self.muted,
            self.dark_muted,
            self.light_muted,
        ]
        .iter()
        .any(|p| matches!(p, Some(Pick::Found(j)) if *j == i))
    }
}

#[allow(clippy::too_many_arguments)]
fn find_variation(
    palette: &Palette,
    swatches: &[Swatch],
    max_population: f64,
    target_luma: f64,
    min_luma: f64,
    max_luma: f64,
    target_saturation: f64,
    min_saturation: f64,
    max_saturation: f64,
) -> Option<Pick> {
    let mut best: Option<(usize, f64)> = None;
    for (i, swatch) in swatches.iter().enumerate() {
        let [_, s, l] = swatch.hsl();
        if s >= min_saturation
            && s <= max_saturation
            && l >= min_luma
            && l <= max_luma
            && !palette.selected(i)
        {
            let value = weighted_mean(&[
                (1.0 - (s - target_saturation).abs(), WEIGHT_SATURATION),
                (1.0 - (l - target_luma).abs(), WEIGHT_LUMA),
                (swatch.population as f64 / max_population, WEIGHT_POPULATION),
            ]);
            if best.is_none() || value > best.map_or(0.0, |(_, v)| v) {
                best = Some((i, value));
            }
        }
    }
    best.map(|(i, _)| Pick::Found(i))
}

/// node-vibrant skips a zero value as well as a zero weight.
fn weighted_mean(pairs: &[(f64, f64)]) -> f64 {
    let (mut sum, mut weights) = (0.0, 0.0);
    for &(value, weight) in pairs {
        if value == 0.0 || weight == 0.0 || value.is_nan() {
            continue;
        }
        sum += value * weight;
        weights += weight;
    }
    sum / weights
}

/// The default generator's swatches, in the desktop's order (Vibrant,
/// LightVibrant, Muted, DarkVibrant, LightMuted; DarkMuted is left out), as hex.
/// None when no pixel is kept; empty when no slot is filled.
fn vibrant_swatches(rgba: &[u8]) -> Option<Vec<String>> {
    let swatches = quantize(rgba)?;
    let max_population = swatches.iter().map(|s| s.population).max().unwrap_or(0) as f64;
    let mut p = Palette::default();
    let find = |p: &Palette, t, lo, hi, ts, slo, shi| {
        find_variation(p, &swatches, max_population, t, lo, hi, ts, slo, shi)
    };
    p.vibrant = find(
        &p,
        TARGET_NORMAL_LUMA,
        MIN_NORMAL_LUMA,
        MAX_NORMAL_LUMA,
        TARGET_VIBRANT_SATURATION,
        MIN_VIBRANT_SATURATION,
        1.0,
    );
    p.light_vibrant = find(
        &p,
        TARGET_LIGHT_LUMA,
        MIN_LIGHT_LUMA,
        1.0,
        TARGET_VIBRANT_SATURATION,
        MIN_VIBRANT_SATURATION,
        1.0,
    );
    p.dark_vibrant = find(
        &p,
        TARGET_DARK_LUMA,
        0.0,
        MAX_DARK_LUMA,
        TARGET_VIBRANT_SATURATION,
        MIN_VIBRANT_SATURATION,
        1.0,
    );
    p.muted = find(
        &p,
        TARGET_NORMAL_LUMA,
        MIN_NORMAL_LUMA,
        MAX_NORMAL_LUMA,
        TARGET_MUTES_SATURATION,
        0.0,
        MAX_MUTES_SATURATION,
    );
    p.light_muted = find(
        &p,
        TARGET_LIGHT_LUMA,
        MIN_LIGHT_LUMA,
        1.0,
        TARGET_MUTES_SATURATION,
        0.0,
        MAX_MUTES_SATURATION,
    );
    p.dark_muted = find(
        &p,
        TARGET_DARK_LUMA,
        0.0,
        MAX_DARK_LUMA,
        TARGET_MUTES_SATURATION,
        0.0,
        MAX_MUTES_SATURATION,
    );

    let rgb = |pick: Pick| match pick {
        Pick::Found(i) => swatches[i].rgb,
        Pick::Made(rgb) => rgb,
    };
    let hsl = |pick: Pick| vibrant_rgb_to_hsl(rgb(pick));
    let made = |pick: Pick, l: f64| {
        let [h, s, _] = hsl(pick);
        Some(Pick::Made(vibrant_hsl_to_rgb(h, s, l)))
    };
    // node-vibrant's `_generateEmptySwatches`, quirks and all.
    if p.vibrant.is_none() && p.dark_vibrant.is_none() && p.light_vibrant.is_none() {
        if let Some(dm) = p.dark_muted {
            p.dark_vibrant = made(dm, TARGET_DARK_LUMA);
        }
        if let Some(lm) = p.light_muted {
            p.dark_vibrant = made(lm, TARGET_DARK_LUMA);
        }
    }
    if p.vibrant.is_none() {
        if let Some(dv) = p.dark_vibrant {
            p.vibrant = made(dv, TARGET_NORMAL_LUMA);
        } else if let Some(lv) = p.light_vibrant {
            p.vibrant = made(lv, TARGET_NORMAL_LUMA);
        }
    }
    if p.dark_vibrant.is_none() {
        if let Some(v) = p.vibrant {
            p.dark_vibrant = made(v, TARGET_DARK_LUMA);
        }
    }
    if p.light_vibrant.is_none() {
        if let Some(v) = p.vibrant {
            p.light_vibrant = made(v, TARGET_LIGHT_LUMA);
        }
    }
    if p.muted.is_none() {
        if let Some(v) = p.vibrant {
            p.muted = made(v, TARGET_MUTES_SATURATION);
        }
    }
    if p.dark_muted.is_none() {
        if let Some(dv) = p.dark_vibrant {
            p.dark_muted = made(dv, TARGET_MUTES_SATURATION);
        }
    }
    if p.light_muted.is_none() {
        if let Some(lv) = p.light_vibrant {
            p.light_muted = made(lv, TARGET_MUTES_SATURATION);
        }
    }
    let hex = |pick: Pick| {
        Swatch {
            rgb: rgb(pick),
            population: 0,
        }
        .hex()
    };
    Some(
        [
            p.vibrant,
            p.light_vibrant,
            p.muted,
            p.dark_vibrant,
            p.light_muted,
        ]
        .into_iter()
        .flatten()
        .map(hex)
        .collect(),
    )
}

fn vibrant_rgb_to_hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return [0.0, 0.0, l];
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, s, l]
}

fn vibrant_hsl_to_rgb(h: f64, s: f64, l: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l * 255.0; 3];
    }
    let hue = |p: f64, q: f64, mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    [
        hue(p, q, h + 1.0 / 3.0) * 255.0,
        hue(p, q, h) * 255.0,
        hue(p, q, h - 1.0 / 3.0) * 255.0,
    ]
}

// MARK: The desktop's own steps (palette.ts)

/// A swatch may sit this far below the palette's median lightness.
const MIN_LIGHTNESS_OF_MEDIAN: f64 = 0.8;

fn parse_rgb(hex: &str) -> Option<[f64; 3]> {
    let hex = hex.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([
        ((n >> 16) & 255) as f64,
        ((n >> 8) & 255) as f64,
        (n & 255) as f64,
    ])
}

/// palette.ts `hslOf`: hue in degrees.
fn hsl_of([r, g, b]: [f64; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if max == r {
        ((g - b) / d) % 6.0
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, l)
}

/// palette.ts `hexFromHsl`.
fn hex_from_hsl(h: f64, s: f64, l: f64) -> String {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r, g, b) = if hp < 1.0 {
        (c, x, 0.0)
    } else if hp < 2.0 {
        (x, c, 0.0)
    } else if hp < 3.0 {
        (0.0, c, x)
    } else if hp < 4.0 {
        (0.0, x, c)
    } else if hp < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = l - c / 2.0;
    // JavaScript's Math.round: halves go up.
    let channel = |v: f64| ((v + m).clamp(0.0, 1.0) * 255.0 + 0.5).floor() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
}

/// palette.ts `normalizeVisualizerPalette`: swatches much darker than the
/// palette's median are raised to a visible shade of themselves.
pub fn normalize_palette(colors: &[String]) -> Vec<String> {
    let parsed: Vec<Option<[f64; 3]>> = colors.iter().map(|c| parse_rgb(c)).collect();
    let lightness: Vec<Option<f64>> = parsed
        .iter()
        .map(|rgb| rgb.map(|rgb| hsl_of(rgb).2))
        .collect();
    let mut known: Vec<f64> = lightness.iter().flatten().copied().collect();
    if known.is_empty() {
        return colors.to_vec();
    }
    known.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = known[known.len() / 2] * MIN_LIGHTNESS_OF_MEDIAN;
    colors
        .iter()
        .zip(parsed.iter().zip(&lightness))
        .map(|(hex, (rgb, l))| match (rgb, l) {
            (Some(rgb), Some(l)) if *l < floor => {
                let (h, s, _) = hsl_of(*rgb);
                hex_from_hsl(h, s, floor)
            }
            _ => hex.clone(),
        })
        .collect()
}

fn clamp_lightness(l: f64) -> f64 {
    l.clamp(0.08, 0.92)
}

/// palette.ts `paletteFromAccent`.
fn palette_from_accent(accent: &str) -> Option<Vec<String>> {
    let rgb = parse_rgb(accent)?;
    let (h, s, l) = hsl_of(rgb);
    Some(vec![
        accent.to_string(),
        hex_from_hsl(h, s * 0.9, clamp_lightness(l + 0.15)),
        hex_from_hsl(h, s, clamp_lightness(l - 0.08)),
        hex_from_hsl(h, s, clamp_lightness(l * 0.55)),
        hex_from_hsl(h, s * 0.6, clamp_lightness(l + 0.3)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(side: usize) -> Vec<u8> {
        let mut px = Vec::with_capacity(side * side * 4);
        for y in 0..side {
            for x in 0..side {
                px.extend_from_slice(match (x * 4 / side, y * 2 / side) {
                    (0, _) => &[200, 30, 40, 255],
                    (1, 0) => &[20, 90, 200, 255],
                    (1, _) => &[240, 220, 60, 255],
                    (2, _) => &[30, 160, 90, 255],
                    _ => &[120, 60, 170, 255],
                });
            }
        }
        px
    }

    #[test]
    fn large_art_is_sampled_to_the_same_colours() {
        let small = art_palette(&blocks(128), 128, 128, None);
        assert_eq!(art_palette(&blocks(1024), 1024, 1024, None), small);
        assert_ne!(small, default_palette(None));
    }

    #[test]
    fn sampling_keeps_the_shape_and_weights_colour_by_alpha() {
        // 256 × 128: every other column transparent black, the rest opaque red.
        let (w, h) = (256usize, 128usize);
        let mut px = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                px.extend_from_slice(if x % 2 == 0 {
                    &[0, 0, 0, 0]
                } else {
                    &[255, 0, 0, 255]
                });
            }
        }
        let out = sample(&px, w as u32, h as u32).unwrap();
        assert_eq!(out.len(), 128 * 64 * 4);
        // Red at half alpha, not a darkened red.
        assert!(out
            .chunks_exact(4)
            .all(|p| p[0] == 255 && p[1] == 0 && p[3] == 128));
    }

    #[test]
    fn a_bad_buffer_gets_the_fallback() {
        let accent = Some("#e0457b");
        assert_eq!(
            art_palette(&[1, 2, 3], 1, 1, accent),
            default_palette(accent)
        );
        assert_eq!(art_palette(&[], 0, 0, accent), default_palette(accent));
        assert_eq!(
            art_palette(&[0; 16], u32::MAX, u32::MAX, accent),
            default_palette(accent)
        );
    }
}
