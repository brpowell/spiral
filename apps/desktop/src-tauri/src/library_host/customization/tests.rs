use super::*;
use serde_json::json;
use std::fs;
use tempfile::TempDir;

const SCRIPT: &[u8] = b"export function create() {}";

const SPRIG: &str = r##"{
    "id": "sprig-dark", "publisherId": "spiral", "version": "1.2.0", "name": "Sprig Dark",
    "tokens": {
        "color-bg": "#1a1c12", "color-text-primary": "#eee8d4", "color-accent": "#96c836",
        "color-danger": "#e07868", "font-ui": "rubik", "color-surface": "#ffffff"
    }
}"##;

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn item(dir: &Path, id: &str) -> ActiveItem {
    ActiveItem {
        effective_id: id.into(),
        version: "1.0.0".into(),
        name: "Test".into(),
        dir: dir.to_owned(),
    }
}

/// A theme item folder holding `manifest`.
fn theme_dir(manifest: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("theme.json"), manifest.as_bytes());
    dir
}

/// A visualizer item folder with `children` and an `index.js`.
fn viz_dir(children: serde_json::Value) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = json!({
        "id": "wave", "publisherId": "spiral", "version": "1.0.0", "name": "Wave",
        "author": "", "description": "", "children": children,
    });
    write(
        &dir.path().join("viz.json"),
        manifest.to_string().as_bytes(),
    );
    write(&dir.path().join("index.js"), SCRIPT);
    dir
}

fn canvas() -> serde_json::Value {
    json!([{ "kind": "canvas", "layout": "fill", "entry": "index.js" }])
}

fn viz_slot(dir: &Path) -> Result<(Slot, Vec<(FileHash, CustomizationFile)>), Refused> {
    visualizer_slot(
        &item(dir, "spiral.visualizer.wave"),
        &mut HashCache::default(),
    )
}

fn refused(result: Result<impl std::fmt::Debug, Refused>) -> Refused {
    match result {
        Err(refused) => refused,
        Ok(slot) => panic!("expected a refusal, got {slot:?}"),
    }
}

#[test]
fn a_theme_sends_its_authored_colours_and_font() {
    let dir = theme_dir(SPRIG);
    let slot = theme_slot(&item(dir.path(), "spiral.theme.sprig-dark")).unwrap();
    assert_eq!(slot.slot, APPEARANCE_SLOT);
    assert_eq!(slot.kind, SlotKind::theme());
    assert!(slot.files.is_empty());
    assert_eq!(slot.item.id.as_str(), "spiral.theme.sprig-dark");
    // Only authored colour tokens, never derived or unknown ones.
    assert_eq!(
        slot.payload,
        json!({
            "tokens": {
                "color-bg": "#1a1c12", "color-text-primary": "#eee8d4",
                "color-accent": "#96c836", "color-danger": "#e07868",
            },
            "font": "rubik",
        })
    );
}

#[test]
fn a_theme_with_an_unknown_font_gets_the_default_one() {
    let dir = theme_dir(&SPRIG.replace("\"rubik\"", "\"comic-sans\""));
    let slot = theme_slot(&item(dir.path(), "t")).unwrap();
    assert_eq!(slot.payload["font"], spk_format::THEME_FONT_IDS[0]);
}

#[test]
fn a_theme_a_device_could_not_derive_is_dropped() {
    for broken in [
        SPRIG.replace("#1a1c12", "red"),
        SPRIG.replace("\"color-bg\": \"#1a1c12\",", ""),
        "[]".to_owned(),
        "not json".to_owned(),
    ] {
        let dir = theme_dir(&broken);
        assert!(matches!(
            refused(theme_slot(&item(dir.path(), "t"))),
            Refused::Manifest(_)
        ));
    }
}

