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

/// Covers larger than this on a side aren't decoded (a hostile or broken
/// file shouldn't cost gigabytes).
const MAX_SIDE: u32 = 8192;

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

fn decode(path: &Path) -> Option<image::RgbaImage> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    Some(image.into_rgba8())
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
