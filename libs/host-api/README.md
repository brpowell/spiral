# spiral-host-api

The HTTP API a Spiral library host serves to its clients.

- `router(HostApi)` builds the API from a `HostLibrary` and an `Authenticator`.
- `SqliteHostLibrary` reads a `Library.db` read-only.
- `HostIdentity::load_or_create(dir)` loads the host's P-256 key from `dir/identity.key`, or
  creates it (0600) on first run. A certificate is minted from it on every load and never stored.
  Clients pin `spki_sha256()`, the SHA-256 of the key's SubjectPublicKeyInfo.
- `serve_tls(listener, identity.server_config()?, router, ServeConfig::default(), shutdown)`
  serves over TLS on a listener the host opened, with the connection limits in `ServeConfig`.
- `serve_connection(io, router)` serves one already-connected stream, such as a USB tunnel.

Every route needs `Authorization: Bearer <token>`.

## Connection limits

TLS 1.3 only. `ServeConfig` defaults: 64 open connections and 8 per peer IP (more are closed at
once, not queued; the address only throttles and never grants trust), 10 s for the TLS
handshake, 15 s to send HTTP/1 request headers, 30 s with no request in flight before a
connection is closed (a streaming response counts as in flight), 32 concurrent HTTP/2 streams
per connection, HTTP/2 pings every 30 s, and 10 s on shutdown for in-flight requests before
every connection is closed. HTTP/2 or HTTP/1.1 is chosen by ALPN.

## Endpoints

`/v1/sync/*` is replication: a client mirrors the catalog from it. Content routes
(`/v1/tracks/…`, `/v1/artwork/…`) serve files to any client.

| Route | Returns |
| --- | --- |
| `GET /v1/sync/state` | Library id and current rev |
| `GET /v1/sync/snapshot` | The whole catalog |
| `GET /v1/sync/changes?library_id=&since=` | Changes since `since`, or a resnapshot |
| `GET /v1/tracks/{id}/audio` | The track's audio file, with range requests (`206`) |
| `GET /v1/artwork/{hash}?max=N` | An image by content hash, the original or resized |

Errors are `{ "error": "..." }` with status 400, 401, 404, 405, 413, 416, 500, 501 or 503. A
library that doesn't serve files answers 501 on the file routes.

Limits, set with `HostApi::with_limits(HostLimits { .. })` (defaults in brackets):

- A request must get its status and headers within `response_timeout` (30 s), or it is 503
  `timed out`. The body isn't timed, so audio and large responses stream as long as needed.
- At most `max_in_flight` (128) authenticated requests are handled at once. A request counts
  until its headers are sent. One more is 503 `busy` with `Retry-After: 1`, never queued.
- At most `max_snapshots` (2) snapshots and `max_audio_streams` (32) audio responses exist at
  once, each counted until its body is sent or dropped. One more is 503 `busy` with
  `Retry-After`.
- A request body over `max_body_bytes` (4 KiB) is 413, checked before auth.
- Auth runs before the in-flight, snapshot and audio limits, so a request without a valid token
  is 401 and never takes a slot.

Audio: a track that is unknown, missing on disk or outside its source's root is the same 404.

Artwork: without `max` you get the original. `max` snaps up to 120, 300, 600 or 1200 (the
longer side in pixels; anything larger is 1200, and `0` or a non-number is 400). Images are
never upscaled: one that already fits comes back as the original. Resized images are JPEG, or
PNG when the source has alpha, and are cached in the `cache_dir` given to `HostApi`, never
under `Artwork/`. Nothing evicts cached files; the host may delete them at any time. Responses carry `ETag: "<hash>-<size>"` (`orig` for originals) and
`Cache-Control: private, max-age=31536000, immutable`, and answer `If-None-Match` with 304. A
malformed hash is 404.

## dev-host

```bash
SPIRAL_DEV_TOKEN=dev-secret cargo run -p spiral-host-api --features dev-host --bin dev-host -- \
  --db /path/to/Library.db
```

Optional flags: `--spiral-folder` (default: the database's folder), `--cache-dir` for resized
artwork (default: `spiral-dev-host-cache` in the OS temp dir), `--identity-dir` for the TLS key
(default: `spiral-dev-host-identity` in the OS temp dir), `--addr` (default: `127.0.0.1:7878`)
and `--token-file`, read instead of `SPIRAL_DEV_TOKEN`. The token is never a command-line
argument. The cache and identity folders are refused inside the Spiral folder. Point it at a
test database or a copy, not your real library.

On start it prints the key's pin, `sha256//<base64>`. The certificate is self-signed, so curl
needs `-k`; `--pinnedpubkey` still checks the key, and a wrong pin fails the connection.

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
