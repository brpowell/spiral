//! Serves a `Library.db` over the host API, over TLS, for development.
//!
//! ```text
//! dev-host --db <Library.db> [--spiral-folder <dir>] [--cache-dir <dir>]
//!          [--identity-dir <dir>] [--addr 127.0.0.1:7878] [--token-file <file>]
//!          [--pair] [--advertise] [--theme <theme.json>] [--share-listens]
//! ```
//!
//! The token comes from `--token-file` or else `SPIRAL_DEV_TOKEN`, never from
//! the command line, where other processes could read it. There is no
//! default, and it must be at least 22 characters (128 bits as base64).
//!
//! With `--pair`, devices pair over `POST /v1/pair` and `POST /v1/pair/wait`
//! and are kept in `devices.db` in the identity folder. A pairing window
//! opens at start-up and its invite URI is printed; each claim is confirmed
//! on stdin, and a device has as long as the user to send its wait. Paired
//! devices' tokens work, and so does the dev token if one is set (it is
//! optional then): a request may present either.
//! With `--advertise`, it advertises itself over Bonjour as `_spiral._tcp`
//! while it runs, and says goodbye on Ctrl-C. `--addr` must then be a LAN
//! address or `0.0.0.0`/`[::]`. Discovery is only a hint: clients trust the
//! pinned key, never the advertisement.
//!
//! The TLS key lives in `--identity-dir` and resized artwork goes to
//! `--cache-dir`, by default `identity` and `cache` in a per-user
//! `spiral-dev-host` data folder (never the shared temp folder, where
//! another user could plant a key). Both are refused inside the Spiral
//! folder. On start it prints the key's pin for `curl --pinnedpubkey`.
//!
//! With `--theme`, devices are shown that `theme.json` (a theme pack's
//! manifest) in their `appearance` slot, as the desktop app will show its
//! active theme. It is read again whenever it changes, and devices subscribed
//! to `customization_changed` hear of it. Its tokens go out unchecked, so a
//! broken file tests the device's fallback.
//!
//! With `--share-listens`, devices read the library's listening history and
//! add their own plays to it. It is the only thing that makes dev-host write
//! to the database, so use a copy.

use spiral_host_api::{
    router, serve_tls, AdvertiseConfig, Advertiser, AuthFuture, Authenticator, ConfirmFuture,
    CustomizationFile, CustomizationSource, DevTokenAuth, DeviceAuth, DeviceStore, HostApi,
    HostFuture, HostIdentity, HostLibraryError, ListenLog, Pairing, PairingConfig, PairingConfirm,
    PairingWindow, ServeConfig, SqliteHostLibrary,
};
use spiral_sync::host_listens::{merge_listens, ListeningDevice, Merged};
use spiral_sync::{
    Capabilities, CustomizationResponse, CustomizationRevision, FileHash, ItemId, ListenUpload,
    PairingInvite, Slot, SlotItem, SlotKind, APPEARANCE_SLOT,
};
use std::ffi::OsString;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};

const USAGE: &str = "usage: dev-host --db <Library.db> [--spiral-folder <dir>] \
                     [--cache-dir <dir>] [--identity-dir <dir>] [--addr <ip:port>] \
                     [--token-file <file>] [--pair] [--advertise] [--theme <theme.json>] \
                     [--share-listens]\n\
                     The token comes from --token-file or SPIRAL_DEV_TOKEN; with --pair it \
                     is optional.";

/// The name paired devices are told the host goes by.
const HOST_NAME: &str = "dev-host";

const TOKEN_ENV: &str = "SPIRAL_DEV_TOKEN";

/// 22 base64 characters carry 128 bits.
const MIN_TOKEN_LEN: usize = 22;

#[derive(Debug, PartialEq, Eq)]
struct Args {
    db: PathBuf,
    spiral_folder: PathBuf,
    cache_dir: PathBuf,
    identity_dir: PathBuf,
    addr: SocketAddr,
    token_file: Option<PathBuf>,
    pair: bool,
    advertise: bool,
    theme: Option<PathBuf>,
    share_listens: bool,
}