#[test]
fn a_visualizer_sends_cleaned_layers_and_its_files_by_hash() {
    let dir = viz_dir(json!([
        { "kind": "canvas", "layout": "fill", "entry": "index.js", "opacity": 0.5,
          "comment": "dropped", "source": "/etc/passwd" },
        { "id": "bg", "kind": "image", "layout": { "x": 0, "y": 0, "w": 1, "h": 1 },
          "asset": "assets/bg.PNG" },
        { "kind": "webgl", "layout": "fill", "entry": "index.js" },
    ]));
    write(&dir.path().join("assets/bg.PNG"), b"png bytes");
    let (slot, served) = viz_slot(dir.path()).unwrap();
    assert_eq!(slot.slot, VISUALIZER_SLOT);
    assert_eq!(
        slot.payload["children"],
        json!([
            { "kind": "canvas", "layout": "fill", "entry": "index.js", "opacity": 0.5 },
            { "id": "bg", "kind": "image", "layout": { "x": 0, "y": 0, "w": 1, "h": 1 },
              "asset": "assets/bg.PNG" },
            { "kind": "webgl", "layout": "fill", "entry": "index.js" },
        ])
    );
    // A file two layers name is sent once.
    assert_eq!(slot.files.len(), 2);
    assert_eq!(slot.files[0].path, "index.js");
    assert_eq!(slot.files[0].sha256, FileHash::of(SCRIPT));
    assert_eq!(slot.files[0].size, SCRIPT.len() as u64);
    assert_eq!(slot.files[0].media_type, "text/javascript");
    assert_eq!(slot.files[1].media_type, "image/png");
    assert_eq!(served.len(), 2);
    let (hash, file) = &served[0];
    assert_eq!(hash, &FileHash::of(SCRIPT));
    assert_eq!(
        file.path,
        dir.path().join("index.js").canonicalize().unwrap()
    );
    assert_eq!(file.kind, SlotKind::visualizer());
}

#[test]
fn every_built_in_visualizer_and_theme_resolves() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packs/builtin");
    for (folder, manifest) in [("themes", "theme.json"), ("visualizers", "viz.json")] {
        let mut count = 0;
        for entry in fs::read_dir(root.join(folder)).unwrap() {
            let dir = entry.unwrap().path();
            if !dir.join(manifest).is_file() {
                continue;
            }
            let item = item(&dir, &dir.display().to_string());
            match folder {
                "themes" => {
                    theme_slot(&item).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
                }
                _ => {
                    visualizer_slot(&item, &mut HashCache::default())
                        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
                }
            }
            count += 1;
        }
        assert!(count > 0, "no built-in {folder}");
    }
}

#[test]
fn plain_relative_paths_only() {
    for ok in ["index.js", "assets/bg.png", "assets/clips/a.b.webm"] {
        assert!(is_plain_relative_path(ok), "{ok}");
    }
    for bad in [
        "",
        "../index.js",
        "assets/../index.js",
        "assets/./bg.png",
        "assets//bg.png",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "C:index.js",
        "\\\\server\\share\\x.js",
        "assets\\bg.png",
        "index.js\0.png",
        "index.js:stream",
        "assets/bg.png.",
        "assets/bg.png ",
        "assets/CON.png",
        "assets/nul",
        "assets/com1.png",
        "LPT9.js",
        "assets/bad\nname.png",
    ] {
        assert!(!is_plain_relative_path(bad), "{bad:?}");
    }
}

#[test]
fn a_layer_naming_a_path_outside_its_item_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("secret.js"), b"secret");
    let escape = format!(
        "../{}/secret.js",
        outside.path().file_name().unwrap().to_str().unwrap()
    );
    for (kind, field, path) in [
        ("canvas", "entry", escape.as_str()),
        ("canvas", "entry", "/etc/hosts"),
        ("image", "asset", "assets/../../secret.png"),
        ("image", "asset", "/etc/hosts.png"),
        ("video", "asset", "C:/clip.webm"),
        ("video", "asset", "assets\\..\\clip.webm"),
    ] {
        let dir = viz_dir(json!([{ "kind": kind, "layout": "fill", field: path }]));
        assert!(
            matches!(refused(viz_slot(dir.path())), Refused::Path(_)),
            "{path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_file_outside_the_item_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("secret.js"), b"secret");
    let dir = viz_dir(canvas());
    fs::remove_file(dir.path().join("index.js")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.js"),
        dir.path().join("index.js"),
    )
    .unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::Symlink(_)));
}

