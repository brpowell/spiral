use crate::commands::library::DbState;
use crate::import_files;
use crate::library_paths;
use crate::library_relocate::{self, LibraryRelocateMode};
use crate::path_scope;
use crate::rating_sync::RatingSync;
use crate::settings::{self, LibrarySettingsPatch, LibrarySettingsResponse};
use crate::sources::{self, LibraryRoots};
use std::path::Path;
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn get_library_settings(app: AppHandle) -> Result<LibrarySettingsResponse, String> {
    Ok(settings::resolved_library_settings(&app))
}

#[tauri::command]
pub fn save_library_settings(
    app: AppHandle,
    library: LibrarySettingsPatch,
) -> Result<LibrarySettingsResponse, String> {
    let root_changed = library.library_root.is_some();
    let resolved = settings::merge_library_settings(&app, library)?;
    library_paths::ensure_spiral_library(&resolved)?;
    path_scope::allow_library_dirs(&app);
    if root_changed {
        crate::library_host::restart_after_library_change(&app);
    }
    Ok(resolved)
}

/// Copy a file into `source_id` (the import source when not given),
/// organized the way that source is. A file already inside a source's folder
/// is added where it is. Returns the path to save. Fails with
/// [`sources::NO_SOURCE`] when there is no source to copy into.
/// Checking the path, reading its tags and copying it can all be slow over a
/// network source; keep it off the main thread.
#[tauri::command]
pub async fn prepare_import_file(
    app: AppHandle,
    source_path: String,
    source_id: Option<i64>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<DbState>();
        let source_path = path_scope::ensure_allowed(&app, &source_path)?
            .to_string_lossy()
            .into_owned();
        let resolved = settings::resolved_library_settings(&app);
        prepare_import(
            &state,
            &LibraryRoots::from_settings(&resolved),
            &source_path,
            source_id,
            resolved.lyrics_sidecar_sync_enabled,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn prepare_import(
    state: &DbState,
    roots: &LibraryRoots,
    source_path: &str,
    source_id: Option<i64>,
    lyrics_sidecar_enabled: bool,
) -> Result<String, String> {
    if !Path::new(source_path).is_file() {
        return Err(format!("Source is not a file: {source_path}"));
    }
    let target = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let in_source = sources::source_for_path(&conn, roots, Path::new(source_path))
            .map_err(|e| e.to_string())?;
        if in_source.is_some() {
            return Ok(source_path.to_string());
        }
        let id = match source_id {
            Some(id) => id,
            None => sources::import_source_id(&conn)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    format!(
                        "{}: there is no source folder to copy files into",
                        sources::NO_SOURCE
                    )
                })?,
        };
        sources::write_target(&conn, id)?
    };
    import_files::prepare_import_file(
        source_path,
        import_files::ImportDestination {
            folder: &target.root,
            path_format: target.path_format.as_deref(),
        },
        lyrics_sidecar_enabled,
        None,
    )
}

/// `start` itself, or its closest ancestor that exists, so the picker never
/// opens on a folder that has not been created yet (e.g. a fresh default library).
fn nearest_existing_dir(start: &str) -> Option<std::path::PathBuf> {
    let mut candidate = std::path::Path::new(start);
    if candidate.as_os_str().is_empty() {
        return None;
    }
    loop {
        if candidate.is_dir() {
            return Some(candidate.to_path_buf());
        }
        candidate = candidate.parent()?;
    }
}

