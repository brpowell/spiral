//! A cover's colours for visualizers (`trackMetadata.artColors`), picked by
//! `spiral_appearance` so the desktop and every device agree on them.
//!
//! The cover is decoded with the `image` crate and handed over whole;
//! `spiral_appearance` samples it to 128 px on its longest side. Results are
//! kept per file and modification time, so a cover is read once until it
//! changes.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::UNIX_EPOCH;

/// Covers whose swatches are kept.
const CACHE_LIMIT: usize = 256;

/// The most a cover's decode may allocate. Its RGBA copy is as large again,
/// so a cover costs at most about twice this. 64 MB fits a 4096 px square,
/// far beyond any real cover; a hostile or broken file is refused before
/// its pixels are allocated.
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

type Key = (String, u128);

#[derive(Default)]
struct Cache {
    swatches: HashMap<Key, Vec<String>>,
    order: VecDeque<Key>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn modified_ns(path: &Path) -> Option<u128> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_nanos())
}

/// The cover's own swatches, or an empty list when it can't be read or has no
/// usable colour (the caller then uses the theme accent's shades).
pub fn art_swatches(path: &Path) -> Vec<String> {
    let Some(modified) = modified_ns(path) else {
        return Vec::new();
    };
    let key = (path.to_string_lossy().into_owned(), modified);
    if let Some(hit) = cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .swatches
        .get(&key)
    {
        return hit.clone();
    }
    let swatches = decode(path).map_or_else(Vec::new, |image| {
        spiral_appearance::art_swatches(image.as_raw(), image.width(), image.height())
    });
    let mut cache = cache().lock().unwrap_or_else(PoisonError::into_inner);
    if cache
        .swatches
        .insert(key.clone(), swatches.clone())
        .is_none()
    {
        cache.order.push_back(key);
    }
    while cache.order.len() > CACHE_LIMIT {
        if let Some(old) = cache.order.pop_front() {
            cache.swatches.remove(&old);
        }
    }
    swatches
}

/// A reader for the cover that refuses to allocate past [`MAX_DECODE_BYTES`].
fn reader(path: &Path) -> Option<image::ImageReader<std::io::BufReader<std::fs::File>>> {
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    Some(reader)
}

fn decode(path: &Path) -> Option<image::RgbaImage> {
    let image = reader(path)?.decode().ok()?;
    // RGBA from an RGB or grey decode is larger than the decode itself.
    let rgba_bytes = u64::from(image.width()) * u64::from(image.height()) * 4;
    (rgba_bytes <= MAX_DECODE_BYTES).then(|| image.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn save(dir: &Path, name: &str, image: &RgbaImage) -> std::path::PathBuf {
        let path = dir.join(name);
        image.save(&path).unwrap();
        path
    }

    #[test]
    fn a_cover_gives_the_crates_swatches() {
        let dir = tempfile::tempdir().unwrap();
        let image = RgbaImage::from_fn(64, 64, |x, _| {
            if x < 32 {
                Rgba([200, 30, 40, 255])
            } else {
                Rgba([20, 90, 200, 255])
            }
        });
        let path = save(dir.path(), "cover.png", &image);
        let swatches = art_swatches(&path);
        assert!(!swatches.is_empty());
        assert_eq!(
            swatches,
            spiral_appearance::art_swatches(image.as_raw(), 64, 64)
        );
    }

    #[test]
    fn unreadable_or_colourless_art_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(art_swatches(&dir.path().join("missing.png")).is_empty());
        let junk = dir.path().join("junk.jpg");
        std::fs::write(&junk, b"not an image").unwrap();
        assert!(art_swatches(&junk).is_empty());
        let white = save(
            dir.path(),
            "white.png",
            &RgbaImage::from_pixel(16, 16, Rgba([255; 4])),
        );
        assert!(art_swatches(&white).is_empty());
    }

    /// A header that claims a huge image is refused before its pixels are
    /// allocated: 20000 × 20000 × 4 bytes would be 1.6 GB.
    #[test]
    fn a_cover_claiming_to_be_huge_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (w, h): (u32, u32) = (20_000, 20_000);
        let mut bmp = Vec::new();
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54 + w * h * 4).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&w.to_le_bytes());
        bmp.extend_from_slice(&h.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        let path = dir.path().join("huge.bmp");
        std::fs::write(&path, &bmp).unwrap();
        // Refused for its size, not for its missing pixels.
        let mut reader = image::ImageReader::open(&path)
            .unwrap()
            .with_guessed_format()
            .unwrap();
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(MAX_DECODE_BYTES);
        reader.limits(limits);
        assert!(matches!(reader.decode(), Err(image::ImageError::Limits(_))));
        assert!(decode(&path).is_none());
        assert!(art_swatches(&path).is_empty());
    }

    #[test]
    fn a_changed_cover_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = save(
            dir.path(),
            "c.png",
            &RgbaImage::from_pixel(16, 16, Rgba([200, 30, 40, 255])),
        );
        let red = art_swatches(&path);
        // A new modification time stands for new art.
        std::thread::sleep(std::time::Duration::from_millis(20));
        save(
            dir.path(),
            "c.png",
            &RgbaImage::from_pixel(16, 16, Rgba([20, 90, 200, 255])),
        );
        assert_ne!(art_swatches(&path), red);
    }
}