/// Parses the arguments after the program name. `state_dir` is where the
/// default cache and identity folders go: a per-user folder, if the OS has
/// one.
fn parse_args(
    args: impl IntoIterator<Item = OsString>,
    state_dir: Option<&Path>,
) -> Result<Args, String> {
    let mut db = None;
    let mut spiral_folder = None;
    let mut cache_dir = None;
    let mut identity_dir = None;
    let mut addr: SocketAddr = "127.0.0.1:7878".parse().unwrap();
    let mut token_file = None;
    let mut pair = false;
    let mut advertise = false;
    let mut theme = None;
    let mut share_listens = false;
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let flag = flag.to_string_lossy().into_owned();
        if flag == "-h" || flag == "--help" {
            return Err(USAGE.into());
        }
        if flag == "--pair" {
            pair = true;
            continue;
        }
        if flag == "--advertise" {
            advertise = true;
            continue;
        }
        if flag == "--share-listens" {
            share_listens = true;
            continue;
        }
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--db" => db = Some(PathBuf::from(value()?)),
            "--spiral-folder" => spiral_folder = Some(PathBuf::from(value()?)),
            "--cache-dir" => cache_dir = Some(PathBuf::from(value()?)),
            "--identity-dir" => identity_dir = Some(PathBuf::from(value()?)),
            "--addr" => {
                let v = value()?;
                let v = v.to_string_lossy();
                addr = v.parse().map_err(|e| format!("--addr {v}: {e}"))?;
            }
            "--token-file" => token_file = Some(PathBuf::from(value()?)),
            "--theme" => theme = Some(PathBuf::from(value()?)),
            "--token" => {
                return Err(format!(
                    "--token is gone: a token on the command line shows in `ps`. \
                     Set {TOKEN_ENV} or pass --token-file."
                ))
            }
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("--db is required\n{USAGE}"))?;
    if advertise && addr.ip().is_loopback() {
        return Err(format!(
            "--advertise needs --addr on a LAN address, such as 0.0.0.0:{}; \
             {addr} is loopback",
            addr.port()
        ));
    }
    let spiral_folder = match spiral_folder {
        Some(folder) => folder,
        None => match db.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        },
    };
    Ok(Args {
        db,
        spiral_folder,
        cache_dir: default_in(cache_dir, state_dir, "cache", "--cache-dir")?,
        identity_dir: default_in(identity_dir, state_dir, "identity", "--identity-dir")?,
        addr,
        token_file,
        pair,
        advertise,
        theme,
        share_listens,
    })
}

/// `given`, or `name` in `state_dir`.
fn default_in(
    given: Option<PathBuf>,
    state_dir: Option<&Path>,
    name: &str,
    flag: &str,
) -> Result<PathBuf, String> {
    match (given, state_dir) {
        (Some(dir), _) => Ok(dir),
        (None, Some(state)) => Ok(state.join(name)),
        (None, None) => Err(format!("no per-user data folder found; pass {flag}")),
    }
}

/// The per-user folder for dev-host's state: `spiral-dev-host` in the OS's
/// app data folder for the current user.
fn default_state_dir() -> Option<PathBuf> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|home| home.join(".local/share")))
    };
    base.map(|base| base.join("spiral-dev-host"))
}

/// The token: the first line of `token_file` when one is given, else the
/// value of `SPIRAL_DEV_TOKEN` (`env`). Surrounding whitespace is dropped,
/// and a token shorter than [`MIN_TOKEN_LEN`] is refused.
fn load_token(token_file: Option<&Path>, env: Option<OsString>) -> Result<String, String> {
    load_optional_token(token_file, env)?.ok_or_else(|| {
        format!(
            "refusing to start without a token: set {TOKEN_ENV} or pass --token-file. \
             Make one with `openssl rand -base64 32`."
        )
    })
}

