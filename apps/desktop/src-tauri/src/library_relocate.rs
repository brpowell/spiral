use crate::commands::library::DbState;
use crate::db;
use crate::file_scan::scan_folder_paths;
use crate::library_organize;
use crate::library_paths;
use crate::lyrics_normalize;
use crate::metadata_reader;
use crate::rating_sync::RatingSync;
use crate::settings::{self, LibrarySettingsPatch, LibrarySettingsResponse, DATABASE_FILE_NAME};
use crate::sources::{self, SourceRoots};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LibraryRelocateMode {
    Move,
    Switch,
    Fresh,
    FreshImport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDestinationInfo {
    pub path: String,
    pub has_database: bool,
    pub audio_file_count: u32,
    pub blocked_reason: Option<String>,
}

fn normalize_path(path: &str) -> PathBuf {
    let trimmed = path.trim();
    PathBuf::from(trimmed)
}

fn try_canonicalize(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ac), Ok(bc)) => ac == bc,
        _ => a == b,
    }
}

fn is_nested(child: &Path, parent: &Path) -> bool {
    let child = try_canonicalize(child);
    let parent = try_canonicalize(parent);
    child != parent && child.starts_with(&parent)
}

/// The open library's sources, as stored: the absolute roots of those
/// outside the Spiral folder, and the Spiral-relative roots of those inside it.
fn library_source_roots(app: &AppHandle) -> (Vec<PathBuf>, Vec<String>) {
    let state = app.state::<DbState>();
    let conn = state.0.lock().unwrap_or_else(|e| e.into_inner());
    let (inside, outside): (Vec<String>, Vec<String>) = sources::stored_roots(&conn)
        .unwrap_or_default()
        .into_iter()
        .map(|(_, root)| root)
        .partition(|root| sources::is_spiral_relative(root));
    (outside.into_iter().map(PathBuf::from).collect(), inside)
}

/// The top-level entries of the Spiral folder to carry along when it moves,
/// besides the database, artwork and packs: `Tracks` (a source or not) and
/// the folder holding each source stored inside the Spiral folder.
fn source_entries_to_move(inside: &[String]) -> Vec<String> {
    let mut entries = vec![settings::MEDIA_DIR_NAME.to_string()];
    for root in inside {
        if let Some(first) = root.split('/').find(|part| !part.is_empty()) {
            if !entries.iter().any(|e| e == first) {
                entries.push(first.to_string());
            }
        }
    }
    entries
}

/// `watched` are the roots of the sources outside the Spiral folder. A
/// library may sit inside one, but not in the same place as one or around
/// one. Sources inside the Spiral folder move along with it.
fn validate_destination(
    current_root: &Path,
    dest: &Path,
    watched: &[PathBuf],
) -> Result<(), String> {
    if dest.as_os_str().is_empty() {
        return Err("Choose a location for the Spiral folder".into());
    }
    if paths_equal(current_root, dest) {
        return Err("That's already where your Spiral folder is".into());
    }
    if is_nested(dest, current_root) {
        return Err(
            "Choose a folder outside your current Spiral folder — nested locations aren't supported"
                .into(),
        );
    }
    if is_nested(current_root, dest) {
        return Err("Choose a folder that doesn't contain your current Spiral folder".into());
    }
    if let Some(root) = watched
        .iter()
        .find(|w| paths_equal(dest, w) || is_nested(w, dest))
    {
        return Err(format!(
            "Choose a folder that isn't the music folder {} and doesn't contain it",
            root.display()
        ));
    }
    Ok(())
}

/// Count audio files under `root` (recursive). Includes `Tracks/` when present.
fn count_audio_unique(root: &Path) -> u32 {
    if !root.is_dir() {
        return 0;
    }
    scan_folder_paths(&root.to_string_lossy())
        .map(|paths| paths.len() as u32)
        .unwrap_or(0)
}

