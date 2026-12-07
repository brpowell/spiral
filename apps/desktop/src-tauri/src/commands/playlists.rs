use crate::db;
use crate::ids::{PlaylistId, TrackId};
use crate::models::{Playlist, PlaylistImageMode};
use crate::settings;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

use super::library::DbState;

/// Fill `custom_image_path` with the file to show for a custom cover. A
/// design cover's stored image is for sync clients; the desktop draws the
/// design from its fields, so it is left out.
fn hydrate_playlist_image(
    conn: &rusqlite::Connection,
    library_root: &Path,
    playlist: &mut Playlist,
) {
    if playlist.image_mode != PlaylistImageMode::Custom {
        playlist.custom_image_path = None;
        return;
    }
    playlist.custom_image_path =
        crate::artwork_write::playlist_cover_path(conn, library_root, &playlist.id)
            .ok()
            .flatten()
            .map(|p| p.to_string_lossy().into_owned());
}

#[tauri::command]
pub fn store_cropped_playlist_art(
    app: AppHandle,
    playlist_id: PlaylistId,
    title: String,
    source_path: String,
    crop: crate::image_crop::ImageCrop,
) -> Result<String, String> {
    let source_path = crate::path_scope::ensure_allowed(&app, &source_path)?
        .to_string_lossy()
        .into_owned();
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    crate::artwork_write::store_cropped_playlist_art(
        &library_root,
        &playlist_id,
        &title,
        &source_path,
        crop,
    )
}

#[tauri::command]
pub fn get_playlists(app: AppHandle, state: State<DbState>) -> Result<Vec<Playlist>, String> {
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut playlists = db::get_all_playlists(&conn).map_err(|e| {
        eprintln!("get_playlists error: {e}");
        e.to_string()
    })?;
    for playlist in &mut playlists {
        hydrate_playlist_image(&conn, &library_root, playlist);
    }
    Ok(playlists)
}

/// Record a playlist's cover link: the picked image in custom mode, the
/// rendered design (`design_cover_png`) in design mode, none in generated
/// mode. A design with no render (it failed in the webview) gets no link, and
/// the startup backfill renders it again.
fn save_playlist_cover(
    conn: &rusqlite::Connection,
    library_root: &Path,
    id: &PlaylistId,
    title: &str,
    image_mode: PlaylistImageMode,
    custom_image_path: Option<&str>,
    design_cover_png: Option<&[u8]>,
) -> Result<(), String> {
    if let (PlaylistImageMode::Design, Some(png)) = (image_mode, design_cover_png) {
        return crate::artwork_write::set_playlist_design_cover(conn, library_root, id, title, png);
    }
    let picked = custom_image_path
        .filter(|_| image_mode == PlaylistImageMode::Custom)
        .map(Path::new);
    crate::artwork_write::set_playlist_cover(conn, library_root, id, title, picked)
}

/// A rendered design cover sent from the webview as base64 PNG.
fn decode_design_cover(png_base64: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    png_base64
        .map(|b64| {
            BASE64
                .decode(b64.trim())
                .map_err(|e| format!("design cover is not base64: {e}"))
        })
        .transpose()
}

/// Design-mode playlists with no cover link: saved before covers were
/// rendered, or whose render failed. The startup backfill renders these.
fn design_playlists_missing_cover(conn: &rusqlite::Connection) -> Result<Vec<Playlist>, String> {
    let mut missing = Vec::new();
    for playlist in db::get_all_playlists(conn).map_err(|e| e.to_string())? {
        if playlist.image_mode == PlaylistImageMode::Design
            && crate::artwork_registry::playlist_art(
                conn,
                &playlist.id,
                crate::artwork_registry::ArtworkKind::Cover,
            )?
            .is_none()
        {
            missing.push(playlist);
        }
    }
    Ok(missing)
}

/// The design fields a backfill render was drawn from.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignCoverFields {
    pub cover_background: Option<String>,
    pub cover_background_end: Option<String>,
    pub cover_icon: Option<String>,
}

/// Store a backfill render, unless the playlist has left design mode or its
/// design changed since it was read (the editor's save rendered it then).
/// Returns whether the render was stored.
fn store_design_cover_if_current(
    conn: &rusqlite::Connection,
    library_root: &Path,
    id: &PlaylistId,
    drawn: &DesignCoverFields,
    png: &[u8],
) -> Result<bool, String> {
    let Some(playlist) = db::get_all_playlists(conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| &p.id == id)
    else {
        return Ok(false);
    };
    let current = playlist.image_mode == PlaylistImageMode::Design
        && playlist.cover_background == drawn.cover_background
        && playlist.cover_background_end == drawn.cover_background_end
        && playlist.cover_icon == drawn.cover_icon;
    if !current {
        return Ok(false);
    }
    crate::artwork_write::set_playlist_design_cover(conn, library_root, id, &playlist.title, png)?;
    Ok(true)
}

