# spiral-ffi

Spiral's shared Rust for thin clients, through [UniFFI](https://mozilla.github.io/uniffi-rs/). The
library is `spiral_core`. It wraps the client side of `spiral-sync` (the `client` feature: the
replica), `spiral-grouping` and `spiral-listening`, and adds no rules of its own. The API is
platform-neutral, so Android can use it through Kotlin bindings later.

## API

- `Replica.open(path)`: the client's replica file. It's safe to call from any thread or Swift task.
  Calls take turns on one connection.
- `cursor()` and `plan(host:)`: what to fetch next (`upToDate`, `fetchChanges(since:)` or
  `snapshot(reason:)`).
- `applySnapshotJson(json:)` and `applyChangesJson(json:)`: the response bodies of
  `/v1/sync/snapshot` and `/v1/sync/changes`, as fetched by the app (networking and pinned TLS stay
  in Swift). Changes return `applied(update:)` or `needsSnapshot(reason:)`. `needsSnapshot` covers
  both a host that says to resnapshot and changes that don't continue the cursor.
- `setObserver(observer:)`: hears each apply that wrote something, after it commits and after the
  replica is unlocked, so the observer may read. Don't apply from inside it.
- Reads, grouped on every call and never stored:
  - `tracks()` returns each track with its album key, album-artist key, performer keys and
    `audioVersion`.
  - `playlists()` returns each playlist with its track ids in order.
  - `albums()` returns albums with their track ids in album order and the front image.
  - `artists(mode:)` returns artists with their track ids, plus their album keys. Tracks go
    album by album, as on the desktop: by album title (code point order, unknown first), then
    album key so same-titled albums stay apart, then disc, track number and title. Re-sort the
    titles with localized comparison if the UI needs it.

  Display fields are `nil` for the unknown placeholder. Show translated text instead.
  `isUnknown(part:)` tests a key part.
- Offline download bookkeeping, on the same `Replica`. Swift downloads and deletes files; Rust
  decides which and keeps the books in the replica file:
  - Plan: `storeDownloadPlanJson(json:)` for `GET /v1/devices/self/downloads/plan`.
    `editDownloadPlan(edit:)` (`pin`, `exclude`, `switchOn`, `switchOff`) counts at once in
    `downloadPlan()` and waits in an outbox; send `pendingPlanPatch()` as the `PATCH` body and hand
    the answer to `planPatchAnsweredJson(throughSeq:json:)`.
  - Files: `downloadQueue()` (pins first, then catalog order), `recordDownload(file:)` (checks the
    catalog size; returns a replaced file to delete), `pendingRemovals()` and
    `recordRemoval(trackId:)` (returns the file to delete), `recordMissing(trackId:)`,
    `heldFiles()` and `heldFile(trackId:)` for playback. Delete files after the call that names
    them, and at launch delete files in the downloads folder that `heldFiles()` doesn't name.
  - Report: send `nextHeldReport()` as the `PUT /v1/devices/self/downloads` body and hand it back
    with the answer to `heldReportAnsweredJson(sent:response:)`. On `inventoryNeeded`, send
    `nextHeldReport()` again: it is now a full inventory.
  - Status for the UI: `downloadStatuses()` maps every track that is downloaded, queued, removing
    or out of date to its status in one read (pending edits included); a track not in the map is
    not downloaded. `groupDownloadStatus(statuses:)` counts an album's or playlist's statuses
    (downloaded, wanted, held, and all/some/none). `switchOnPreview()` gives the track count and
    size "Download Everything" would still download. `heldSummary()`
    counts the held files and their bytes without reading each one.
- The listening history, on the same `Replica`. Open it with
  `openWithUnsent(path:unsentPath:)`: plays the host doesn't have yet live in a file of their own,
  so they outlive a replica that is deleted when the device pairs again.
  - Record: `recordListen(listen:end:)` when a track closes, `checkpointListen(listen:)` while it
    plays, `recoverOpenListen()` once at launch.
  - Send: `pendingListens()` as the `POST /v1/listens` body until it is `nil`, each answer to
    `listensUploadedJson(sent:response:)`. Sending the same plays twice is safe.
  - Read: after the catalog, `GET /v1/listens` from `listensPlace()` to
    `applyListensPageJson(json:)` while it says `more`.
  - `playStats()` gives play counts and last played by track, `trackScores(nowMs:)` popularity.
    Both count unsent plays and are worked out on every call.