pub fn inspect_library_destination(
    app: &AppHandle,
    path: &str,
) -> Result<LibraryDestinationInfo, String> {
    let dest = normalize_path(path);
    let current = settings::resolved_library_settings(app);
    let current_root = PathBuf::from(&current.library_root);

    let blocked_reason =
        validate_destination(&current_root, &dest, &library_source_roots(app).0).err();

    let has_database = dest.join(DATABASE_FILE_NAME).is_file();
    let audio_file_count = if dest.is_dir() {
        count_audio_unique(&dest)
    } else {
        0
    };

    Ok(LibraryDestinationInfo {
        path: dest.to_string_lossy().into_owned(),
        has_database,
        audio_file_count,
        blocked_reason,
    })
}

fn reopen_db(state: &DbState, path: &Path) -> Result<(), String> {
    let mut guard = state
        .0
        .lock()
        .map_err(|e| format!("database lock poisoned: {e}"))?;
    *guard = db::open_library(path).map_err(|e| format!("failed to open library database: {e}"))?;
    Ok(())
}

fn release_db_to_memory(state: &DbState) -> Result<(), String> {
    let mut guard = state
        .0
        .lock()
        .map_err(|e| format!("database lock poisoned: {e}"))?;
    *guard =
        Connection::open_in_memory().map_err(|e| format!("failed to release database: {e}"))?;
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to)
        .map_err(|e| format!("failed to create directory {}: {e}", to.display()))?;
    for entry in
        fs::read_dir(from).map_err(|e| format!("failed to read {}: {e}", from.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let src = entry.path();
        let dest = to.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to read file type: {e}"))?;
        if file_type.is_dir() {
            copy_dir_recursive(&src, &dest)?;
        } else if file_type.is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(&src, &dest).map_err(|e| {
                format!("failed to copy {} → {}: {e}", src.display(), dest.display())
            })?;
        }
    }
    Ok(())
}

fn remove_path_best_effort(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

/// Move or copy `from` to `to`. Prefers rename (same volume); falls back to
/// copy + remove source.
fn relocate_entry(from: &Path, to: &Path) -> Result<(), String> {
    if !from.exists() {
        return Ok(());
    }
    if to.exists() {
        return Err(format!("Destination already exists: {}", to.display()));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            if from.is_dir() {
                copy_dir_recursive(from, to)?;
            } else {
                fs::copy(from, to).map_err(|e| {
                    format!("failed to copy {} → {}: {e}", from.display(), to.display())
                })?;
            }
            remove_path_best_effort(from);
            Ok(())
        }
    }
}

/// After the Spiral folder moved, carry over art cached in app data, which is
/// keyed by file path, for the tracks of sources inside it. Track rows and the
/// artwork registry need no rewrite: those sources' roots and `Artwork/` paths
/// are stored relative to the Spiral folder, which follows the database.
pub(crate) fn migrate_moved_art_cache(
    app_data: &Path,
    conn: &Connection,
    old_root: &Path,
) -> Result<(), String> {
    let cache_dir = crate::art_cache::art_cache_dir(app_data);
    if !cache_dir.is_dir() {
        return Ok(());
    }
    let cached: std::collections::HashSet<String> = fs::read_dir(&cache_dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.split_once('.').map(|(key, _)| key.to_string())
        })
        .collect();
    let roots = SourceRoots::load(conn).map_err(|e| e.to_string())?;
    for (source_id, stored) in sources::stored_roots(conn).map_err(|e| e.to_string())? {
        if !sources::is_spiral_relative(&stored) {
            continue;
        }
        let old_source_root = sources::join_rel_path(old_root, &stored);
        let rel_paths: Vec<String> = conn
            .prepare("SELECT rel_path FROM tracks WHERE source_id = ?1")
            .and_then(|mut stmt| {
                stmt.query_map(rusqlite::params![source_id], |r| r.get(0))?
                    .collect()
            })
            .map_err(|e| e.to_string())?;
        for rel_path in rel_paths {
            let old_path = sources::join_rel_path(&old_source_root, &rel_path);
            let old_path = old_path.to_string_lossy();
            if !cached.contains(&crate::art_cache::art_cache_key(&old_path)) {
                continue;
            }
            let new_path = roots.resolve(source_id, &rel_path);
            library_organize::migrate_art_cache(app_data, &old_path, &new_path)?;
        }
    }
    Ok(())
}
/// Rewrite linked item paths that live under `olds` (the old Packs folder, as stored and as
/// canonicalized) so they point at the same relative place under `new`.
pub(crate) fn rewrite_linked_paths(stored: &[String], olds: &[PathBuf], new: &Path) -> Vec<String> {
    stored
        .iter()
        .map(|raw| {
            let path = PathBuf::from(raw.trim());
            olds.iter()
                .find_map(|old| path.strip_prefix(old).ok())
                .map(|rest| new.join(rest).to_string_lossy().into_owned())
                .unwrap_or_else(|| raw.clone())
        })
        .collect()
}