/// Like [`load_token`], but no token at all is `None` rather than an error.
fn load_optional_token(
    token_file: Option<&Path>,
    env: Option<OsString>,
) -> Result<Option<String>, String> {
    let token = match token_file {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| format!("--token-file {}: {e}", path.display()))?
            .lines()
            .next()
            .unwrap_or_default()
            .to_string(),
        None => env
            .map(|v| {
                v.into_string()
                    .map_err(|_| format!("{TOKEN_ENV} is not valid UTF-8"))
            })
            .transpose()?
            .unwrap_or_default(),
    };
    let token = token.trim();
    if token.is_empty() {
        return match token_file {
            Some(path) => Err(format!("--token-file {} is empty", path.display())),
            None => Ok(None),
        };
    }
    if token.chars().count() < MIN_TOKEN_LEN {
        return Err(format!(
            "the token is too short to resist guessing: use at least {MIN_TOKEN_LEN} \
             characters, such as `openssl rand -base64 32`"
        ));
    }
    Ok(Some(token.to_string()))
}

/// Refuses `dir` inside the Spiral folder, which belongs to the library and
/// is copied with it. Nothing is created here.
fn check_outside_spiral_folder(flag: &str, dir: &Path, spiral_folder: &Path) -> Result<(), String> {
    let resolved = resolve(dir).map_err(|e| format!("{flag} {}: {e}", dir.display()))?;
    if let Ok(spiral) = std::fs::canonicalize(spiral_folder) {
        if resolved.starts_with(&spiral) {
            return Err(format!(
                "{flag} {} is inside the Spiral folder; pick a folder outside it",
                dir.display()
            ));
        }
    }
    Ok(())
}

/// `path` with symlinks resolved, though its last parts may not exist yet:
/// its nearest existing ancestor canonicalized, plus the rest.
fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(base) => return Ok(missing.into_iter().rev().fold(base, |p, part| p.join(part))),
            Err(e) => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(e);
                };
                missing.push(name.to_owned());
                existing = parent;
            }
        }
    }
}

/// Adds devices' plays straight to the database.
struct DevListenLog(PathBuf);

impl ListenLog for DevListenLog {
    fn recording(&self) -> bool {
        true
    }

    fn merge(
        &self,
        device: &ListeningDevice,
        upload: &ListenUpload,
    ) -> Result<Merged, HostLibraryError> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(HostLibraryError::storage)?
            .as_millis() as i64;
        let conn = rusqlite::Connection::open_with_flags(
            &self.0,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(HostLibraryError::storage)?;
        merge_listens(&conn, device, upload, now_ms).map_err(HostLibraryError::storage)
    }
}

/// Everything that can fail before serving, as the message to print. The
/// dev token is optional with `--pair`.
fn prepare(args: &Args) -> Result<(Option<String>, HostIdentity), String> {
    let env = std::env::var_os(TOKEN_ENV);
    let token = if args.pair {
        load_optional_token(args.token_file.as_deref(), env)?
    } else {
        Some(load_token(args.token_file.as_deref(), env)?)
    };
    // The cache holds resized artwork; the desktop app owns the Spiral
    // folder's `Artwork/`. The key must never travel with a copied library.
    check_outside_spiral_folder("--cache-dir", &args.cache_dir, &args.spiral_folder)?;
    check_outside_spiral_folder("--identity-dir", &args.identity_dir, &args.spiral_folder)?;
    std::fs::create_dir_all(&args.cache_dir)
        .map_err(|e| format!("can't create --cache-dir {}: {e}", args.cache_dir.display()))?;
    let identity = HostIdentity::load_or_create(&args.identity_dir).map_err(|e| e.to_string())?;
    Ok((token, identity))
}

