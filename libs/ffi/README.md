# spiral-ffi

Spiral's shared Rust for thin clients, through [UniFFI](https://mozilla.github.io/uniffi-rs/). The
library is `spiral_core`. It wraps the client side of `spiral-sync` (the `client` feature: the
replica) and `spiral-grouping`, and adds no rules of its own. The API is platform-neutral, so
Android can use it through Kotlin bindings later.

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
  - `tracks()` returns each track with its album key, album-artist key and performer keys.
  - `playlists()` returns each playlist with its track ids in order.
  - `albums()` returns albums with their track ids in album order and the front image.
  - `artists(mode:)` returns artists with their track ids, plus their album keys. Tracks go
    album by album, as on the desktop: by album title (code point order, unknown first), then
    album key so same-titled albums stay apart, then disc, track number and title. Re-sort the
    titles with localized comparison if the UI needs it.

  Display fields are `nil` for the unknown placeholder. Show translated text instead.
  `isUnknown(part:)` tests a key part.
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
the script again after any change to `libs/ffi`, `libs/sync` or `libs/grouping`.

## Tests

```bash
cargo test -p spiral-ffi
```

```bash
cd libs/ffi/swift && xcodebuild test -scheme SpiralCore \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro'
```

The Swift smoke test runs after the script. It opens a replica, applies
`tests/fixtures/snapshot.json` (the same fixture the Rust tests use) and reads groups. Sync CI runs
the Rust tests only; run the smoke test by hand after changing the bindings.

## Versions

`uniffi` is pinned exactly in the workspace `Cargo.toml`. The generated Swift and the Rust
scaffolding must come from the same version. `rusqlite` stays on `spiral-sync`'s 0.32 (bundled),
because two `libsqlite3-sys` versions can't link in one workspace.
