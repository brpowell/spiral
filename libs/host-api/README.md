# spiral-host-api

The HTTP API a Spiral library host serves to its clients, such as the iOS app.

## How the pieces fit

| Item | What it does |
| --- | --- |
| `HostLibrary` | Where the data comes from. `SqliteHostLibrary` reads a `Library.db`, read-only. |
| `Authenticator` | Decides which bearer tokens are valid. |
| `router(HostApi)` | Builds the API from a library and an authenticator. |
| `HostLimits` | Per-request limits, set with `HostApi::with_limits`. |
| `HostIdentity` | The host's TLS key and certificate. |
| `serve_tls(...)` | Serves the router over TLS on a listener the host opened. |
| `serve_connection(io, router)` | Serves one stream that is already connected, such as a USB tunnel. |

A host wires them together like this:

```rust
let identity = HostIdentity::load_or_create(&app_data.join("host"))?;
let app = router(HostApi::new(library, auth, cache_dir));
serve_tls(listener, identity.server_config()?, app, ServeConfig::default(), shutdown).await?;
```

## Security

- **TLS 1.3 only.** The host has no certificate authority. Clients trust it by its key.
- **Key pinning.** On first run, `HostIdentity` creates a P-256 key in `identity.key`
  (mode 0600). Every start mints a fresh self-signed certificate from that key; the certificate
  is never stored. Clients pin `spki_sha256()`, the SHA-256 of the key's SubjectPublicKeyInfo.
  The certificate can change; the key can't.
- **A key no one else controls.** On Unix the key is refused if it is a symlink, isn't owned by
  the current user, or isn't 0600, or if its folder is owned or writable by someone else. The
  error says how to fix it, and the key is never replaced. On Windows, keep it in a per-user
  folder; it relies on that folder's ACL.
- **Bearer tokens.** Every route, unknown paths included, needs `Authorization: Bearer <token>`.
- **Trusted connections.** A connection is untrusted until a request on it authenticates.
  Untrusted connections get a short life and can be closed to make room for newcomers; trusted
  ones can't. A route that checks a credential of its own, such as pairing, marks its
  connection trusted with the `ConnectionTrust` in the request's extensions.
- **No trust by address.** A request from loopback or the LAN gets nothing without a token. The
  peer's IP is used only to limit how many untrusted connections it may open.

## Connection limits

The defaults in `ServeConfig`:

| Limit | Default | Notes |
| --- | --- | --- |
| Open connections | 64 | When every slot is trusted, new connections are closed at once. |
| Untrusted connections | 16 | When full, one is closed for the newcomer: the oldest still in its TLS handshake, else the oldest. |
| Untrusted connections per peer | 8 | A peer is one IP address. Over it, the peer's own oldest goes. |
| TLS handshake | 10 s | |
| Untrusted life | 10 s | From the handshake to the first authenticated request. |
| HTTP/1 request headers | 15 s | |
| Idle connection | 30 s | No request in flight. A response still streaming counts as in flight. |
| Write stall | 30 s | Per response: how long the peer may leave a chunk untaken. HTTP/2 pings don't count. |
| HTTP/2 streams per connection | 32 | |
| HTTP/2 ping interval | 30 s | A peer that doesn't answer is disconnected. |
| Drain | 10 s | How long in-flight requests get once a connection is asked to close. |

A client that stops reading a response for longer than the write-stall limit, such as a paused
audio stream, is disconnected. It reconnects and resumes with a `Range` request. Files go out in
64 KiB chunks, so a client must read at least 64 KiB per write-stall limit.

These limits make a denial of service from the LAN harder, not impossible. A peer without a token
can't hold a slot or push out a client that has authenticated. One that completes TLS handshakes
fast enough can still keep a new client from authenticating.

`serve_tls` rejects a config with a count of 0 or a duration outside 1 ms to 24 h. It returns
once every connection is closed; work a handler handed to another task may still be finishing.

The client picks HTTP/2 or HTTP/1.1 during the TLS handshake (ALPN). With no choice, it gets
HTTP/1.1.

## Request limits

The defaults in `HostLimits`. Auth runs first, so a request without a valid token gets 401 and
never takes a slot.

| Limit | Default | Notes |
| --- | --- | --- |
| Time to respond | 30 s | Until the status and headers are sent. Then 503 `timed out`. Bodies aren't timed. |
| Requests at once | 128 | Each counts until its headers are sent. |
| Snapshots at once | 2 | Each counts until its body is sent or dropped. |
| Audio responses at once | 32 | Each counts until its body is sent or dropped. |
| Request body | 4 KiB | Larger is 413, checked before auth. |

