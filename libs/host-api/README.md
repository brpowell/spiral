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
serve_tls(listener, identity.server_config()?, app, ServeConfig::default(), shutdown).await;
```

## Security

- **TLS 1.3 only.** The host has no certificate authority. Clients trust it by its key.
- **Key pinning.** On first run, `HostIdentity` creates a P-256 key in `identity.key`
  (mode 0600). Every start mints a fresh self-signed certificate from that key; the certificate
  is never stored. Clients pin `spki_sha256()`, the SHA-256 of the key's SubjectPublicKeyInfo.
  The certificate can change; the key can't.
- **Bearer tokens.** Every route, unknown paths included, needs `Authorization: Bearer <token>`.
- **No trust by address.** A request from loopback or the LAN gets nothing without a token. The
  peer's IP is used only to limit how many connections it may open.

## Connection limits

The defaults in `ServeConfig`:

| Limit | Default | Notes |
| --- | --- | --- |
| Open connections | 64 | Over the limit, new connections are closed at once. |
| Open connections per IP | 8 | Stops one device from taking every slot. |
| TLS handshake | 10 s | |
| HTTP/1 request headers | 15 s | |
| Idle connection | 30 s | No request in flight. A response still streaming counts as in flight. |
| HTTP/2 streams per connection | 32 | |
| HTTP/2 ping interval | 30 s | A peer that doesn't answer is disconnected. |
| Drain on shutdown | 10 s | Then every remaining connection is closed. |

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
SPIRAL_DEV_TOKEN=dev-secret cargo run -p spiral-host-api --features dev-host --bin dev-host -- \
  --db /path/to/Library.db
```

| Flag | Default |
| --- | --- |
| `--db` | Required |
| `--spiral-folder` | The database's folder |
| `--cache-dir` | `spiral-dev-host-cache` in the OS temp folder |
| `--identity-dir` | `spiral-dev-host-identity` in the OS temp folder |
| `--addr` | `127.0.0.1:7878` |
| `--token-file` | None. Read instead of `SPIRAL_DEV_TOKEN`. |

- The token comes from `SPIRAL_DEV_TOKEN` or `--token-file`, never a command-line argument,
  because other processes can read those.
- The cache and identity folders can't be inside the Spiral folder.

On start, dev-host prints its pin, `sha256//<base64>`. Pass it to curl with `--pinnedpubkey`.
curl also needs `-k` because the certificate is self-signed; the pin is still checked, and a
wrong pin fails.

```bash
PIN='sha256//<printed pin>'
AUTH="Authorization: Bearer dev-secret"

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