#[tauri::command]
pub fn pick_library_folder(start_dir: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::FileDialog::new().set_title("Choose Spiral folder");
    if let Some(dir) = start_dir.as_deref().and_then(nearest_existing_dir) {
        dialog = dialog.set_directory(dir);
    }
    let folder = dialog.pick_folder();

    Ok(folder.map(|p| p.to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn inspect_library_destination(
    app: AppHandle,
    path: String,
) -> Result<library_relocate::LibraryDestinationInfo, String> {
    library_relocate::inspect_library_destination(&app, &path)
}

#[tauri::command]
pub fn relocate_library(
    app: AppHandle,
    state: State<'_, DbState>,
    rating_sync: State<'_, RatingSync>,
    new_root: String,
    mode: LibraryRelocateMode,
) -> Result<LibrarySettingsResponse, String> {
    // The host reads `Library.db` and the music; let go of them while they move.
    crate::library_host::stop_before_library_change(&app);
    let relocated = library_relocate::relocate_library(&app, &state, &rating_sync, &new_root, mode);
    // On the new library, or on the old one again if the move failed.
    crate::library_host::restart_after_library_change(&app);
    let resolved = relocated?;
    path_scope::allow_library_dirs(&app);
    // The open library may have other watched folders now.
    super::organize::init(&app);
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::nearest_existing_dir;

    mod import_target {
        use crate::commands::library::DbState;
        use crate::source_test_support::*;
        use crate::sources::{self, LibraryRoots};
        use crate::test_fixtures::ogg;
        use std::path::Path;
        use std::sync::Mutex;

        /// Import `path` into `source_id` (the import source when `None`),
        /// with the Spiral folder at `<tmp>/Spiral`.
        fn prepare_import(
            state: &DbState,
            tmp: &TempDir,
            path: &str,
            source_id: Option<i64>,
        ) -> Result<String, String> {
            let roots = LibraryRoots::for_library_root(&tmp.0.join("Spiral"));
            super::super::prepare_import(state, &roots, path, source_id, false)
        }

        #[test]
        fn imports_are_copied_into_the_import_source_its_own_way() {
            let tmp = TempDir::new("import-target");
            let conn = conn();
            let organized = tmp.dir("Organized");
            let loose = tmp.dir("Loose");
            let organized_id = add_user_source(&conn, &organized);
            let loose_id = add_user_source(&conn, &loose);
            sources::set_source_organize(&conn, organized_id, true).unwrap();
            sources::set_source_path_format(&conn, organized_id, Some("{title}/x.{ext}".into()))
                .unwrap();
            let state = DbState(Mutex::new(conn));
            let incoming = ogg::copy_minimal(&tmp.dir("Incoming"), "song.ogg");
            let incoming = incoming.to_string_lossy();
            let set_target = |id| {
                sources::set_import_source(&state.0.lock().unwrap(), id).unwrap();
            };

            set_target(organized_id);
            let copied = prepare_import(&state, &tmp, &incoming, None).unwrap();
            let copied = Path::new(&copied);
            assert!(copied.starts_with(&organized), "{}", copied.display());
            assert!(copied.ends_with("x.ogg"), "{}", copied.display());
            assert!(copied.is_file());

            set_target(loose_id);
            let copied = prepare_import(&state, &tmp, &incoming, None).unwrap();
            assert_eq!(Path::new(&copied), loose.join("song.ogg"));
        }

        #[test]
        fn an_organized_source_without_its_own_format_uses_the_built_in_one() {
            let tmp = TempDir::new("import-built-in-format");
            let conn = conn();
            let organized = tmp.dir("Organized");
            let id = add_user_source(&conn, &organized);
            sources::set_source_organize(&conn, id, true).unwrap();
            sources::set_import_source(&conn, id).unwrap();
            let state = DbState(Mutex::new(conn));
            let incoming = ogg::copy_minimal(&tmp.dir("Incoming"), "song.ogg");

            let copied = prepare_import(&state, &tmp, &incoming.to_string_lossy(), None).unwrap();
            // `{albumArtist}/{album}/{trackNumber:02} - {title}.{ext}`: two
            // folders deep, never left at the source's top level.
            let relative = Path::new(&copied).strip_prefix(&organized).unwrap();
            assert_eq!(relative.components().count(), 3, "{}", relative.display());
            assert_eq!(relative.extension().and_then(|e| e.to_str()), Some("ogg"));
        }

        #[test]
        fn a_chosen_destination_wins_over_the_import_source() {
            let tmp = TempDir::new("import-chosen");
            let conn = conn();
            let target = tmp.dir("Target");
            let chosen = tmp.dir("Chosen");
            let target_id = add_user_source(&conn, &target);
            let chosen_id = add_user_source(&conn, &chosen);
            sources::set_import_source(&conn, target_id).unwrap();
            let state = DbState(Mutex::new(conn));
            let incoming = ogg::copy_minimal(&tmp.dir("Incoming"), "song.ogg");
            let incoming = incoming.to_string_lossy();

            let copied = prepare_import(&state, &tmp, &incoming, Some(chosen_id)).unwrap();
            assert_eq!(Path::new(&copied), chosen.join("song.ogg"));
            assert!(!target.join("song.ogg").exists());

            let offline = tmp.0.join("Offline");
            std::fs::create_dir(&offline).unwrap();
            let offline_id = add_user_source(&state.0.lock().unwrap(), &offline);
            std::fs::remove_dir(&offline).unwrap();
            assert!(prepare_import(&state, &tmp, &incoming, Some(offline_id)).is_err());
        }

        #[test]
        fn files_from_outside_every_source_are_copied_into_the_target() {
            let tmp = TempDir::new("import-outside");
            let conn = conn();
            let target = tmp.dir("Target");
            let id = add_user_source(&conn, &target);
            sources::set_import_source(&conn, id).unwrap();
            let state = DbState(Mutex::new(conn));
            let file = ogg::copy_minimal(&tmp.dir("Downloads"), "song.ogg");

            let copied = prepare_import(&state, &tmp, &file.to_string_lossy(), None).unwrap();
            assert_eq!(Path::new(&copied), target.join("song.ogg"));
            assert!(file.is_file());
        }

        #[test]
        fn with_no_source_imports_are_refused() {
            let tmp = TempDir::new("import-no-source");
            let state = DbState(Mutex::new(conn()));
            let dir = tmp.dir("Incoming");
            let file = ogg::copy_minimal(&dir, "song.ogg");

            let err = prepare_import(&state, &tmp, &file.to_string_lossy(), None).unwrap_err();
            assert!(err.starts_with(sources::NO_SOURCE), "{err}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            let target = sources::import_target(&state.0.lock().unwrap()).unwrap();
            assert_eq!(target.source, None);
            assert!(!target.copy_available);
        }

        #[test]
        fn files_already_in_a_source_are_added_where_they_are() {
            let tmp = TempDir::new("import-in-place");
            let conn = conn();
            let target = tmp.dir("Target");
            let collection = tmp.dir("Collection");
            let target_id = add_managed_source(&conn, &target);
            add_user_source(&conn, &collection);
            let state = DbState(Mutex::new(conn));
            let file = ogg::copy_minimal(&tmp.dir("Collection/Album"), "song.ogg");
            let path = file.to_string_lossy();

            assert_eq!(prepare_import(&state, &tmp, &path, None).unwrap(), path);
            assert_eq!(
                prepare_import(&state, &tmp, &path, Some(target_id)).unwrap(),
                path
            );
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
            let missing = tmp.0.join("Collection/gone.ogg");
            assert!(prepare_import(&state, &tmp, &missing.to_string_lossy(), None).is_err());
        }

        #[test]
        fn an_unreachable_import_target_refuses_copies() {
            let tmp = TempDir::new("import-offline-target");
            let conn = conn();
            let target = tmp.dir("Target");
            let id = add_managed_source(&conn, &target);
            assert!(sources::import_target(&conn).unwrap().copy_available);
            std::fs::remove_dir(&target).unwrap();
            let import = sources::import_target(&conn).unwrap();
            assert_eq!(import.source.map(|s| s.id), Some(id));
            assert!(!import.copy_available);

            let state = DbState(Mutex::new(conn));
            let file = ogg::copy_minimal(&tmp.dir("Incoming"), "song.ogg");
            let err = prepare_import(&state, &tmp, &file.to_string_lossy(), None).unwrap_err();
            assert!(err.starts_with(sources::SOURCE_UNAVAILABLE), "{err}");
            assert!(!target.exists());
        }
    }

    #[test]
    fn nearest_existing_dir_returns_existing_dir_as_is() {
        let dir = std::env::temp_dir();
        assert_eq!(nearest_existing_dir(dir.to_str().unwrap()), Some(dir));
    }

    #[test]
    fn nearest_existing_dir_walks_up_from_missing_folder() {
        let dir = std::env::temp_dir();
        let missing = dir.join("spiral-missing-library").join("nested");
        assert_eq!(nearest_existing_dir(missing.to_str().unwrap()), Some(dir));
    }

    #[test]
    fn nearest_existing_dir_ignores_empty_input() {
        assert_eq!(nearest_existing_dir(""), None);
    }
}