/// The API with pairing: devices in `devices.db` in the identity folder,
/// a window opened now, and its invite printed.
fn pairing_api(
    args: &Args,
    identity: &HostIdentity,
    library: SqliteHostLibrary,
    token: Option<String>,
) -> Result<HostApi, String> {
    let devices = Arc::new(DeviceStore::open(&args.identity_dir).map_err(|e| e.to_string())?);
    // A person with curl may take a while between the claim and the wait.
    let config = PairingConfig::default();
    let window = Arc::new(PairingWindow::new(PairingConfig {
        wait_timeout: config.confirm_timeout,
        ..config
    }));
    let opened = window
        .open()
        .map_err(|e| format!("can't open a pairing window: {e}"))?;
    let invite = PairingInvite {
        hosts: invite_hosts(args.addr),
        port: args.addr.port(),
        spki_sha256: identity.spki_sha256(),
        local_name: None,
        secret: opened.secret.clone(),
    };
    let paired = devices.list().map_err(|e| e.to_string())?;
    println!(
        "devices: {} ({} paired)",
        devices.path().display(),
        paired.len()
    );
    println!(
        "pairing open for {} s; restart dev-host to pair another device",
        window.config().window_ttl.as_secs()
    );
    println!("invite: {}", invite.to_uri());
    let curl = format!(
        "curl -sk --pinnedpubkey '{}' -H 'Content-Type: application/json'",
        identity.curl_pin()
    );
    let addr = args.addr;
    println!("pair with curl: claim, then wait for your answer here");
    println!("  SECRET='{}'", opened.secret.to_base64url());
    println!(
        r#"  ATTEMPT=$({curl} -d "{{\"secret\":\"$SECRET\",\"device_name\":\"curl\",\"nonce\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}}" https://{addr}/v1/pair | sed -E 's/.*"attempt":"([^"]+)".*/\1/')"#
    );
    println!(
        r#"  {curl} -d "{{\"secret\":\"$SECRET\",\"attempt\":\"$ATTEMPT\"}}" https://{addr}/v1/pair/wait"#
    );
    let auth = DevHostAuth {
        devices: DeviceAuth::new(Arc::clone(&devices)),
        dev: token.map(DevTokenAuth::new),
    };
    let mut connected = devices.presence().subscribe();
    tokio::spawn(async move {
        while connected.changed().await.is_ok() {
            let ids = connected.borrow_and_update().clone();
            tracing::info!(connected = ?ids, "connected devices changed");
        }
    });
    let pairing = Pairing::new(window, devices, StdinConfirm::spawn(), HOST_NAME);
    Ok(HostApi::new(library, auth, args.cache_dir.clone()).with_pairing(pairing))
}

/// `--theme`: one `appearance` slot from a theme.json, read again when the
/// file changes.
#[derive(Clone)]
struct ThemeFile {
    response: Arc<std::sync::Mutex<CustomizationResponse>>,
    revisions: Arc<tokio::sync::watch::Sender<CustomizationRevision>>,
}

