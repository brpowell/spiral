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

// Unix and Windows (NTFS) alike.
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

#[cfg(unix)]
fn mkfifo(path: &Path) {
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_blocking() {
    let dir = viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/bg.png" }]));
    fs::create_dir_all(dir.path().join("assets")).unwrap();
    mkfifo(&dir.path().join("assets/bg.png"));
    // Nothing writes to the FIFO: an open that blocked would never return.
    let (done, wait) = std::sync::mpsc::channel();
    let path = dir.path().to_owned();
    std::thread::spawn(move || {
        let _ = done.send(matches!(refused(viz_slot(&path)), Refused::File(_)));
    });
    let refused_as_file = wait
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the refresh hung on a FIFO");
    assert!(refused_as_file);
}

#[test]
fn a_slot_over_its_total_is_refused_before_the_rest_is_read() {
    let video = 64 * 1024 * 1024;
    let clip = |n: usize| json!({ "kind": "video", "layout": "fill", "asset": format!("assets/{n}.webm") });
    let dir = viz_dir(json!([clip(0), clip(1), clip(2), clip(3)]));
    for n in 0..4 {
        let file = File::create(dir.path().join(format!("assets/{n}.webm")))
            .or_else(|_| {
                fs::create_dir_all(dir.path().join("assets")).unwrap();
                File::create(dir.path().join(format!("assets/{n}.webm")))
            })
            .unwrap();
        // Sparse: as large as the cap without writing it.
        file.set_len(video).unwrap();
    }
    // The first two already hashed, as a refresh before would leave them:
    // together they fill the slot's 128 MiB.
    let mut hashes = HashCache::default();
    for n in 0..2 {
        let opened = item_file(dir.path(), &format!("assets/{n}.webm")).unwrap();
        let modified = opened.meta.modified().ok();
        hashes.0.insert(
            opened.path.clone(),
            (video, modified, FileHash::of(format!("{n}").as_bytes())),
        );
    }
    let item = item(dir.path(), "v");
    assert!(matches!(
        refused(visualizer_slot(&item, &mut hashes)),
        Refused::File(_)
    ));
    // Neither the third file, which went over, nor the fourth was read.
    assert_eq!(hashes.0.len(), 2);
}

#[test]
fn layers_are_capped() {
    let layer = json!({ "kind": "canvas", "layout": "fill", "entry": "index.js" });
    let dir = viz_dir(serde_json::Value::Array(vec![layer.clone(); MAX_LAYERS]));
    let (slot, _) = viz_slot(dir.path()).unwrap();
    assert_eq!(
        slot.payload["children"].as_array().unwrap().len(),
        MAX_LAYERS
    );
    assert_eq!(slot.files.len(), 1);

    let dir = viz_dir(serde_json::Value::Array(vec![layer; MAX_LAYERS + 1]));
    assert!(matches!(
        refused(viz_slot(dir.path())),
        Refused::Manifest(_)
    ));
}

#[test]
fn a_layer_keeps_only_its_own_kinds_fields() {
    let dir = viz_dir(json!([
        { "kind": "canvas", "layout": "fill", "entry": "index.js",
          "asset": "assets/x.png", "loop": true },
        { "kind": "image", "layout": "fill", "asset": "assets/bg.png",
          "entry": "index.js", "loop": false },
        { "kind": "video", "layout": "fill", "asset": "assets/clip.webm",
          "entry": "index.js", "loop": false },
    ]));
    write(&dir.path().join("assets/bg.png"), b"png");
    write(&dir.path().join("assets/clip.webm"), b"webm");
    let (slot, _) = viz_slot(dir.path()).unwrap();
    assert_eq!(
        slot.payload["children"],
        json!([
            { "kind": "canvas", "layout": "fill", "entry": "index.js" },
            { "kind": "image", "layout": "fill", "asset": "assets/bg.png" },
            { "kind": "video", "layout": "fill", "asset": "assets/clip.webm", "loop": false },
        ])
    );
    // Only the files the layers' own fields name.
    let paths: Vec<_> = slot.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["index.js", "assets/bg.png", "assets/clip.webm"]);
}

