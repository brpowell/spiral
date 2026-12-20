use crate::activity_log::{self, LogLevel};
use crate::commands::library::DbState;
use crate::ids::TrackId;
use crate::metadata_writer::MetadataWriteError;
use crate::rating_tags;
use crate::source_scan;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const DEBOUNCE_MS: u64 = 500;
const RETRY_DELAY_MS: u64 = 2_000;

static GENERATION: AtomicU64 = AtomicU64::new(0);

struct PendingWrite {
    file_path: PathBuf,
    canonical: u8,
    generation: u64,
}

struct RatingSyncInner {
    pending: HashMap<TrackId, PendingWrite>,
}

#[derive(Clone)]
pub struct RatingSync(Arc<Mutex<RatingSyncInner>>);

impl RatingSync {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(RatingSyncInner {
            pending: HashMap::new(),
        })))
    }

    /// Drop pending tag writes (e.g. after library relocation) and invalidate
    /// in-flight debounce generations so they no longer write old paths.
    pub fn clear_pending(&self) {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.0.lock() {
            guard.pending.clear();
        }
    }
}

pub fn schedule_rating_file_write(
    app: AppHandle,
    sync: &RatingSync,
    track_id: &TrackId,
    file_path: String,
    canonical: u8,
) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let track_id = track_id.clone();
    {
        let mut guard = sync.0.lock().expect("rating sync mutex poisoned");
        guard.pending.insert(
            track_id.clone(),
            PendingWrite {
                file_path: PathBuf::from(file_path),
                canonical,
                generation,
            },
        );
    }

    let sync = sync.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(DEBOUNCE_MS));

        let write = {
            let mut guard = sync.0.lock().expect("rating sync mutex poisoned");
            match guard.pending.get(&track_id) {
                Some(pending) if pending.generation == generation => {
                    guard.pending.remove(&track_id)
                }
                _ => None,
            }
        };

        let Some(write) = write else {
            return;
        };

        run_file_write(&app, &track_id, &write.file_path, write.canonical, false);
    });
}

fn run_file_write(
    app: &AppHandle,
    track_id: &TrackId,
    file_path: &PathBuf,
    canonical: u8,
    is_retry: bool,
) {
    let write = || rating_tags::write_rating_to_file(file_path, canonical);
    // Recorded as Spiral's own write, so the track keeps its audio_version.
    let result = match app.try_state::<DbState>() {
        Some(db) => source_scan::own_write(&db.0, track_id, file_path, write),
        None => write(),
    };

    match result {
        Ok(()) => {}
        Err(MetadataWriteError::UnsupportedFormat(_)) => {}
        Err(err) => {
            let message = err.into_message();
            activity_log::log(
                LogLevel::Warn,
                "library",
                if is_retry {
                    format!("Rating file sync failed after retry for track {track_id}")
                } else {
                    format!("Rating file sync failed for track {track_id}")
                },
                Some(serde_json::json!({
                    "trackId": track_id,
                    "filePath": file_path,
                    "canonical": canonical,
                    "error": message,
                    "retry": is_retry,
                })),
            );

            if !is_retry {
                let app = app.clone();
                let file_path = file_path.clone();
                let track_id = track_id.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
                    run_file_write(&app, &track_id, &file_path, canonical, true);
                });
            }
        }
    }
}