#[cfg(unix)]
#[test]
fn a_symlink_inside_the_item_is_refused_too() {
    let dir = viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/bg.png" }]));
    write(&dir.path().join("real.png"), b"png");
    fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("real.png"),
        dir.path().join("assets/bg.png"),
    )
    .unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::Symlink(_)));
}

#[cfg(unix)]
#[test]
fn a_file_under_a_symlinked_folder_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("bg.png"), b"png");
    let dir = viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/bg.png" }]));
    std::os::unix::fs::symlink(outside.path(), dir.path().join("assets")).unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::Symlink(_)));
}

#[cfg(unix)]
#[test]
fn a_symlinked_manifest_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("theme.json"), SPRIG.as_bytes());
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("theme.json"),
        dir.path().join("theme.json"),
    )
    .unwrap();
    assert!(matches!(
        refused(theme_slot(&item(dir.path(), "t"))),
        Refused::Symlink(_)
    ));
}

#[cfg(unix)]
#[test]
fn a_hard_link_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("secret.js"), b"secret");
    let dir = viz_dir(canvas());
    fs::remove_file(dir.path().join("index.js")).unwrap();
    fs::hard_link(
        outside.path().join("secret.js"),
        dir.path().join("index.js"),
    )
    .unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::File(_)));
}

#[test]
fn a_folder_where_a_file_should_be_drops_the_slot() {
    let dir = viz_dir(canvas());
    fs::remove_file(dir.path().join("index.js")).unwrap();
    fs::create_dir(dir.path().join("index.js")).unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::File(_)));
}

#[test]
fn files_outside_their_kinds_limits_drop_the_slot() {
    // A script one byte over the visualizer cap.
    let dir = viz_dir(canvas());
    let cap = SlotKind::visualizer()
        .limits()
        .unwrap()
        .max_file_bytes("text/javascript")
        .unwrap();
    write(
        &dir.path().join("index.js"),
        &vec![b' '; usize::try_from(cap).unwrap() + 1],
    );
    assert!(matches!(refused(viz_slot(dir.path())), Refused::File(_)));

    // Types a layer can't hold.
    for (kind, asset) in [
        ("image", "assets/bg.svg"),
        ("video", "assets/clip.mov"),
        ("image", "assets/clip.webm"),
    ] {
        let dir = viz_dir(json!([{ "kind": kind, "layout": "fill", "asset": asset }]));
        write(&dir.path().join(asset), b"x");
        assert!(
            matches!(refused(viz_slot(dir.path())), Refused::File(_)),
            "{asset}"
        );
    }
}

#[test]
fn a_manifest_that_is_not_a_visualizer_drops_the_slot() {
    for children in [
        json!([]),
        json!("index.js"),
        json!([{ "kind": "html", "layout": "fill", "entry": "index.js" }]),
        json!([{ "kind": "canvas", "layout": "fill" }]),
        json!(["index.js"]),
    ] {
        let dir = viz_dir(children.clone());
        assert!(
            matches!(refused(viz_slot(dir.path())), Refused::Manifest(_)),
            "{children}"
        );
    }
}

fn source(active: ActiveItems) -> (Arc<Mutex<ActiveItems>>, SharedCustomization) {
    let active = Arc::new(Mutex::new(active));
    let reader = Arc::clone(&active);
    let source = DesktopCustomization::new(move || reader.lock().unwrap().clone());
    (active, SharedCustomization(Arc::new(source)))
}

fn block<T>(future: HostFuture<'_, T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
        .unwrap()
}

