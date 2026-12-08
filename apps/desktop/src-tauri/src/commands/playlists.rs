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

/// A design cover rendered by the webview: base64 PNG, and the version of the
/// drawing it was made with (`DESIGN_COVER_RENDER_VERSION` in the frontend).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignCoverRender {
    pub png_base64: String,
    pub render_version: u32,
}

/// A decoded [`DesignCoverRender`].
struct DesignCover {
    png: Vec<u8>,
    render_version: u32,
}

/// Decode a render, refusing one too large before decoding it.
fn decode_design_cover(render: Option<&DesignCoverRender>) -> Result<Option<DesignCover>, String> {
    let Some(render) = render else {
        return Ok(None);
    };
    let b64 = render.png_base64.trim();
    if b64.len() > crate::artwork_write::MAX_DESIGN_COVER_BYTES.div_ceil(3) * 4 {
        return Err("design cover is over the size limit".into());
    }
    let png = BASE64
        .decode(b64)
        .map_err(|e| format!("design cover is not base64: {e}"))?;
    Ok(Some(DesignCover {
        png,
        render_version: render.render_version,
    }))
}

/// Record a playlist's cover link: the picked image in custom mode, the
/// rendered design in design mode, none in generated mode. A design with no
/// render (it failed in the webview) gets no link, and the startup backfill
/// renders it again.
fn save_playlist_cover(
    conn: &rusqlite::Connection,
    library_root: &Path,
    id: &PlaylistId,
    title: &str,
    image_mode: PlaylistImageMode,
    custom_image_path: Option<&str>,
    design_cover: Option<&DesignCover>,
) -> Result<(), String> {
    if let (PlaylistImageMode::Design, Some(cover)) = (image_mode, design_cover) {
        return crate::artwork_write::set_playlist_design_cover(
            conn,
            library_root,
            id,
            title,
            &cover.png,
            cover.render_version,
        );
    }
    let picked = custom_image_path
        .filter(|_| image_mode == PlaylistImageMode::Custom)
        .map(Path::new);
    crate::artwork_write::set_playlist_cover(conn, library_root, id, title, picked)
}

/// The playlist fields the editor saves.
struct PlaylistSave<'a> {
    title: &'a str,
    description: Option<&'a str>,
    image_mode: PlaylistImageMode,
    custom_image_path: Option<&'a str>,
    cover_background: Option<&'a str>,
    cover_background_end: Option<&'a str>,
    cover_icon: Option<&'a str>,
    design_cover: Option<&'a DesignCover>,
}

/// Create a playlist and its cover in one transaction: a cover that fails to
/// save leaves no playlist behind, so saving again makes no duplicate.
fn create_playlist_with_cover(
    conn: &rusqlite::Connection,
    library_root: &Path,
    save: &PlaylistSave<'_>,
) -> Result<PlaylistId, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let id = db::create_playlist(
        &tx,
        save.title,
        save.description,
        save.image_mode,
        save.cover_background,
        save.cover_background_end,
        save.cover_icon,
    )
    .map_err(|e| {
        eprintln!("create_playlist error: {e}");
        e.to_string()
    })?;
    if save.custom_image_path.is_some() || save.design_cover.is_some() {
        save_playlist_cover(
            &tx,
            library_root,
            &id,
            save.title,
            save.image_mode,
            save.custom_image_path,
            save.design_cover,
        )?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}

/// Update a playlist and its cover in one transaction: a cover that fails to
/// save leaves the old fields and link, so mode and cover never disagree.
fn update_playlist_with_cover(
    conn: &rusqlite::Connection,
    library_root: &Path,
    id: &PlaylistId,
    save: &PlaylistSave<'_>,
) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    db::update_playlist(
        &tx,
        id,
        save.title,
        save.description,
        save.image_mode,
        save.cover_background,
        save.cover_background_end,
        save.cover_icon,
    )
    .map_err(|e| {
        eprintln!("update_playlist error: {e}");
        e.to_string()
    })?;
    // A renamed playlist's cover file is renamed with it.
    save_playlist_cover(
        &tx,
        library_root,
        id,
        save.title,
        save.image_mode,
        save.custom_image_path,
        save.design_cover,
    )?;
    tx.commit().map_err(|e| e.to_string())
}

/// A design playlist whose cover the backfill should render.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignCoverJob {
    pub id: PlaylistId,
    pub cover_background: Option<String>,
    pub cover_background_end: Option<String>,
    pub cover_icon: Option<String>,
}