impl ThemeFile {
    /// Reads `path` now and once a second after, on a thread of its own.
    fn watch(path: PathBuf) -> Self {
        let empty = CustomizationResponse {
            revision: CustomizationRevision(0),
            slots: vec![],
        };
        let source = ThemeFile {
            response: Arc::new(std::sync::Mutex::new(empty)),
            revisions: Arc::new(tokio::sync::watch::channel(CustomizationRevision(0)).0),
        };
        let watcher = source.clone();
        std::thread::spawn(move || {
            let mut last: Option<Vec<u8>> = None;
            loop {
                let bytes = std::fs::read(&path).ok();
                if bytes != last {
                    watcher.load(&path, bytes.as_deref());
                    last = bytes;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        });
        source
    }

    /// Shows the theme in `bytes`, or no slot if it doesn't read, under the
    /// next revision.
    fn load(&self, path: &Path, bytes: Option<&[u8]>) {
        let slot = match bytes.map(theme_slot) {
            Some(Ok(slot)) => {
                tracing::info!(theme = %slot.item.name, "showing devices a theme");
                Some(slot)
            }
            Some(Err(e)) => {
                tracing::warn!("{}: {e}; showing no theme", path.display());
                None
            }
            None => {
                tracing::warn!("can't read {}; showing no theme", path.display());
                None
            }
        };
        let mut response = self.response.lock().unwrap_or_else(|e| e.into_inner());
        response.revision = CustomizationRevision(response.revision.0 + 1);
        response.slots = slot.into_iter().collect();
        self.revisions.send_replace(response.revision);
    }
}

/// The `appearance` slot for a theme.json: its colour tokens and font as
/// they are, unchecked.
fn theme_slot(bytes: &[u8]) -> Result<Slot, String> {
    let manifest: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let text = |key: &str| {
        manifest[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("no {key:?}"))
    };
    let tokens = manifest["tokens"]
        .as_object()
        .ok_or_else(|| "no \"tokens\"".to_owned())?;
    let colours: serde_json::Map<String, serde_json::Value> = tokens
        .iter()
        .filter(|(key, _)| key.starts_with("color-"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Ok(Slot {
        slot: APPEARANCE_SLOT.into(),
        kind: SlotKind::theme(),
        item: SlotItem {
            id: ItemId::new(&text("publisherId")?, "theme", &text("id")?),
            version: text("version")?,
            name: text("name")?,
        },
        payload: serde_json::json!({
            "tokens": colours,
            "font": tokens.get("font-ui").cloned().unwrap_or_else(|| "system-ui".into()),
        }),
        files: vec![],
    })
}

impl CustomizationSource for ThemeFile {
    fn customization<'a>(
        &'a self,
        _capabilities: &'a Capabilities,
    ) -> HostFuture<'a, CustomizationResponse> {
        let response = self
            .response
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        Box::pin(async move { Ok(response) })
    }

    fn revisions(&self) -> tokio::sync::watch::Receiver<CustomizationRevision> {
        self.revisions.subscribe()
    }

    fn file<'a>(&'a self, _sha256: &'a FileHash) -> HostFuture<'a, Option<CustomizationFile>> {
        Box::pin(async { Ok(None) })
    }
}

/// The addresses an invite lists: `addr`'s IP, or for a wildcard address
/// the one this machine would reach the network from (no packet is sent),
/// else loopback.
fn invite_hosts(addr: SocketAddr) -> Vec<IpAddr> {
    let ip = addr.ip();
    if !ip.is_unspecified() {
        return vec![ip];
    }
    let (probe, loopback): (SocketAddr, IpAddr) = match ip {
        IpAddr::V4(_) => (
            (Ipv4Addr::new(192, 0, 2, 1), 9).into(),
            Ipv4Addr::LOCALHOST.into(),
        ),
        IpAddr::V6(_) => (
            (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1), 9).into(),
            Ipv6Addr::LOCALHOST.into(),
        ),
    };
    let local = UdpSocket::bind((ip, 0))
        .and_then(|socket| {
            socket.connect(probe)?;
            socket.local_addr()
        })
        .map(|local| local.ip());
    match local {
        Ok(local) if !local.is_unspecified() => vec![local],
        _ => vec![loopback],
    }
}

/// A paired device's token, or the dev token when one is set. Device tokens
/// are tried first; a request presenting the dev token is the device `dev`.
struct DevHostAuth {
    devices: DeviceAuth,
    dev: Option<DevTokenAuth>,
}

impl Authenticator for DevHostAuth {
    fn authenticate<'a>(&'a self, token: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            if let Some(device) = self.devices.authenticate(token).await {
                return Some(device);
            }
            match &self.dev {
                Some(dev) => dev.authenticate(token).await,
                None => None,
            }
        })
    }
}

/// Asks on the terminal: `Pair "<name>"? [y/N]`. Anything but `y` or `yes`
/// declines. Lines typed before the question are ignored.
struct StdinConfirm {
    lines: Mutex<mpsc::UnboundedReceiver<String>>,
}

impl StdinConfirm {
    /// Reads stdin on a thread of its own for as long as dev-host runs.
    fn spawn() -> Self {
        let (sender, lines) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        StdinConfirm {
            lines: Mutex::new(lines),
        }
    }
}