#[test]
fn a_source_serves_the_active_items_and_their_files_only() {
    let theme = theme_dir(SPRIG);
    let viz = viz_dir(canvas());
    let (_active, shared) = source(ActiveItems {
        theme: Some(item(theme.path(), "spiral.theme.sprig-dark")),
        visualizer: Some(item(viz.path(), "spiral.visualizer.wave")),
    });
    shared.0.refresh();
    let response = block(shared.customization(&Capabilities::default()));
    let slots: Vec<_> = response.slots.iter().map(|s| s.slot.as_str()).collect();
    assert_eq!(slots, [APPEARANCE_SLOT, VISUALIZER_SLOT]);

    let file = block(shared.file(&FileHash::of(SCRIPT))).unwrap();
    assert_eq!(
        file.path,
        viz.path().join("index.js").canonicalize().unwrap()
    );
    assert_eq!(file.media_type, "text/javascript");
    // A file on disk that no slot names is never served, whatever its hash.
    write(&viz.path().join("other.js"), b"other");
    assert_eq!(block(shared.file(&FileHash::of(b"other"))), None);
    assert_eq!(block(shared.file(&FileHash::of(SPRIG.as_bytes()))), None);
}

#[test]
fn a_bad_item_drops_only_its_own_slot() {
    let theme = theme_dir(SPRIG);
    let viz = viz_dir(json!([{ "kind": "canvas", "layout": "fill", "entry": "../x.js" }]));
    let (_active, shared) = source(ActiveItems {
        theme: Some(item(theme.path(), "t")),
        visualizer: Some(item(viz.path(), "v")),
    });
    shared.0.refresh();
    let response = block(shared.customization(&Capabilities::default()));
    let slots: Vec<_> = response.slots.iter().map(|s| s.slot.as_str()).collect();
    assert_eq!(slots, [APPEARANCE_SLOT]);
}

#[test]
fn the_revision_moves_only_when_a_slot_changes() {
    let theme = theme_dir(SPRIG);
    let viz = viz_dir(canvas());
    let (active, shared) = source(ActiveItems {
        theme: Some(item(theme.path(), "t")),
        visualizer: None,
    });
    let mut revisions = shared.revisions();
    let start = *revisions.borrow_and_update();
    shared.0.refresh();
    let first = *revisions.borrow_and_update();
    assert!(first > start);

    // Nothing changed: no new revision, no notice.
    shared.0.refresh();
    assert!(!revisions.has_changed().unwrap());

    // A new active visualizer.
    active.lock().unwrap().visualizer = Some(item(viz.path(), "v"));
    shared.0.refresh();
    let second = *revisions.borrow_and_update();
    assert!(second > first);
    let response = block(shared.customization(&Capabilities::default()));
    assert_eq!(response.revision, second);

    // The visualizer's script edited in place.
    write(
        &viz.path().join("index.js"),
        b"export function create() { draw(); }",
    );
    shared.0.refresh();
    assert!(*revisions.borrow_and_update() > second);
    assert_eq!(
        block(shared.file(&FileHash::of(SCRIPT))),
        None,
        "the old script is no longer served"
    );
}

/// GETs `path` from a host-api router serving `shared`, as a paired device.
async fn get_from_host(shared: SharedCustomization, path: &str) -> axum::http::StatusCode {
    use spiral_host_api::{router, DeviceAuth, DeviceStore, HostApi, SqliteHostLibrary};
    use tower::ServiceExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("library");
    let db = crate::settings::database_path_for_root(&root);
    crate::db::open_library(&db).unwrap();
    let library = SqliteHostLibrary::open(&db, &root).await.unwrap();
    let devices = Arc::new(DeviceStore::open(&tmp.path().join("host")).unwrap());
    let token = devices.issue("Phone", None).unwrap().token;
    let api = HostApi::new(library, DeviceAuth::new(devices), tmp.path().join("cache"))
        .with_customization(shared);
    let request = axum::http::Request::builder()
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    router(api).oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn a_file_swapped_after_resolving_is_refused_when_served() {
    let viz = viz_dir(canvas());
    let (_active, shared) = source(ActiveItems {
        theme: None,
        visualizer: Some(item(viz.path(), "v")),
    });
    shared.0.refresh();
    let path = format!("/v1/files/{}", FileHash::of(SCRIPT));
    assert_eq!(get_from_host(shared.clone(), &path).await, 200);

    // Swapped after the hash was taken: host-api hashes it again and refuses.
    write(&viz.path().join("index.js"), b"swapped in after the hash");
    assert_eq!(get_from_host(shared.clone(), &path).await, 404);
}