#[tauri::command]
pub fn get_playlists_missing_design_cover(state: State<DbState>) -> Result<Vec<Playlist>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    design_playlists_missing_cover(&conn)
}

#[tauri::command]
pub fn store_playlist_design_cover(
    app: AppHandle,
    state: State<DbState>,
    id: PlaylistId,
    drawn: DesignCoverFields,
    png_base64: String,
) -> Result<bool, String> {
    let png = decode_design_cover(Some(&png_base64))?.unwrap_or_default();
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    store_design_cover_if_current(&conn, &library_root, &id, &drawn, &png)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn create_playlist(
    app: AppHandle,
    state: State<DbState>,
    title: String,
    description: Option<String>,
    image_mode: PlaylistImageMode,
    custom_image_path: Option<String>,
    cover_background: Option<String>,
    cover_background_end: Option<String>,
    cover_icon: Option<String>,
    design_cover_png: Option<String>,
) -> Result<PlaylistId, String> {
    let design_cover_png = decode_design_cover(design_cover_png.as_deref())?;
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let id = db::create_playlist(
        &conn,
        &title,
        description.as_deref(),
        image_mode,
        cover_background.as_deref(),
        cover_background_end.as_deref(),
        cover_icon.as_deref(),
    )
    .map_err(|e| {
        eprintln!("create_playlist error: {e}");
        e.to_string()
    })?;
    if custom_image_path.is_some() || design_cover_png.is_some() {
        save_playlist_cover(
            &conn,
            &library_root,
            &id,
            &title,
            image_mode,
            custom_image_path.as_deref(),
            design_cover_png.as_deref(),
        )?;
    }
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn update_playlist(
    app: AppHandle,
    state: State<DbState>,
    id: PlaylistId,
    title: String,
    description: Option<String>,
    image_mode: PlaylistImageMode,
    custom_image_path: Option<String>,
    cover_background: Option<String>,
    cover_background_end: Option<String>,
    cover_icon: Option<String>,
    design_cover_png: Option<String>,
) -> Result<(), String> {
    let design_cover_png = decode_design_cover(design_cover_png.as_deref())?;
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;

    db::update_playlist(
        &conn,
        &id,
        &title,
        description.as_deref(),
        image_mode,
        cover_background.as_deref(),
        cover_background_end.as_deref(),
        cover_icon.as_deref(),
    )
    .map_err(|e| {
        eprintln!("update_playlist error: {e}");
        e.to_string()
    })?;
    // A renamed playlist's cover file is renamed with it.
    save_playlist_cover(
        &conn,
        &library_root,
        &id,
        &title,
        image_mode,
        custom_image_path.as_deref(),
        design_cover_png.as_deref(),
    )
}

#[tauri::command]
pub fn touch_playlist(state: State<DbState>, id: PlaylistId) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::touch_playlist(&conn, &id).map_err(|e| {
        eprintln!("touch_playlist error: {e}");
        e.to_string()
    })
}

#[tauri::command]
pub fn add_tracks_to_playlist(
    state: State<DbState>,
    playlist_id: PlaylistId,
    track_ids: Vec<TrackId>,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::add_tracks_to_playlist(&conn, &playlist_id, &track_ids).map_err(|e| {
        eprintln!("add_tracks_to_playlist error: {e}");
        e.to_string()
    })
}

#[tauri::command]
pub fn remove_tracks_from_playlist(
    state: State<DbState>,
    playlist_id: PlaylistId,
    track_ids: Vec<TrackId>,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::remove_tracks_from_playlist(&conn, &playlist_id, &track_ids).map_err(|e| {
        eprintln!("remove_tracks_from_playlist error: {e}");
        e.to_string()
    })
}

#[tauri::command]
pub fn reorder_playlist_tracks(
    state: State<DbState>,
    playlist_id: PlaylistId,
    track_ids: Vec<TrackId>,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::reorder_playlist_tracks(&conn, &playlist_id, &track_ids).map_err(|e| {
        eprintln!("reorder_playlist_tracks error: {e}");
        e.to_string()
    })
}

#[tauri::command]
pub fn reorder_playlists(
    state: State<DbState>,
    playlist_ids: Vec<PlaylistId>,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::reorder_playlists(&conn, &playlist_ids).map_err(|e| {
        eprintln!("reorder_playlists error: {e}");
        e.to_string()
    })
}

#[tauri::command]
pub fn delete_playlist(
    app: AppHandle,
    state: State<DbState>,
    id: PlaylistId,
) -> Result<(), String> {
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::delete_playlist(&conn, &id).map_err(|e| {
        eprintln!("delete_playlist error: {e}");
        e.to_string()
    })?;
    // Its cover link went with it; the cover file goes too.
    crate::artwork_registry::prune(&conn, &library_root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork_registry::{self, ArtworkKind};
    use image::{Rgb, RgbImage};
    use rusqlite::Connection;
    use std::io::Cursor;

    struct Library {
        tmp: crate::source_test_support::TempDir,
        conn: Connection,
    }

    impl Library {
        fn new(label: &str) -> Self {
            let tmp = crate::source_test_support::TempDir::new(label);
            let conn = crate::source_test_support::conn();
            crate::sources::attach_spiral_folder(&conn, &tmp.0).unwrap();
            Self { tmp, conn }
        }

        fn root(&self) -> &Path {
            &self.tmp.0
        }

        fn rev(&self) -> i64 {
            self.conn
                .query_row("SELECT rev FROM library_meta", [], |r| r.get(0))
                .unwrap()
        }

        fn files(&self) -> Vec<String> {
            let mut files: Vec<String> = artwork_registry::all_files(&self.conn)
                .unwrap()
                .into_values()
                .flatten()
                .map(|f| f.rel_path)
                .collect();
            files.sort();
            files
        }

        fn images(&self) -> i64 {
            self.conn
                .query_row("SELECT COUNT(*) FROM artwork", [], |r| r.get(0))
                .unwrap()
        }

        fn cover(&self, id: &PlaylistId) -> Option<String> {
            artwork_registry::playlist_art(&self.conn, id, ArtworkKind::Cover).unwrap()
        }

        fn design_playlist(&self, title: &str, background: &str) -> PlaylistId {
            db::create_playlist(
                &self.conn,
                title,
                None,
                PlaylistImageMode::Design,
                Some(background),
                None,
                Some("note"),
            )
            .unwrap()
        }

        /// Save `id` as the editor does, with `png` as the design's render.
        fn save(&self, id: &PlaylistId, title: &str, mode: PlaylistImageMode, png: Option<&[u8]>) {
            save_playlist_cover(&self.conn, self.root(), id, title, mode, None, png).unwrap();
        }
    }

    /// A square PNG standing in for a render; `shade` tells designs apart.
    fn render(shade: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, Rgb([shade, 0, 0])))
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_design_cover_is_saved_as_the_playlists_cover_image() {
        let lib = Library::new("design-save");
        let id = lib.design_playlist("Summer", "#ff0000");
        let before = lib.rev();
        lib.save(&id, "Summer", PlaylistImageMode::Design, Some(&render(1)));

        assert_eq!(
            lib.cover(&id),
            Some(artwork_registry::sha256_hex(&render(1)))
        );
        assert_eq!(lib.rev(), before + 1, "one link change for the change log");
        assert_eq!(
            lib.files(),
            vec![format!("Artwork/playlists/{id}-Summer.png")]
        );
        assert_eq!(
            fs_bytes(lib.root(), &format!("Artwork/playlists/{id}-Summer.png")),
            render(1)
        );

        // The desktop keeps drawing the design from its fields.
        let mut playlist = db::get_all_playlists(&lib.conn).unwrap().remove(0);
        hydrate_playlist_image(&lib.conn, lib.root(), &mut playlist);
        assert_eq!(playlist.custom_image_path, None);
    }

    #[test]
    fn a_changed_design_replaces_its_image_and_the_old_one_is_pruned() {
        let lib = Library::new("design-change");
        let id = lib.design_playlist("Summer", "#ff0000");
        lib.save(&id, "Summer", PlaylistImageMode::Design, Some(&render(1)));
        let old = lib.cover(&id).unwrap();

        // A new colour and a new title.
        lib.save(&id, "Winter", PlaylistImageMode::Design, Some(&render(2)));
        assert_eq!(
            lib.cover(&id),
            Some(artwork_registry::sha256_hex(&render(2)))
        );
        assert_eq!(
            lib.files(),
            vec![format!("Artwork/playlists/{id}-Winter.png")]
        );
        assert_eq!(lib.images(), 1);
        assert!(artwork_registry::files_for_hash(&lib.conn, &old)
            .unwrap()
            .is_empty());
        assert!(!lib
            .root()
            .join(format!("Artwork/playlists/{id}-Summer.png"))
            .exists());

        // Saving the same design again changes nothing.
        let before = lib.rev();
        lib.save(&id, "Winter", PlaylistImageMode::Design, Some(&render(2)));
        assert_eq!(lib.rev(), before);
    }

    #[test]
    fn switching_to_generated_removes_the_cover_image() {
        let lib = Library::new("design-generated");
        let id = lib.design_playlist("Summer", "#ff0000");
        lib.save(&id, "Summer", PlaylistImageMode::Design, Some(&render(1)));

        lib.save(
            &id,
            "Summer",
            PlaylistImageMode::Generated,
            Some(&render(1)),
        );
        assert_eq!(lib.cover(&id), None);
        assert!(lib.files().is_empty());
        assert_eq!(lib.images(), 0);
        assert!(!lib
            .root()
            .join(format!("Artwork/playlists/{id}-Summer.png"))
            .exists());
    }

    #[test]
    fn a_design_saved_without_a_render_has_no_cover_until_the_backfill() {
        let lib = Library::new("design-no-render");
        let id = lib.design_playlist("Summer", "#ff0000");
        lib.save(&id, "Summer", PlaylistImageMode::Design, Some(&render(1)));

        // The webview's render failed: a stale image would show the old design.
        lib.save(&id, "Summer", PlaylistImageMode::Design, None);
        assert_eq!(lib.cover(&id), None);
        assert!(lib.files().is_empty());
        let missing: Vec<PlaylistId> = design_playlists_missing_cover(&lib.conn)
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(missing, vec![id]);
    }

    #[test]
    fn identical_designs_share_one_image() {
        let lib = Library::new("design-dedupe");
        let a = lib.design_playlist("A", "#ff0000");
        let b = lib.design_playlist("B", "#ff0000");
        lib.save(&a, "A", PlaylistImageMode::Design, Some(&render(1)));
        lib.save(&b, "B", PlaylistImageMode::Design, Some(&render(1)));

        assert_eq!(lib.cover(&a), lib.cover(&b));
        assert_eq!(lib.images(), 1);

        // B moving on leaves A's image in place.
        lib.save(&b, "B", PlaylistImageMode::Design, Some(&render(2)));
        assert_eq!(
            lib.cover(&a),
            Some(artwork_registry::sha256_hex(&render(1)))
        );
        assert_eq!(lib.images(), 2);
        assert_eq!(
            fs_bytes(lib.root(), &format!("Artwork/playlists/{a}-A.png")),
            render(1)
        );
    }

    #[test]
    fn the_backfill_renders_each_design_without_a_cover_once() {
        let lib = Library::new("design-backfill");
        let bare = lib.design_playlist("Bare", "#ff0000");
        let done = lib.design_playlist("Done", "#00ff00");
        lib.save(&done, "Done", PlaylistImageMode::Design, Some(&render(3)));
        db::create_playlist(
            &lib.conn,
            "Mix",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();

        let missing = design_playlists_missing_cover(&lib.conn).unwrap();
        assert_eq!(
            missing.iter().map(|p| &p.id).collect::<Vec<_>>(),
            vec![&bare]
        );
        let drawn = DesignCoverFields {
            cover_background: missing[0].cover_background.clone(),
            cover_background_end: missing[0].cover_background_end.clone(),
            cover_icon: missing[0].cover_icon.clone(),
        };

        // Edited between the read and the store: that save rendered it.
        let mut stale = drawn.clone();
        stale.cover_background = Some("#000000".into());
        assert!(
            !store_design_cover_if_current(&lib.conn, lib.root(), &bare, &stale, &render(1))
                .unwrap()
        );
        assert_eq!(lib.cover(&bare), None);

        assert!(
            store_design_cover_if_current(&lib.conn, lib.root(), &bare, &drawn, &render(1))
                .unwrap()
        );
        assert_eq!(
            lib.cover(&bare),
            Some(artwork_registry::sha256_hex(&render(1)))
        );
        assert!(design_playlists_missing_cover(&lib.conn)
            .unwrap()
            .is_empty());

        // A playlist that left design mode is not given a cover.
        lib.save(&bare, "Bare", PlaylistImageMode::Generated, None);
        db::update_playlist(
            &lib.conn,
            &bare,
            "Bare",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(
            !store_design_cover_if_current(&lib.conn, lib.root(), &bare, &drawn, &render(1))
                .unwrap()
        );
        assert_eq!(lib.cover(&bare), None);
    }

    #[test]
    fn a_design_render_must_be_a_square_png() {
        let lib = Library::new("design-invalid");
        let id = lib.design_playlist("Summer", "#ff0000");
        let mut wide = Vec::new();
        image::DynamicImage::ImageRgb8(RgbImage::new(8, 4))
            .write_to(&mut Cursor::new(&mut wide), image::ImageFormat::Png)
            .unwrap();
        for bad in [wide, b"not an image".to_vec()] {
            assert!(save_playlist_cover(
                &lib.conn,
                lib.root(),
                &id,
                "Summer",
                PlaylistImageMode::Design,
                None,
                Some(&bad),
            )
            .is_err());
        }
        assert_eq!(lib.cover(&id), None);
        assert!(decode_design_cover(Some("%%%")).is_err());
        assert_eq!(
            decode_design_cover(Some(&BASE64.encode(render(1)))).unwrap(),
            Some(render(1))
        );
    }

    fn fs_bytes(root: &Path, rel: &str) -> Vec<u8> {
        std::fs::read(root.join(rel)).unwrap()
    }
}