- Customization, in its own folder: `CustomizationCache.open(dir:capabilities:)`. Swift fetches;
  Rust checks what arrives and decides what shows.
  - Send `capabilitiesJson(capabilities:)` as the hello's `capabilities`, with the same
    capabilities the cache was opened with.
  - At launch, before connecting, apply `state().slots`: each slot's `payloadJson` and its files'
    `localPath`. A slot not there shows the built-in item.
  - Hand the body of `GET /v1/customization` to `storeResponseJson(json:)`. The device filters it
    again: kinds it doesn't render and files outside their kind's limits are dropped.
  - For each of `state().missing`, call `beginDownload(sha256:)` and stream
    `GET /v1/files/{sha256}` into it with `write(chunk:)`, then `finish()`. Download files whole:
    the host checks the whole file again for every range request. A body past the slot's
    declared size stops at its first extra byte, whatever `Content-Length` said, and a short body
    or a wrong hash is refused (`fileRejected`) and deleted. `cancel()` or dropping it deletes an
    unfinished download.
  - `state().revision` is the latest stored. A live `customization_changed` notice with that
    revision needs no fetch.
  - Files are stored under `files/<sha256>` only; a slot's `path` never reaches the disk. Only
    files the latest response or the slots on show name are kept, 512 MiB in all (`cacheFull`
    past that).
  - `appearance()` is the theme to show, as an `AppTheme`: never read the `appearance` slot's
    `payloadJson` yourself. Rust checks it (it reads as `theme@1`, every colour token is `#rgb`
    or `#rrggbb` and the required ones are there) and derives the whole `ThemePalette` with
    `spiral-appearance`, as the desktop does. Anything else gives `builtinTheme()`, Sprig Dark.
    A font id not in the capabilities is replaced with Rubik, and the theme still shows. Its
    `report` says how the slot went: send it with
    `customizationStatusJson(revision:slots:)` as `PUT /v1/devices/self/customization/status`.
  - `themeFontIds()` lists every font id a theme may name.
- Errors are `SpiralError`. Bad input throws and never panics.

## Building the XCFramework

```bash
libs/ffi/build-xcframework.sh
```

This builds `aarch64-apple-ios` and `aarch64-apple-ios-sim` with the `ffi` profile (LTO), then
generates the Swift sources from the built library with the crate's own `uniffi-bindgen`, so they
always match it. It writes these into the local Swift package at `libs/ffi/swift`, which is
gitignored:

- `SpiralCoreFFI.xcframework`: the static libraries and the C header. It's about 12 MB, 6 MB per
  slice after stripping debug info.
- `Sources/SpiralCore/spiral_core.swift`: the bindings.

Options: `--debug` for a fast unoptimized build, and `--intel-sim` to add `x86_64-apple-ios` to
the simulator slice.

Add `libs/ffi/swift` to an Xcode project as a local package and link the `SpiralCore` product. Run
the script again after any change to `libs/ffi`, `libs/sync`,
`libs/listening` or `libs/grouping`.

## Tests

```bash
cargo test -p spiral-ffi
```

```bash
cd libs/ffi/swift && xcodebuild test -scheme SpiralCore \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro'
```

The Swift smoke test runs after the script. It opens a replica, applies
`tests/fixtures/snapshot.json` (the same fixture the Rust tests use), reads groups and runs the
download bookkeeping once through. Sync CI runs
the Rust tests only; run the smoke test by hand after changing the bindings.

## Versions

`uniffi` is pinned exactly in the workspace `Cargo.toml`. The generated Swift and the Rust
scaffolding must come from the same version. `rusqlite` stays on `spiral-sync`'s 0.32 (bundled),
because two `libsqlite3-sys` versions can't link in one workspace.