/// Design-mode playlists whose cover isn't a current render: none yet (saved
/// before covers were rendered, or the render failed), drawn by an older
/// version of the drawing, or its file is damaged or named for an old title.
fn design_covers_to_render(
    conn: &rusqlite::Connection,
    library_root: &Path,
    render_version: u32,
) -> Result<Vec<DesignCoverJob>, String> {
    let mut jobs = Vec::new();
    for cover in db::design_playlist_covers(conn).map_err(|e| e.to_string())? {
        if !crate::artwork_write::design_cover_is_current(
            conn,
            library_root,
            &cover.id,
            &cover.title,
            render_version,
        )? {
            jobs.push(DesignCoverJob {
                id: cover.id,
                cover_background: cover.cover_background,
                cover_background_end: cover.cover_background_end,
                cover_icon: cover.cover_icon,
            });
        }
    }
    Ok(jobs)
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
    cover: &DesignCover,
) -> Result<bool, String> {
    let Some(playlist) = db::get_playlist_cover(conn, id).map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let current = playlist.image_mode == PlaylistImageMode::Design
        && playlist.cover_background == drawn.cover_background
        && playlist.cover_background_end == drawn.cover_background_end
        && playlist.cover_icon == drawn.cover_icon;
    if !current {
        return Ok(false);
    }
    crate::artwork_write::set_playlist_design_cover(
        conn,
        library_root,
        id,
        &playlist.title,
        &cover.png,
        cover.render_version,
    )?;
    Ok(true)
}

#[tauri::command]
pub fn get_playlists_missing_design_cover(
    app: AppHandle,
    state: State<DbState>,
    render_version: u32,
) -> Result<Vec<DesignCoverJob>, String> {
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    design_covers_to_render(&conn, &library_root, render_version)
}