A request over a count limit gets 503 `busy` with `Retry-After` at once. It is never queued.

## Endpoints

Sync routes (`/v1/sync/*`) let a client mirror the catalog. Content routes serve files.

| Route | Returns |
| --- | --- |
| `GET /v1/sync/state` | Library id and current rev |
| `GET /v1/sync/snapshot` | The whole catalog |
| `GET /v1/sync/changes?library_id=&since=` | Changes since `since`, or a resnapshot |
| `GET /v1/tracks/{id}/audio` | The track's audio file. Supports range requests (`206`). |
| `GET /v1/artwork/{hash}?max=N` | An image by content hash, original or resized |

### Errors

Errors are JSON, `{ "error": "..." }`, with status 400, 401, 404, 405, 413, 416, 500, 501 or
503.

- A library that doesn't serve files answers 501 on the file routes.
- Audio: an unknown track, a missing file and a file outside its source folder all give the
  same 404.
- Artwork: a malformed hash is 404.

### Artwork sizes and caching

- Without `max`, you get the original.
- `max` is the longer side in pixels. It rounds up to 120, 300, 600 or 1200; anything larger
  gets 1200. `0` or a non-number is 400.
- Images are never upscaled. One that already fits comes back as the original.
- Resized images are JPEG, or PNG when the source has transparency.
- Resized images are cached in the `cache_dir` given to `HostApi`, never under `Artwork/`.
  Nothing evicts them; the host may delete them at any time.
- Responses carry `ETag: "<hash>-<size>"` (`orig` for the original) and
  `Cache-Control: private, max-age=31536000, immutable`. `If-None-Match` gets 304.

## dev-host

A small binary that serves a `Library.db` for development. Use a test database or a copy, never
your real library.

```bash
export SPIRAL_DEV_TOKEN="$(openssl rand -base64 32)"
cargo run -p spiral-host-api --features dev-host --bin dev-host -- --db /path/to/Library.db
```

| Flag | Default |
| --- | --- |
| `--db` | Required |
| `--spiral-folder` | The database's folder |
| `--cache-dir` | `cache` in the per-user data folder below |
| `--identity-dir` | `identity` in the per-user data folder below |
| `--addr` | `127.0.0.1:7878` |
| `--token-file` | None. Read instead of `SPIRAL_DEV_TOKEN`. |

- The per-user data folder is `spiral-dev-host` in `~/Library/Application Support` (macOS),
  `$XDG_DATA_HOME` or `~/.local/share` (Linux) or `%LOCALAPPDATA%` (Windows). It is never the
  shared temp folder, where another user could plant a key.
- The token comes from `SPIRAL_DEV_TOKEN` or `--token-file`, never a command-line argument,
  because other processes can read those. It must be at least 22 characters (128 bits).
- The cache and identity folders can't be inside the Spiral folder.

On start, dev-host prints its pin, `sha256//<base64>`. Pass it to curl with `--pinnedpubkey`.
curl also needs `-k` because the certificate is self-signed; the pin is still checked, and a
wrong pin fails.

```bash
PIN='sha256//<printed pin>'
AUTH="Authorization: Bearer $SPIRAL_DEV_TOKEN"

curl -k --pinnedpubkey "$PIN" -H "$AUTH" https://127.0.0.1:7878/v1/sync/state
curl -k --pinnedpubkey "$PIN" -H "$AUTH" https://127.0.0.1:7878/v1/sync/snapshot
curl -k --pinnedpubkey "$PIN" -H "$AUTH" \
  "https://127.0.0.1:7878/v1/sync/changes?library_id=<id>&since=<rev>"

# A whole track, then its first kilobyte (206 with Content-Range).
curl -k --pinnedpubkey "$PIN" -H "$AUTH" -o track.flac \
  https://127.0.0.1:7878/v1/tracks/<track-id>/audio
curl -k --pinnedpubkey "$PIN" -i -H "$AUTH" -H "Range: bytes=0-1023" -o - \
  https://127.0.0.1:7878/v1/tracks/<track-id>/audio

# Artwork: the original, then at most 300 px on the longer side.
curl -k --pinnedpubkey "$PIN" -i -H "$AUTH" -o cover \
  https://127.0.0.1:7878/v1/artwork/<hash>
curl -k --pinnedpubkey "$PIN" -i -H "$AUTH" -o cover-300.jpg \
  "https://127.0.0.1:7878/v1/artwork/<hash>?max=300"
```