#[cfg(unix)]
#[test]
fn a_symlinked_item_folder_is_its_target() {
    // The item folder is where the scan found it, so a link to it is
    // trusted; everything is held to the folder it points to.
    let real = viz_dir(canvas());
    let links = tempfile::tempdir().unwrap();
    let linked = links.path().join("linked-item");
    std::os::unix::fs::symlink(real.path(), &linked).unwrap();
    let (slot, served) = viz_slot(&linked).unwrap();
    assert_eq!(slot.files[0].sha256, FileHash::of(SCRIPT));
    let target = real.path().canonicalize().unwrap();
    assert!(served
        .iter()
        .all(|(_, file)| file.path.starts_with(&target)));
}

#[test]
fn a_case_variant_path_never_leaves_the_item() {
    // On a case-insensitive volume `assets/BG.png` is `assets/bg.png`;
    // elsewhere it is missing. Either way nothing outside the item is read.
    let dir = viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/BG.png" }]));
    write(&dir.path().join("assets/bg.png"), b"png");
    let root = dir.path().canonicalize().unwrap();
    match item_file(dir.path(), "assets/BG.png") {
        Ok(file) => {
            assert!(file.path.starts_with(&root));
            let (slot, served) = viz_slot(dir.path()).unwrap();
            assert_eq!(slot.files[0].sha256, FileHash::of(b"png"));
            assert!(served[0].1.path.starts_with(&root));
        }
        Err(Refused::Io(..)) => {
            assert!(matches!(refused(viz_slot(dir.path())), Refused::Io(..)));
        }
        Err(other) => panic!("{other}"),
    }
}

#[test]
fn a_refused_slot_keeps_its_hashes() {
    let theme = theme_dir(SPRIG);
    let viz = viz_dir(json!([
        { "kind": "canvas", "layout": "fill", "entry": "index.js" },
        { "kind": "canvas", "layout": "fill", "entry": "missing.js" },
    ]));
    let (_active, shared) = source(ActiveItems {
        theme: Some(item(theme.path(), "t")),
        visualizer: Some(item(viz.path(), "v")),
    });
    shared.0.refresh();
    // `index.js` was hashed before `missing.js` refused the slot; the next
    // refresh needn't read it again.
    let state = lock(&shared.0.state);
    let script = viz.path().join("index.js").canonicalize().unwrap();
    assert!(state.hashes.0.contains_key(&script));
}

/// A junction at `link` to the folder `target`. Junctions need no admin
/// rights, unlike symlinks, so Windows CI can make them.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
}

#[cfg(windows)]
#[test]
fn a_junctioned_folder_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("bg.png"), b"png");
    let dir = viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/bg.png" }]));
    junction(&dir.path().join("assets"), outside.path());
    assert!(matches!(refused(viz_slot(dir.path())), Refused::Symlink(_)));
}

#[cfg(windows)]
#[test]
fn a_junction_deeper_in_the_path_drops_the_slot() {
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("bg.png"), b"png");
    let dir =
        viz_dir(json!([{ "kind": "image", "layout": "fill", "asset": "assets/clips/bg.png" }]));
    fs::create_dir_all(dir.path().join("assets")).unwrap();
    // Joined part by part: cmd reads "/clips" as a switch.
    junction(&dir.path().join("assets").join("clips"), outside.path());
    assert!(matches!(refused(viz_slot(dir.path())), Refused::Symlink(_)));
}

#[cfg(windows)]
#[test]
fn a_junctioned_item_folder_is_its_target() {
    // The item folder is where the scan found it, so a junction to it is
    // trusted; everything is held to the folder it points to.
    let real = viz_dir(canvas());
    let links = tempfile::tempdir().unwrap();
    let linked = links.path().join("linked-item");
    junction(&linked, real.path());
    let (slot, served) = viz_slot(&linked).unwrap();
    assert_eq!(slot.files[0].sha256, FileHash::of(SCRIPT));
    let target = real.path().canonicalize().unwrap();
    assert!(served
        .iter()
        .all(|(_, file)| file.path.starts_with(&target)));
}

#[cfg(windows)]
#[test]
fn a_file_with_two_names_on_windows_drops_the_slot() {
    // Both names inside the item: still refused, since nothing tells the
    // inside second name from one outside.
    let dir = viz_dir(canvas());
    fs::hard_link(dir.path().join("index.js"), dir.path().join("copy.js")).unwrap();
    assert!(matches!(refused(viz_slot(dir.path())), Refused::File(_)));
}
