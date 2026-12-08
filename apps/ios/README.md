# Spiral (iOS)

The Spiral app for iPhone. It pairs with a Spiral library host on the LAN (the desktop app, or
`dev-host` from `libs/host-api`), keeps a copy of that library on the phone and lets you browse it:
albums with covers, artists (Discography or Performers), playlists and songs. It works offline
from its copy and catches up whenever it can reach the host. It streams playback from the host.

## Build and test

The app links `SpiralCore`, the Rust in `libs/ffi`, as the local Swift package `libs/ffi/swift`.
Its XCFramework and generated Swift are build output and aren't committed, so build them once
after cloning, and again after changing `libs/ffi`, `libs/sync` or `libs/grouping`:

```bash
libs/ffi/build-xcframework.sh
```

It needs Rust with the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets (the script adds
them) and takes a few minutes the first time. See `libs/ffi/README.md`. Until it has run, Xcode
can't resolve the package.

Then open `Spiral.xcodeproj` in Xcode, or from `apps/ios`:

```bash
xcodebuild test -project Spiral.xcodeproj -scheme Spiral \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build
```

The app and tests build in Swift 6 language mode. Signing uses the Spiral Powered LLC team
(`75WH3U3D3U`) with automatic signing. To install on a device that isn't registered yet, add
`-allowProvisioningUpdates -allowProvisioningDeviceRegistration`.

## Pairing

The Computer tab (or the first screen, before pairing) reads a `spiral://pair?` code from the
camera, the Paste button or the text field. It doesn't handle `spiral://` links, so a web page or
message can't start a pairing. The app pins the host's key (SHA-256 of the P-256 SPKI, never
system trust), claims the code with `POST /v1/pair`, shows the check code the computer also shows
while `POST /v1/pair/wait` waits for the user there, and saves the host and its token in the
Keychain. A code with the saved pin reconnects instead of pairing again (`libs/host-api/README.md`
› Reconnecting). Forget host removes this phone on the host (`DELETE /v1/devices/self`), then
deletes the saved host, the library copy and cached covers here. Every pairing sends this
install's id, so pairing again replaces the old device on the host instead of adding a second one.

### With dev-host in the simulator

Use a copy of a library, never your real one. On APFS a clone costs nothing:

```bash
cp -c -R ~/Music/Spiral /tmp/SpiralCopy
cargo run -p spiral-host-api --features dev-host --bin dev-host -- \
  --db /tmp/SpiralCopy/Library.db --pair --addr 127.0.0.1:47481
```

The simulator reaches the Mac at `127.0.0.1`. Copy the `invite:` line dev-host prints, press Paste
in the app, check that both show the same code and answer `y` in the terminal. On a phone, give
dev-host a LAN address (`--addr 0.0.0.0:47481`) and scan or paste its invite.

## Playback

Tracks stream from `GET /v1/tracks/{id}/audio` with range requests, over the same pinned
`HostClient` session as sync (TLS 1.3, the SPKI pin, the bearer token). The player's items use a
`spiral-stream://track/<id>` URL that only the app's `AVAssetResourceLoaderDelegate`
(`Playback/StreamLoader.swift`) understands: it turns each loading request into a ranged GET of at
most 1 MiB. Nothing listens on a socket, and AirPlay gets decoded audio from the phone, never a URL.

The queue (`PlayQueue`) starts from a row, Play or Shuffle in any list; the mini player and Now
Playing show it, and the lock screen gets `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`.
Audio plays in the background (`UIBackgroundModes` `audio`, the `.playback` category) and pauses
when headphones are unplugged. If the host stops answering, refuses the token or presents another
key, the loader fails every open request, refuses new ones without asking the host, and the
player stops with the reason. Nothing retries on its own: Play tries again once per tap.

## How sync works

Swift does the networking over the pinned TLS session; the replica in Rust decides what to fetch
and applies the bytes. Swift never decodes the catalog.

1. `GET /v1/sync/state`, then `Replica.plan` says: up to date, fetch changes, or take a snapshot.
2. `GET /v1/sync/changes?library_id=&since=` goes to `applyChangesJson`. If that answers
   `needsSnapshot` (the host compacted its log, or the changes don't continue the replica's rev),
   `GET /v1/sync/snapshot` goes to `applySnapshotJson`. A new pairing, or a host serving another
   library, takes a snapshot too.
3. The replica tells its observer what changed, and the app reloads only those lists. Albums and
   artists are grouped in Rust on each read; the app only sorts them for display.
4. `PUT /v1/devices/self/sync` with the cursor the replica reached, after an apply or an up-to-date
   check, so the computer can show when this phone last synced. A failed acknowledgement doesn't
   fail the sync.

It syncs at launch, on returning to the foreground, on pull to refresh and from Sync Now, one sync
at a time (`SyncEngine`, an actor). Applies and reads run on their own queue, off the main actor.
A host that can't be reached leaves the library as it was; a `Retry-After` (429, or 503 busy) is
waited out before trying again; a 401 or 403 means the host removed this phone, so the app goes
back to pairing and keeps the library until you forget the host.

The library copy is `Application Support/Replica/library.sqlite`, excluded from backups since a
snapshot rebuilds it. Covers come from `GET /v1/artwork/{hash}?max=N` and are saved in
`Application Support/Artwork` (also excluded from backups) by hash and size; they never change, so
they never go stale. After a sync that brought changes, the app downloads every cover and artist
portrait at 300 px in the background, so albums you haven't opened still have art offline. Other sizes are fetched as
cells need them, showing the saved size until they arrive or when the host can't be reached. A
cell that scrolls away cancels its request.