impl PairingConfirm for StdinConfirm {
    fn confirm<'a>(&'a self, device_name: &'a str, check_code: &'a str) -> ConfirmFuture<'a> {
        Box::pin(async move {
            let mut lines = self.lines.lock().await;
            while lines.try_recv().is_ok() {}
            // The name has no control characters, so it can't drive the
            // terminal.
            print!("Pair \"{device_name}\" (code {check_code})? [y/N] ");
            let _ = std::io::stdout().flush();
            let answer = lines.recv().await.unwrap_or_default();
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
        })
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let state_dir = default_state_dir();
    let args = match parse_args(std::env::args_os().skip(1), state_dir.as_deref()) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let (token, identity) = match prepare(&args) {
        Ok(ready) => ready,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let tls = match identity.server_config() {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let library = match SqliteHostLibrary::open(&args.db, &args.spiral_folder).await {
        // Whatever the database says, never serve the key or the cache.
        Ok(library) => library.with_private_dirs([&args.identity_dir, &args.cache_dir]),
        Err(e) => {
            eprintln!("can't open {}: {e}", args.db.display());
            return ExitCode::FAILURE;
        }
    };
    let library = if args.share_listens {
        println!("adding devices' plays to {}", args.db.display());
        library.with_listen_log(DevListenLog(args.db.clone()))
    } else {
        library
    };
    let listener = match tokio::net::TcpListener::bind(args.addr).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("can't listen on {}: {e}", args.addr);
            return ExitCode::FAILURE;
        }
    };
    tracing::info!(
        db = %args.db.display(),
        spiral_folder = %args.spiral_folder.display(),
        cache_dir = %args.cache_dir.display(),
        identity_dir = %args.identity_dir.display(),
        "dev-host ready"
    );
    let pin = identity.curl_pin();
    println!("dev-host listening on https://{}", args.addr);
    println!("pin: {pin}");
    let api = if args.pair {
        match pairing_api(&args, &identity, library, token) {
            Ok(api) => api,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!(
            "try: curl -k --pinnedpubkey '{pin}' -H \"Authorization: Bearer ${TOKEN_ENV}\" \
             https://{}/v1/sync/state",
            args.addr
        );
        let token = token.expect("a token is required without --pair");
        HostApi::new(library, DevTokenAuth::new(token), args.cache_dir)
    };
    let api = match &args.theme {
        Some(path) => {
            println!("showing devices the theme in {}", path.display());
            api.with_customization(ThemeFile::watch(path.clone()))
        }
        None => api,
    };
    let app = router(api);
    // Never fatal: the host serves whether or not it can advertise.
    let advertiser = if args.advertise {
        let config = AdvertiseConfig {
            name: HOST_NAME.to_string(),
            port: args.addr.port(),
            spki_sha256: identity.spki_sha256(),
            listen: vec![args.addr.ip()],
        };
        match Advertiser::start(&config) {
            Ok(advertiser) => {
                println!("advertising as {}", advertiser.fullname());
                Some(advertiser)
            }
            Err(e) => {
                tracing::warn!("not advertising: {e}");
                None
            }
        }
    } else {
        None
    };
    let shutdown = async move {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutting down");
        // Goodbye first, so browsers drop the host while it drains.
        if let Some(advertiser) = advertiser {
            let _ = tokio::task::spawn_blocking(move || advertiser.stop()).await;
        }
    };
    match serve_tls(listener, tls, app, ServeConfig::default(), shutdown).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(OsString::from), Some(Path::new("/state")))
    }

    #[test]
    fn defaults_come_from_the_database_and_the_state_folder() {
        let args = parse(&["--db", "/lib/Library.db"]).unwrap();
        assert_eq!(
            args,
            Args {
                db: "/lib/Library.db".into(),
                spiral_folder: "/lib".into(),
                cache_dir: "/state/cache".into(),
                identity_dir: "/state/identity".into(),
                addr: "127.0.0.1:7878".parse().unwrap(),
                token_file: None,
                pair: false,
                advertise: false,
                theme: None,
                share_listens: false,
            }
        );
        // A bare file name lives in the current folder.
        assert_eq!(
            parse(&["--db", "Library.db"]).unwrap().spiral_folder,
            Path::new(".")
        );
    }

    #[test]
    fn every_flag_is_read() {
        let args = parse(&[
            "--addr",
            "0.0.0.0:9000",
            "--db",
            "a.db",
            "--spiral-folder",
            "/spiral",
            "--cache-dir",
            "/cache",
            "--identity-dir",
            "/identity",
            "--token-file",
            "/secret",
            "--pair",
            "--advertise",
        ])
        .unwrap();
        assert_eq!(args.addr, "0.0.0.0:9000".parse().unwrap());
        assert_eq!(args.db, Path::new("a.db"));
        assert_eq!(args.spiral_folder, Path::new("/spiral"));
        assert_eq!(args.cache_dir, Path::new("/cache"));
        assert_eq!(args.identity_dir, Path::new("/identity"));
        assert_eq!(args.token_file.as_deref(), Some(Path::new("/secret")));
        assert!(args.pair);
        assert!(args.advertise);
    }

    #[test]
    fn advertise_needs_a_lan_address() {
        let err = parse(&["--db", "a.db", "--advertise"]).unwrap_err();
        assert!(err.contains("loopback"), "{err}");
        let err = parse(&["--db", "a.db", "--advertise", "--addr", "[::1]:7878"]).unwrap_err();
        assert!(err.contains("loopback"), "{err}");
        assert!(parse(&["--db", "a.db", "--advertise", "--addr", "[::]:7878"]).is_ok());
    }

    #[test]
    fn with_pair_the_token_is_optional_but_still_checked() {
        assert_eq!(load_optional_token(None, None).unwrap(), None);
        assert_eq!(load_optional_token(None, Some("".into())).unwrap(), None);
        assert!(load_optional_token(None, Some("short".into())).is_err());
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("token");
        std::fs::write(&empty, "\n").unwrap();
        assert!(load_optional_token(Some(&empty), None).is_err());
        assert_eq!(
            load_optional_token(None, Some("a".repeat(22).into())).unwrap(),
            Some("a".repeat(22))
        );
    }

    #[test]
    fn the_invite_lists_a_reachable_address() {
        let given: SocketAddr = "192.168.1.20:7878".parse().unwrap();
        assert_eq!(invite_hosts(given), [given.ip()]);
        for wildcard in ["0.0.0.0:7878", "[::]:7878"] {
            let hosts = invite_hosts(wildcard.parse().unwrap());
            assert_eq!(hosts.len(), 1);
            assert!(!hosts[0].is_unspecified(), "{hosts:?}");
        }
    }

    #[tokio::test]
    async fn either_token_works_with_pair() {
        let dir = tempfile::tempdir().unwrap();
        let devices = Arc::new(DeviceStore::open(dir.path()).unwrap());
        let issued = devices.issue("Phone", None).unwrap();
        let dev_token = "d".repeat(22);
        let auth = DevHostAuth {
            devices: DeviceAuth::new(Arc::clone(&devices)),
            dev: Some(DevTokenAuth::new(dev_token.clone())),
        };
        let id = |token: &str| {
            let token = token.to_string();
            let auth = &auth;
            async move { auth.authenticate(&token).await.map(|d| d.device_id) }
        };
        assert_eq!(id(&issued.token).await, Some(issued.device.id));
        assert_eq!(id(&dev_token).await, Some("dev".into()));
        assert_eq!(id("wrong").await, None);
        let devices_only = DevHostAuth {
            devices: DeviceAuth::new(devices),
            dev: None,
        };
        assert_eq!(devices_only.authenticate(&dev_token).await, None);
    }

    #[test]
    fn bad_arguments_are_errors() {
        for (args, expected) in [
            (&[][..], "--db is required"),
            (&["--db"][..], "--db needs a value"),
            (&["--db", "a.db", "--addr", "nope"][..], "--addr nope"),
            (
                &["--db", "a.db", "--port", "1"][..],
                "unknown argument --port",
            ),
            (
                &["--db", "a.db", "--token", "secret"][..],
                "--token is gone",
            ),
            (&["--help"][..], "usage:"),
        ] {
            let err = parse(args).unwrap_err();
            assert!(err.contains(expected), "{args:?}: {err}");
            assert!(!err.contains("secret"), "{args:?}: {err}");
        }
    }

    #[test]
    fn the_token_comes_from_the_file_first_then_the_environment() {
        const FILE_TOKEN: &str = "file-0123456789abcdefghij";
        const ENV_TOKEN: &str = "env-0123456789abcdefghijk";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        std::fs::write(&file, format!("{FILE_TOKEN}\n")).unwrap();
        assert_eq!(
            load_token(Some(&file), Some(ENV_TOKEN.into())).unwrap(),
            FILE_TOKEN
        );
        assert_eq!(
            load_token(None, Some(format!(" {ENV_TOKEN} ").into())).unwrap(),
            ENV_TOKEN
        );

        std::fs::write(&file, "\n").unwrap();
        let missing = dir.path().join("missing");
        for (file, env) in [
            (None, None),
            (None, Some(OsString::from(""))),
            (Some(file.as_path()), Some(ENV_TOKEN.into())),
            (Some(missing.as_path()), None),
        ] {
            assert!(load_token(file, env).is_err());
        }
    }

    #[test]
    fn a_short_token_is_refused() {
        let err = load_token(None, Some("dev-secret".into())).unwrap_err();
        assert!(err.contains("openssl rand -base64 32"), "{err}");
        // 21 characters is one short; 22 is enough.
        assert!(load_token(None, Some("a".repeat(21).into())).is_err());
        load_token(None, Some("a".repeat(22).into())).unwrap();
    }

    #[test]
    fn without_a_per_user_folder_the_folders_must_be_given() {
        let parse = |args: &[&str]| parse_args(args.iter().map(OsString::from), None);
        let err = parse(&["--db", "a.db"]).unwrap_err();
        assert!(err.contains("--cache-dir"), "{err}");
        let err = parse(&["--db", "a.db", "--cache-dir", "/c"]).unwrap_err();
        assert!(err.contains("--identity-dir"), "{err}");
        parse(&["--db", "a.db", "--cache-dir", "/c", "--identity-dir", "/i"]).unwrap();
    }

    #[test]
    fn state_folders_are_refused_inside_the_spiral_folder() {
        let spiral = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let inside = spiral.path().join("host").join("keys");
        let err =
            check_outside_spiral_folder("--identity-dir", &inside, spiral.path()).unwrap_err();
        assert!(err.contains("inside the Spiral folder"), "{err}");
        assert!(!inside.exists(), "a refused folder is never created");
        check_outside_spiral_folder("--identity-dir", &outside.path().join("id"), spiral.path())
            .unwrap();
    }

    #[test]
    fn a_theme_json_becomes_an_appearance_slot() {
        let manifest = br##"{ "id": "paper", "publisherId": "acme", "version": "1.2.0",
            "name": "Paper", "tokens": { "color-bg": "#f7f3ea", "color-accent": "tomato",
            "font-ui": "inter" } }"##;
        let slot = theme_slot(manifest).unwrap();
        assert_eq!(slot.slot, APPEARANCE_SLOT);
        assert_eq!(slot.item.id.to_string(), "acme.theme.paper");
        assert_eq!(
            slot.payload,
            serde_json::json!({
                "tokens": { "color-bg": "#f7f3ea", "color-accent": "tomato" },
                "font": "inter",
            })
        );
        assert!(theme_slot(b"{}").is_err());
    }
}
