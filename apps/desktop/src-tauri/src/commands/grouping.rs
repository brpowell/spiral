//! Albums and artists, grouped on read by `spiral-grouping`
//! ([`crate::library_grouping`]).

use super::library::DbState;
use crate::library_grouping::{self, LibraryGrouping, TagFields, TagKeys};
use tauri::{AppHandle, Manager};

/// The library's albums and artists. Off the main thread, and the database
/// is only locked while the tags are read, not while they are grouped.
#[tauri::command]
pub async fn get_library_grouping(app: AppHandle) -> Result<LibraryGrouping, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let loaded = {
            let state = app.state::<DbState>();
            let conn = state.0.lock().map_err(|e| e.to_string())?;
            library_grouping::load(&conn).map_err(|e| e.to_string())?
        };
        Ok(library_grouping::group(&loaded))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The grouping keys of tags that are not a library track yet (a CD before
/// import, tags about to be saved), in the order given.
#[tauri::command]
pub fn get_grouping_keys(tags: Vec<TagFields>) -> Vec<TagKeys> {
    tags.iter().map(library_grouping::tag_keys).collect()
}