fn apply_library_root(app: &AppHandle, new_root: &str) -> Result<LibrarySettingsResponse, String> {
    let resolved = settings::merge_library_settings(
        app,
        LibrarySettingsPatch {
            library_root: Some(new_root.to_string()),
            ..Default::default()
        },
    )?;
    // The Packs folder lives inside the library, so the file watcher follows it.
    crate::packs::retarget_library_packs_watch(app);
    Ok(resolved)
}

/// Add the audio files under `root` to the library where they are. Only files
/// inside a source's folder are added; the rest are skipped.
fn index_audio_in_sources(app: &AppHandle, state: &DbState, root: &Path) -> Result<u32, String> {
    let paths = scan_folder_paths(&root.to_string_lossy())?;
    let app_data = settings::app_data_dir(app)?;
    let lyrics_sidecar = settings::lyrics_sidecar_sync_enabled(app);
    let mut imported = 0u32;
    let roots = crate::sources::LibraryRoots::for_library_root(root);

    let conn = state
        .0
        .lock()
        .map_err(|e| format!("database lock poisoned: {e}"))?;

    for path in paths {
        let input = match metadata_reader::parse_track_metadata(&app_data, &path, lyrics_sidecar) {
            Ok(input) => input,
            Err(err) => {
                eprintln!("fresh import skip {path}: {err}");
                continue;
            }
        };
        let source_id = match crate::sources::source_for_path(&conn, &roots, Path::new(&path)) {
            Ok(Some(id)) => id,
            Ok(None) => {
                eprintln!("fresh import skip {path}: not inside a source folder");
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        match db::save_track(&conn, &input, source_id) {
            Ok(id) => {
                if let Err(e) = crate::source_scan::record_saved_stat(&conn, &id, Path::new(&path))
                {
                    eprintln!("fresh import stat for {path}: {e}");
                }
                if let Err(e) = lyrics_normalize::persist_import_lyrics(&conn, &id, &input.lyrics) {
                    eprintln!("fresh import lyrics for {path}: {e}");
                }
                imported = imported.saturating_add(1);
            }
            Err(e) => eprintln!("fresh import save {path}: {e}"),
        }
    }

    Ok(imported)
}

pub fn relocate_library(
    app: &AppHandle,
    state: &DbState,
    rating_sync: &RatingSync,
    new_root: &str,
    mode: LibraryRelocateMode,
) -> Result<LibrarySettingsResponse, String> {
    let dest = normalize_path(new_root);
    let current = settings::resolved_library_settings(app);
    let current_root = PathBuf::from(&current.library_root);
    let old_db = PathBuf::from(&current.database_path);
    let (outside_roots, inside_roots) = library_source_roots(app);

    validate_destination(&current_root, &dest, &outside_roots)?;

    let dest_db = settings::database_path_for_root(&dest);
    let source_entries = source_entries_to_move(&inside_roots);
    let old_artwork = settings::artwork_folder_for_root(&current_root);
    let dest_artwork = settings::artwork_folder_for_root(&dest);
    let old_packs = current_root.join(crate::packs::LIBRARY_PACKS_DIR_NAME);
    let old_packs_prefixes: Vec<PathBuf> = [Some(old_packs.clone()), old_packs.canonicalize().ok()]
        .into_iter()
        .flatten()
        .collect();
    let dest_packs = dest.join(crate::packs::LIBRARY_PACKS_DIR_NAME);

    match mode {
        LibraryRelocateMode::Move => {
            if dest_db.is_file() {
                return Err(
                    "A Spiral library already exists here. Switch to it instead of moving.".into(),
                );
            }
            for entry in &source_entries {
                let dest_entry = dest.join(entry);
                if dest_entry.is_dir() {
                    let non_empty = fs::read_dir(&dest_entry)
                        .map(|mut d| d.next().is_some())
                        .unwrap_or(false);
                    if non_empty {
                        return Err(format!(
                            "Destination {entry} folder is not empty. Choose an empty folder or switch to an existing library."
                        ));
                    }
                    remove_path_best_effort(&dest_entry);
                } else if dest_entry.exists() {
                    return Err(format!(
                        "Destination already exists: {}",
                        dest_entry.display()
                    ));
                }
            }

            rating_sync.clear_pending();
            release_db_to_memory(state)?;

            let move_result = (|| -> Result<(), String> {
                fs::create_dir_all(&dest)
                    .map_err(|e| format!("Couldn't create the Spiral folder: {e}"))?;
                if old_db.is_file() {
                    relocate_entry(&old_db, &dest_db)?;
                }
                for entry in &source_entries {
                    relocate_entry(&current_root.join(entry), &dest.join(entry))?;
                }
                if old_artwork.is_dir() {
                    relocate_entry(&old_artwork, &dest_artwork)?;
                }
                if old_packs.is_dir() {
                    relocate_entry(&old_packs, &dest_packs)?;
                }
                Ok(())
            })();

            if let Err(err) = move_result {
                let _ = reopen_db(state, &old_db);
                return Err(err);
            }

            // Remove emptied old root if it's now empty (best effort).
            if current_root.is_dir() {
                if let Ok(mut entries) = fs::read_dir(&current_root) {
                    if entries.next().is_none() {
                        remove_path_best_effort(&current_root);
                    }
                }
            }

            match (|| -> Result<LibrarySettingsResponse, String> {
                let conn = db::open(&dest_db).map_err(|e| e.to_string())?;
                migrate_moved_art_cache(&settings::app_data_dir(app)?, &conn, &current_root)?;
                // A copy to another volume gives every artwork file a new modified time.
                crate::artwork_registry::restat_copied_files(&conn, &dest)?;
                drop(conn);

                // Items created in the Library are linked by absolute path; follow the move.
                if dest_packs.is_dir() {
                    let new_packs = dest_packs.canonicalize().unwrap_or(dest_packs.clone());
                    let mut app_settings = settings::read_settings(app);
                    app_settings.linked_item_paths = rewrite_linked_paths(
                        &app_settings.linked_item_paths,
                        &old_packs_prefixes,
                        &new_packs,
                    );
                    settings::write_settings(app, &app_settings)?;
                }

                let resolved = apply_library_root(app, &dest.to_string_lossy())?;
                library_paths::ensure_spiral_library(&resolved)?;
                reopen_db(state, Path::new(&resolved.database_path))?;
                Ok(resolved)
            })() {
                Ok(resolved) => Ok(resolved),
                Err(err) => {
                    // Files may already be at dest; prefer reopening there.
                    if dest_db.is_file() {
                        let _ = apply_library_root(app, &dest.to_string_lossy());
                        let _ = reopen_db(state, &dest_db);
                    } else if old_db.is_file() {
                        let _ = apply_library_root(app, &current.library_root);
                        let _ = reopen_db(state, &old_db);
                    }
                    Err(err)
                }
            }
        }
        LibraryRelocateMode::Switch => {
            if !dest_db.is_file() {
                return Err("No Spiral library database found in that folder".into());
            }
            rating_sync.clear_pending();
            release_db_to_memory(state)?;
            let resolved = apply_library_root(app, &dest.to_string_lossy())?;
            library_paths::ensure_spiral_library(&resolved)?;
            if let Err(err) = reopen_db(state, Path::new(&resolved.database_path)) {
                let _ = apply_library_root(app, &current.library_root);
                let _ = reopen_db(state, &old_db);
                return Err(err);
            }
            Ok(resolved)
        }
        LibraryRelocateMode::Fresh | LibraryRelocateMode::FreshImport => {
            if dest_db.is_file() {
                return Err("A Spiral library already exists here. Switch to it instead.".into());
            }
            rating_sync.clear_pending();
            release_db_to_memory(state)?;
            let resolved = apply_library_root(app, &dest.to_string_lossy())?;
            library_paths::ensure_spiral_library(&resolved)?;
            if let Err(err) = reopen_db(state, Path::new(&resolved.database_path)) {
                let _ = apply_library_root(app, &current.library_root);
                let _ = reopen_db(state, &old_db);
                return Err(err);
            }
            if mode == LibraryRelocateMode::FreshImport {
                // A `Tracks` folder already there is managed, as it was in
                // the library it came from.
                if settings::media_folder_for_root(&dest).is_dir() {
                    let conn = state.0.lock().map_err(|e| e.to_string())?;
                    let roots = sources::LibraryRoots::for_library_root(&dest);
                    if let Err(err) = sources::create_managed_source(&conn, &roots) {
                        eprintln!("fresh import: add Tracks as a source: {err}");
                    }
                }
                let _ = index_audio_in_sources(app, state, &dest);
            }
            Ok(resolved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_test_support::native_path;
    use crate::sources::join_rel_path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("spiral-relocate-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rewrite_linked_paths_follows_the_packs_folder_only() {
        let stored = vec![
            native_path("/Music/Spiral Library/Packs/themes/bryan.one"),
            native_path("/Users/bryan/dev/my-skin"),
        ];
        let out = rewrite_linked_paths(
            &stored,
            &[PathBuf::from(native_path("/Music/Spiral Library/Packs"))],
            Path::new(&native_path("/Volumes/Big/Spiral Library/Packs")),
        );
        assert_eq!(
            out,
            vec![
                native_path("/Volumes/Big/Spiral Library/Packs/themes/bryan.one"),
                native_path("/Users/bryan/dev/my-skin"),
            ]
        );
    }

    #[test]
    fn validate_rejects_same_and_nested() {
        let root = PathBuf::from("/tmp/spiral-lib");
        let nested = root.join("Tracks");
        assert!(validate_destination(&root, &root, &[]).is_err());
        assert!(validate_destination(&root, &nested, &[]).is_err());
        assert!(validate_destination(&nested, &root, &[]).is_err());
        assert!(validate_destination(&root, Path::new("/tmp/other-lib"), &[]).is_ok());
    }

    #[test]
    fn validate_errors_speak_of_the_spiral_folder() {
        // Not under /tmp, which canonicalizes to /private/tmp on macOS.
        let root = PathBuf::from("/spiral-test/lib");
        let watched = [PathBuf::from("/Volumes/Big/Music")];
        let error = |dest: &Path| validate_destination(&root, dest, &watched).unwrap_err();
        assert_eq!(
            error(Path::new("")),
            "Choose a location for the Spiral folder"
        );
        assert_eq!(error(&root), "That's already where your Spiral folder is");
        assert!(error(&root.join("Tracks")).contains("outside your current Spiral folder"));
        assert_eq!(
            error(Path::new("/spiral-test")),
            "Choose a folder that doesn't contain your current Spiral folder"
        );
        assert_eq!(
            error(Path::new("/Volumes/Big")),
            "Choose a folder that isn't the music folder /Volumes/Big/Music and doesn't contain it"
        );
    }

    #[test]
    fn validate_rejects_a_library_on_or_around_a_watched_folder() {
        let root = PathBuf::from("/tmp/spiral-lib");
        let watched = [PathBuf::from("/Volumes/Big/Music/Collection")];
        let refused = |dest: &str| validate_destination(&root, Path::new(dest), &watched);
        assert!(refused("/Volumes/Big/Music/Collection").is_err());
        assert!(refused("/Volumes/Big/Music").is_err());
        assert!(refused("/Volumes/Big").is_err());
        // Inside a watched folder is allowed; scans skip the library.
        assert!(refused("/Volumes/Big/Music/Collection/Spiral Library").is_ok());
        assert!(refused("/Volumes/Big/Music/Collection2").is_ok());
        assert!(refused("/Volumes/Other/Spiral Library").is_ok());
    }

    #[test]
    fn source_folders_inside_the_spiral_folder_move_along() {
        assert_eq!(source_entries_to_move(&[]), vec!["Tracks".to_string()]);
        assert_eq!(
            source_entries_to_move(&["Tracks".into(), "Rips/Vinyl".into(), "Rips/Tape".into()]),
            vec!["Tracks".to_string(), "Rips".to_string()]
        );
    }

    #[test]
    fn moving_the_spiral_folder_carries_its_sources_without_a_row_rewrite() {
        let dir = unique_temp_dir("db-move");
        let old_root = dir.join("old");
        let new_root = dir.join("new");
        let outside = dir.join("Outside");
        fs::create_dir_all(old_root.join("Tracks/A")).unwrap();
        fs::create_dir_all(old_root.join("Rips/Vinyl")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let tracks_file = join_rel_path(&old_root, "Tracks/A/a.mp3");
        let rips_file = join_rel_path(&old_root, "Rips/Vinyl/b.mp3");
        let outside_file = outside.join("c.mp3");
        for file in [&tracks_file, &rips_file, &outside_file] {
            fs::write(file, b"x").unwrap();
        }
        let app_data = dir.join("AppData");
        let cached = crate::art_cache::write_bytes_to_art_cache(
            &app_data,
            &tracks_file.to_string_lossy(),
            b"art",
            "jpg",
        )
        .unwrap();
        let save = |conn: &Connection, file: &Path, source_id: i64| {
            db::save_track(
                conn,
                &crate::models::TrackInput {
                    title: "Song".into(),
                    file_path: file.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                source_id,
            )
            .unwrap()
        };
        let (tracks_id, rips_id, outside_id) = {
            let conn = db::open(&old_root.join("Library.db")).unwrap();
            let roots = sources::LibraryRoots::for_library_root(&old_root);
            let tracks = sources::create_managed_source(&conn, &roots).unwrap().id;
            let add = |root: &Path| {
                sources::add_source(&conn, &roots, &root.to_string_lossy(), None)
                    .unwrap()
                    .id
            };
            let rips = add(&old_root.join("Rips/Vinyl"));
            let outside_id = add(&outside);
            let with_art = save(&conn, &tracks_file, tracks);
            let target = crate::artwork_extract::FrontTarget {
                track_id: &with_art,
                album_artist: None,
                artist: None,
                album: None,
                title: "Song",
                track_number: None,
            };
            crate::artwork_extract::place_front(&conn, &old_root, &target, b"front").unwrap();
            save(&conn, &rips_file, rips);
            save(&conn, &outside_file, outside_id);
            // Sources inside the Spiral folder are stored relative to it.
            let stored = sources::stored_roots(&conn).unwrap();
            assert_eq!(
                stored,
                vec![
                    (tracks, "Tracks".to_string()),
                    (rips, "Rips/Vinyl".to_string()),
                    (outside_id, outside.to_string_lossy().into_owned()),
                ]
            );
            (tracks, rips, outside_id)
        };
        // What `relocate_library` moves: the database and each source entry.
        fs::create_dir_all(&new_root).unwrap();
        relocate_entry(&old_root.join("Library.db"), &new_root.join("Library.db")).unwrap();
        relocate_entry(&old_root.join("Artwork"), &new_root.join("Artwork")).unwrap();
        for entry in source_entries_to_move(&["Tracks".into(), "Rips/Vinyl".into()]) {
            relocate_entry(&old_root.join(&entry), &new_root.join(&entry)).unwrap();
        }

        let conn = db::open(&new_root.join("Library.db")).unwrap();
        migrate_moved_art_cache(&app_data, &conn, &old_root).unwrap();
        let path_of = |source_id: i64| {
            db::get_tracks_for_source(&conn, source_id).unwrap()[0]
                .file_path
                .clone()
        };
        assert_eq!(
            path_of(tracks_id),
            join_rel_path(&new_root, "Tracks/A/a.mp3").to_string_lossy()
        );
        assert_eq!(
            path_of(rips_id),
            join_rel_path(&new_root, "Rips/Vinyl/b.mp3").to_string_lossy()
        );
        assert_eq!(path_of(outside_id), outside_file.to_string_lossy());
        for id in [tracks_id, rips_id, outside_id] {
            assert!(Path::new(&path_of(id)).is_file());
        }
        let listed = sources::list_sources(&conn).unwrap();
        let tracks = listed.iter().find(|s| s.id == tracks_id).unwrap();
        assert_eq!(
            tracks.root_path.as_deref(),
            Some(new_root.join("Tracks").to_string_lossy().as_ref())
        );
        // The managed source is still recognised, so it isn't added twice.
        assert_eq!(
            sources::managed_source_id(&conn, &sources::LibraryRoots::for_library_root(&new_root))
                .unwrap(),
            Some(tracks_id)
        );
        // Cached art keyed by the old path follows the move.
        let moved = crate::art_cache::find_cached_art_path(&app_data, &path_of(tracks_id)).unwrap();
        assert_ne!(moved, cached);
        assert!(!cached.exists());
        // Library art is recorded relative to the Spiral folder, so it still shows.
        let mut track = db::get_tracks_for_source(&conn, tracks_id)
            .unwrap()
            .remove(0);
        crate::artwork_paths::hydrate_track_art_path(&conn, &new_root, &mut track);
        let art = track.art_path.unwrap();
        assert!(art.starts_with(&*new_root.to_string_lossy()), "{art}");
        assert!(Path::new(&art).is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_rejects_a_library_around_an_outside_source_only() {
        let root = PathBuf::from("/tmp/spiral-lib");
        // `Tracks` inside the Spiral folder is not among them: it moves along.
        let outside = [PathBuf::from("/Volumes/Big/Music")];
        assert!(validate_destination(&root, Path::new("/Volumes/Big"), &outside).is_err());
        assert!(
            validate_destination(&root, Path::new("/Volumes/Big/Music/Spiral"), &outside).is_ok()
        );
        assert!(validate_destination(&root, Path::new("/Volumes/Other/Spiral"), &outside).is_ok());
    }

    #[test]
    fn copy_dir_recursive_copies_files() {
        let dir = unique_temp_dir("copy");
        let from = dir.join("from");
        let to = dir.join("to");
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("a.txt"), b"a").unwrap();
        fs::write(from.join("sub").join("b.txt"), b"b").unwrap();
        copy_dir_recursive(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(to.join("a.txt")).unwrap(), "a");
        assert_eq!(
            fs::read_to_string(to.join("sub").join("b.txt")).unwrap(),
            "b"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relocate_entry_rename_or_copy() {
        let dir = unique_temp_dir("rename");
        let from = dir.join("file.db");
        let to = dir.join("dest").join("file.db");
        fs::write(&from, b"db").unwrap();
        relocate_entry(&from, &to).unwrap();
        assert!(to.is_file());
        assert!(!from.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relocate_entry_refuses_existing_dest() {
        let dir = unique_temp_dir("exists");
        let from = dir.join("a.db");
        let to = dir.join("b.db");
        fs::write(&from, b"1").unwrap();
        fs::write(&to, b"2").unwrap();
        assert!(relocate_entry(&from, &to).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relocate_mode_serde_roundtrip() {
        for mode in [
            LibraryRelocateMode::Move,
            LibraryRelocateMode::Switch,
            LibraryRelocateMode::Fresh,
            LibraryRelocateMode::FreshImport,
        ] {
            let json = serde_json::to_string(&mode).unwrap();
            let back: LibraryRelocateMode = serde_json::from_str(&json).unwrap();
            assert_eq!(mode, back);
        }
        assert_eq!(
            serde_json::from_str::<LibraryRelocateMode>(r#""freshImport""#).unwrap(),
            LibraryRelocateMode::FreshImport
        );
    }

    #[test]
    fn destination_info_serde_uses_camel_case() {
        let info = LibraryDestinationInfo {
            path: "/tmp/lib".into(),
            has_database: true,
            audio_file_count: 3,
            blocked_reason: Some("nope".into()),
        };
        let json = serde_json::to_value(&info).unwrap();
        assert!(json.get("hasDatabase").is_some());
        assert!(json.get("audioFileCount").is_some());
        assert!(json.get("blockedReason").is_some());
    }

    #[test]
    fn count_audio_finds_files() {
        let dir = unique_temp_dir("scan");
        fs::write(dir.join("song.mp3"), b"x").unwrap();
        assert_eq!(count_audio_unique(&dir), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