#[tauri::command]
pub fn store_playlist_design_cover(
    app: AppHandle,
    state: State<DbState>,
    id: PlaylistId,
    drawn: DesignCoverFields,
    render: DesignCoverRender,
) -> Result<bool, String> {
    let Some(cover) = decode_design_cover(Some(&render))? else {
        return Ok(false);
    };
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    store_design_cover_if_current(&conn, &library_root, &id, &drawn, &cover)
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
    design_cover: Option<DesignCoverRender>,
) -> Result<PlaylistId, String> {
    let design_cover = decode_design_cover(design_cover.as_ref())?;
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    create_playlist_with_cover(
        &conn,
        &library_root,
        &PlaylistSave {
            title: &title,
            description: description.as_deref(),
            image_mode,
            custom_image_path: custom_image_path.as_deref(),
            cover_background: cover_background.as_deref(),
            cover_background_end: cover_background_end.as_deref(),
            cover_icon: cover_icon.as_deref(),
            design_cover: design_cover.as_ref(),
        },
    )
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
    design_cover: Option<DesignCoverRender>,
) -> Result<(), String> {
    let design_cover = decode_design_cover(design_cover.as_ref())?;
    let library_root = PathBuf::from(settings::resolved_library_settings(&app).library_root);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    update_playlist_with_cover(
        &conn,
        &library_root,
        &id,
        &PlaylistSave {
            title: &title,
            description: description.as_deref(),
            image_mode,
            custom_image_path: custom_image_path.as_deref(),
            cover_background: cover_background.as_deref(),
            cover_background_end: cover_background_end.as_deref(),
            cover_icon: cover_icon.as_deref(),
            design_cover: design_cover.as_ref(),
        },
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
    use rusqlite::{Connection, OptionalExtension};
    use std::io::Cursor;

    const V1: u32 = 1;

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

        fn image_hashes(&self) -> Vec<String> {
            self.conn
                .prepare("SELECT hash FROM artwork")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        }

        fn render_version(&self, id: &PlaylistId) -> Option<u32> {
            self.conn
                .query_row(
                    "SELECT render_version FROM playlist_design_cover WHERE playlist_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()
                .unwrap()
        }

        fn cover(&self, id: &PlaylistId) -> Option<String> {
            artwork_registry::playlist_art(&self.conn, id, ArtworkKind::Cover).unwrap()
        }

        fn mode(&self, id: &PlaylistId) -> PlaylistImageMode {
            db::get_playlist_cover(&self.conn, id)
                .unwrap()
                .unwrap()
                .image_mode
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

        /// Save `id` as "Mix", as the editor does, with `cover` as the
        /// design's render.
        fn save(
            &self,
            id: &PlaylistId,
            mode: PlaylistImageMode,
            cover: Option<&DesignCover>,
        ) -> Result<(), String> {
            self.save_titled(id, "Mix", mode, cover)
        }

        fn save_titled(
            &self,
            id: &PlaylistId,
            title: &str,
            mode: PlaylistImageMode,
            cover: Option<&DesignCover>,
        ) -> Result<(), String> {
            update_playlist_with_cover(
                &self.conn,
                self.root(),
                id,
                &PlaylistSave {
                    title,
                    description: None,
                    image_mode: mode,
                    custom_image_path: None,
                    cover_background: Some("#ff0000"),
                    cover_background_end: None,
                    cover_icon: Some("note"),
                    design_cover: cover,
                },
            )
        }

        fn to_render(&self, version: u32) -> Vec<PlaylistId> {
            design_covers_to_render(&self.conn, self.root(), version)
                .unwrap()
                .into_iter()
                .map(|job| job.id)
                .collect()
        }
    }

    fn png(w: u32, h: u32, shade: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([shade, 0, 0])))
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// A square PNG standing in for a render; `shade` tells designs apart.
    fn render(shade: u8) -> DesignCover {
        DesignCover {
            png: png(8, 8, shade),
            render_version: V1,
        }
    }

    /// Where a playlist's design cover is kept: named like a custom cover.
    fn design_file(id: &PlaylistId, title: &str) -> String {
        format!("Artwork/playlists/{id}-{title}.png")
    }

    fn hash_of(cover: &DesignCover) -> String {
        artwork_registry::sha256_hex(&cover.png)
    }

    #[test]
    fn a_design_cover_is_saved_as_the_playlists_cover_image() {
        let lib = Library::new("design-save");
        let id = lib.design_playlist("Mix", "#ff0000");
        let before = lib.rev();
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();

        let hash = hash_of(&render(1));
        assert_eq!(lib.cover(&id), Some(hash.clone()));
        assert!(lib.rev() > before, "the link change is logged");
        assert_eq!(lib.files(), vec![design_file(&id, "Mix")]);
        assert_eq!(
            fs_bytes(lib.root(), &design_file(&id, "Mix")),
            render(1).png
        );

        // The desktop keeps drawing the design from its fields.
        let mut playlist = db::get_all_playlists(&lib.conn).unwrap().remove(0);
        hydrate_playlist_image(&lib.conn, lib.root(), &mut playlist);
        assert_eq!(playlist.custom_image_path, None);
    }

    #[test]
    fn a_changed_design_replaces_its_image_and_the_old_one_is_pruned() {
        let lib = Library::new("design-change");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        let old = hash_of(&render(1));

        lib.save(&id, PlaylistImageMode::Design, Some(&render(2)))
            .unwrap();
        assert_eq!(lib.cover(&id), Some(hash_of(&render(2))));
        assert_eq!(lib.files(), vec![design_file(&id, "Mix")]);
        assert_eq!(
            fs_bytes(lib.root(), &design_file(&id, "Mix")),
            render(2).png
        );
        assert_eq!(lib.images(), 1);
        assert!(!lib.image_hashes().contains(&old));

        // Saving the same design again changes nothing.
        let before = lib.rev();
        lib.save(&id, PlaylistImageMode::Design, Some(&render(2)))
            .unwrap();
        assert_eq!(lib.rev(), before);
    }

    #[test]
    fn switching_to_generated_removes_the_cover_image() {
        let lib = Library::new("design-generated");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();

        lib.save(&id, PlaylistImageMode::Generated, Some(&render(1)))
            .unwrap();
        assert_eq!(lib.cover(&id), None);
        assert!(lib.files().is_empty());
        assert_eq!(lib.images(), 0);
        assert!(!lib.root().join(design_file(&id, "Mix")).exists());
        assert_eq!(lib.render_version(&id), None);
    }

    #[test]
    fn a_design_saved_without_a_render_has_no_cover_until_the_backfill() {
        let lib = Library::new("design-no-render");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();

        // The webview's render failed: a stale image would show the old design.
        lib.save(&id, PlaylistImageMode::Design, None).unwrap();
        assert_eq!(lib.cover(&id), None);
        assert!(lib.files().is_empty());
        assert_eq!(lib.to_render(V1), vec![id]);
    }

    #[test]
    fn identical_designs_share_one_image() {
        let lib = Library::new("design-dedupe");
        let a = lib.design_playlist("A", "#ff0000");
        let b = lib.design_playlist("B", "#ff0000");
        lib.save(&a, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        lib.save(&b, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();

        assert_eq!(lib.cover(&a), lib.cover(&b));
        assert_eq!(lib.images(), 1);
        // Each playlist keeps its own file, as with custom covers.
        assert_eq!(lib.files().len(), 2);

        // B moving on leaves A's image in place.
        lib.save(&b, PlaylistImageMode::Design, Some(&render(2)))
            .unwrap();
        assert_eq!(lib.cover(&a), Some(hash_of(&render(1))));
        assert_eq!(lib.images(), 2);
        assert_eq!(fs_bytes(lib.root(), &design_file(&a, "Mix")), render(1).png);
    }

    #[test]
    fn a_failed_cover_leaves_the_playlist_as_it_was() {
        let lib = Library::new("design-atomic");
        let id = db::create_playlist(
            &lib.conn,
            "Mix",
            None,
            PlaylistImageMode::Custom,
            None,
            None,
            None,
        )
        .unwrap();
        let picked = lib.root().join(format!("Artwork/playlists/{id}-Mix.png"));
        std::fs::create_dir_all(picked.parent().unwrap()).unwrap();
        std::fs::write(&picked, png(4, 4, 9)).unwrap();
        crate::artwork_write::set_playlist_cover(&lib.conn, lib.root(), &id, "Mix", Some(&picked))
            .unwrap();
        let custom = lib.cover(&id);

        // Custom to design with a render that can't be saved.
        let bad = DesignCover {
            png: png(8, 4, 1),
            render_version: V1,
        };
        assert!(lib
            .save(&id, PlaylistImageMode::Design, Some(&bad))
            .is_err());
        assert_eq!(lib.mode(&id), PlaylistImageMode::Custom);
        assert_eq!(lib.cover(&id), custom);

        // A new playlist whose cover fails isn't created, so a retry can't
        // make a duplicate.
        let before = db::get_all_playlists(&lib.conn).unwrap().len();
        let created = create_playlist_with_cover(
            &lib.conn,
            lib.root(),
            &PlaylistSave {
                title: "New",
                description: None,
                image_mode: PlaylistImageMode::Design,
                custom_image_path: None,
                cover_background: Some("#ff0000"),
                cover_background_end: None,
                cover_icon: Some("note"),
                design_cover: Some(&bad),
            },
        );
        assert!(created.is_err());
        assert_eq!(db::get_all_playlists(&lib.conn).unwrap().len(), before);
    }

    #[test]
    fn the_backfill_renders_missing_stale_and_damaged_covers() {
        let lib = Library::new("design-backfill");
        let bare = lib.design_playlist("Bare", "#ff0000");
        let done = lib.design_playlist("Done", "#00ff00");
        let damaged = lib.design_playlist("Damaged", "#0000ff");
        lib.save(&done, PlaylistImageMode::Design, Some(&render(3)))
            .unwrap();
        lib.save(&damaged, PlaylistImageMode::Design, Some(&render(4)))
            .unwrap();
        std::fs::remove_file(lib.root().join(design_file(&damaged, "Mix"))).unwrap();
        db::create_playlist(
            &lib.conn,
            "Generated",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(lib.to_render(V1), vec![bare.clone(), damaged.clone()]);
        // A new version of the drawing renders every design again.
        assert_eq!(lib.to_render(V1 + 1).len(), 3);

        let jobs = design_covers_to_render(&lib.conn, lib.root(), V1).unwrap();
        let drawn = DesignCoverFields {
            cover_background: jobs[0].cover_background.clone(),
            cover_background_end: jobs[0].cover_background_end.clone(),
            cover_icon: jobs[0].cover_icon.clone(),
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
        assert_eq!(lib.cover(&bare), Some(hash_of(&render(1))));
        assert_eq!(lib.to_render(V1), vec![damaged]);

        // A playlist that left design mode is not given a cover.
        lib.save(&bare, PlaylistImageMode::Generated, None).unwrap();
        assert!(
            !store_design_cover_if_current(&lib.conn, lib.root(), &bare, &drawn, &render(1))
                .unwrap()
        );
        assert_eq!(lib.cover(&bare), None);
    }

    #[test]
    fn a_render_at_a_new_version_is_recorded() {
        let lib = Library::new("design-version");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        assert_eq!(lib.render_version(&id), Some(V1));
        // The new drawing happens to give the same bytes.
        let v2 = DesignCover {
            png: render(1).png,
            render_version: V1 + 1,
        };
        lib.save(&id, PlaylistImageMode::Design, Some(&v2)).unwrap();
        assert_eq!(lib.render_version(&id), Some(V1 + 1));
        assert_eq!(lib.files(), vec![design_file(&id, "Mix")]);
        assert!(lib.to_render(V1 + 1).is_empty());
    }

    #[test]
    fn a_renamed_design_playlist_renames_its_cover_file() {
        let lib = Library::new("design-rename");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        lib.save_titled(&id, "Party", PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        assert_eq!(lib.files(), vec![design_file(&id, "Party")]);
        assert_eq!(lib.cover(&id), Some(hash_of(&render(1))));

        // Renamed without a render: the backfill renders it under the new name.
        db::update_playlist(
            &lib.conn,
            &id,
            "Road",
            None,
            PlaylistImageMode::Design,
            Some("#ff0000"),
            None,
            Some("note"),
        )
        .unwrap();
        assert_eq!(lib.to_render(V1), vec![id]);
    }

    #[test]
    fn a_deleted_playlist_forgets_its_render_version() {
        let lib = Library::new("design-delete");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        db::delete_playlist(&lib.conn, &id).unwrap();
        assert_eq!(lib.render_version(&id), None);
    }

    #[test]
    fn a_crop_saved_over_a_design_cover_replaces_it() {
        let lib = Library::new("design-crop");
        let id = lib.design_playlist("Mix", "#ff0000");
        lib.save(&id, PlaylistImageMode::Design, Some(&render(1)))
            .unwrap();
        // The editor bakes a crop for a switch to custom. Transparent, so it
        // lands on the design cover's own name, `<id>-Mix.png`.
        let source = lib.root().join("pick.png");
        let mut transparent = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            6,
            6,
            image::Rgba([77, 0, 0, 100]),
        ))
        .write_to(&mut Cursor::new(&mut transparent), image::ImageFormat::Png)
        .unwrap();
        std::fs::write(&source, transparent).unwrap();
        let crop = crate::artwork_write::store_cropped_playlist_art(
            lib.root(),
            &id,
            "Mix",
            source.to_str().unwrap(),
            crate::image_crop::ImageCrop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        )
        .unwrap();
        assert!(crop.ends_with(&design_file(&id, "Mix")));
        let crop_bytes = std::fs::read(&crop).unwrap();

        update_playlist_with_cover(
            &lib.conn,
            lib.root(),
            &id,
            &PlaylistSave {
                title: "Mix",
                description: None,
                image_mode: PlaylistImageMode::Custom,
                custom_image_path: Some(&crop),
                cover_background: None,
                cover_background_end: None,
                cover_icon: None,
                design_cover: None,
            },
        )
        .unwrap();
        assert_eq!(
            lib.cover(&id),
            Some(artwork_registry::sha256_hex(&crop_bytes))
        );
        assert_eq!(lib.files(), vec![design_file(&id, "Mix")]);
        assert_eq!(lib.images(), 1);
        assert_eq!(lib.render_version(&id), None);
    }

    #[test]
    fn a_design_render_must_be_a_small_square_png() {
        let lib = Library::new("design-invalid");
        let id = lib.design_playlist("Mix", "#ff0000");
        let save = |bytes: Vec<u8>| {
            lib.save(
                &id,
                PlaylistImageMode::Design,
                Some(&DesignCover {
                    png: bytes,
                    render_version: V1,
                }),
            )
            .unwrap_err()
        };
        assert!(save(png(8, 4, 1)).contains("square"));
        assert!(save(png(2049, 2049, 1)).contains("2048 px limit"));
        assert!(save(b"not an image".to_vec()).contains("not a PNG"));
        let mut huge = png(8, 8, 1);
        huge.resize(crate::artwork_write::MAX_DESIGN_COVER_BYTES + 1, 0);
        assert!(save(huge).contains("byte limit"));
        assert_eq!(lib.cover(&id), None);

        let encoded = |b64: String| DesignCoverRender {
            png_base64: b64,
            render_version: V1,
        };
        assert!(decode_design_cover(Some(&encoded("%%%".into()))).is_err());
        let too_long = "A".repeat(crate::artwork_write::MAX_DESIGN_COVER_BYTES / 3 * 4 + 8);
        assert!(decode_design_cover(Some(&encoded(too_long)))
            .err()
            .unwrap()
            .contains("size limit"));
        let decoded = decode_design_cover(Some(&encoded(BASE64.encode(render(1).png))))
            .unwrap()
            .unwrap();
        assert_eq!(decoded.png, render(1).png);
        assert_eq!(decoded.render_version, V1);
    }

    fn fs_bytes(root: &Path, rel: &str) -> Vec<u8> {
        std::fs::read(root.join(rel)).unwrap()
    }
}
