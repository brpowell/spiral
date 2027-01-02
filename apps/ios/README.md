# Spiral (iOS)

The Spiral app for iPhone. It pairs with a Spiral library host on the LAN (the desktop app, or
`dev-host` from `libs/host-api`), keeps a copy of that library on the phone and lets you browse it:
albums with covers, artists (Discography or Performers), playlists and songs. It works offline
from its copy and catches up whenever it can reach the host. It plays tracks it has downloaded from
the phone and streams the rest from the host.

## Build and test

The app links `SpiralCore`, the Rust in `libs/ffi`, as the local Swift package `libs/ffi/swift`.
Its XCFramework and generated Swift are build output and aren't committed, so build them once
after cloning, and again after changing `libs/ffi`, `libs/sync`, `libs/listening` or
`libs/grouping`:

```bash
libs/ffi/build-xcframework.sh
```

It needs Rust with the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets (the script adds
them) and takes a few minutes the first time. See `libs/ffi/README.md`. Until it has run, Xcode
can't resolve the package.

The visualizer runtime is build output too. Build it after cloning and after changing
`libs/viz-runtime` or `apps/ios/VizRuntime` (it uses the desktop's `node_modules`, so run
`npm ci` in `apps/desktop` first):

```bash
apps/ios/scripts/build-viz-runtime.sh
```

Without it the app builds but draws no visualizer, and `VizStageTests` skip.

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

The simulator reaches the Mac at `127.0.0.1`. dev-host reads `tracks.audio_version`, which the
desktop app adds (migration v12) the first time a build with it opens the library. If dev-host
answers 500 with "no such column: audio_version", add it to the copy:

```bash
sqlite3 /tmp/SpiralCopy/Library.db \
  "ALTER TABLE tracks ADD COLUMN audio_version INTEGER NOT NULL DEFAULT 1"
```
 Copy the `invite:` line dev-host prints, press Paste
in the app, check that both show the same code and answer `y` in the terminal. On a phone, give
dev-host a LAN address (`--addr 0.0.0.0:47481`) and scan or paste its invite.

## Playback

Tracks not downloaded (see Downloads) stream from `GET /v1/tracks/{id}/audio` with range
requests, over the same pinned `HostClient` session as sync (TLS 1.3, the SPKI pin, the bearer token). The player's items use a
`spiral-stream://track/<id>` URL that only the app's `AVAssetResourceLoaderDelegate`
(`Playback/StreamLoader.swift`) understands: it turns each loading request into a ranged GET of at
most 1 MiB. Nothing listens on a socket, and AirPlay gets decoded audio from the phone, never a URL.

The queue (`PlayQueue`) starts from a row, Play or Shuffle in any list; the mini player and Now
Playing show it, and the lock screen gets `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter`.
Audio plays in the background (`UIBackgroundModes` `audio`, the `.playback` category) and pauses
when headphones are unplugged. If the host stops answering, refuses the token or presents another
key, the loader fails every open request, refuses new ones without asking the host, and the
player stops with the reason. Nothing retries on its own: Play tries again once per tap.

## Listening history

The library has one history, kept by the host, with every device's plays in it.

- `Player` times each play (`ListenTimer`), streamed or downloaded alike. Pauses and waits for data
  don't count, and a track nobody heard any of is no play. It ends as finished, skipped (the user
  went to another track) or interrupted. A failure or a pause doesn't end it: playing on continues
  the same play.
- `ListenRecorder` writes it to the replica, and every 15 seconds how far the current one got. If
  the app is killed, the next launch keeps that.
- `ListenSync` sends plays after each track and with every sync, then reads what the host has from
  everyone. Plays made away from the host wait on the phone. Sending twice is harmless.
- Plays not sent yet are in `Application Support/UnsentListens.sqlite`, apart from the library copy
  and backed up, so they outlive forgetting the host or pairing again. They only ever go to the
  library they are from. A damaged one is renamed `.damaged` and a new one started.
- With history off on the computer, the phone records nothing and drops what it hasn't sent.

To try it with dev-host, add `--share-listens`. It writes to the database, so use a copy.

## Downloads

The host keeps each phone's download plan (an auto-download switch, plus per-track pins and
exclusions) and the phone alone reports which files it holds. The replica in Rust decides what to
download, delete and report (`libs/ffi/src/downloads.rs`); `DownloadEngine`
(`Downloads/DownloadEngine.swift`) does the networking and file work and records each step there.
After every sync (launch, foreground, pull to refresh, background app refresh, and when the queue
plays to its end), one pass:

1. Records files that finished (`recordDownload`), then deletes the file each one replaced.
2. Once per launch, deletes files in the downloads folder that `heldFiles()` doesn't list.
3. Records pending removals (`recordRemoval`), then deletes their files.
4. Says hello (`supports_downloads: true`, `free_bytes`, `total_bytes`, `shape`), reports the held set
   (`PUT /v1/devices/self/downloads`: a delta with the set's hash, or the whole set when the host
   answers `inventory_needed`), PATCHes plan edits made here, then GETs the plan with
   `If-None-Match`. The held set goes first, so a switch-off with Keep pins what the phone holds.
5. Cancels downloads no longer wanted and starts the next ones in queue order, at most 3 at once,
   leaving 1 GiB free.

Files download on a background `URLSession` (`Downloads/BackgroundDownloads.swift`), with the
bearer token on each request. Each request's `allowsCellularAccess` and
`allowsExpensiveNetworkAccess` follow "Download over Cellular" (off by default, in user defaults);
Low Data Mode is always respected. Changing the setting cancels the downloads in flight and starts
them again under it.
Its delegate checks the host's key against the pin saved in the Keychain, as `PinningDelegate`
does, and that holds when iOS relaunches the app in the background to deliver the session's
events: the app delegate recreates the session at launch, the pin is read at each challenge, and a
wrong key cancels the task before the token is sent. A finished file is moved to
`Application Support/Downloads/Incoming` with a sidecar naming its track, version and pairing,
since the replica may not be open yet; the engine records it and moves it up a level under a new
`<uuid>.<ext>` name, so a replacement never overwrites the file still playing. The folder is
excluded from backups and is never in Caches. Forget host deletes it.

`Player` plays the held file when the replica holds one and it's on disk, whatever its audio
version, and streams otherwise. A held file missing from disk is recorded with `recordMissing`,
streamed, and downloaded again. A downloaded track starts without waiting for the host, and keeps
playing if the host can't be reached for the tracks after it.

### Controls

`DownloadsModel` (`Downloads/DownloadsModel.swift`) is what the controls read and call. It holds
each track's status from `downloadStatuses()`, reloaded after every catalog change and every
edit, and at most once a second after engine passes that changed something (reloads never
overlap); per-track progress from the session's `didWriteData` (told at most once a percent, in
order with each download's end); the auto switch; the space held files use, from
`heldSummary()`; and whether the engine is paused for space.
Each control edits the plan through the replica, then runs a full engine pass, so the edit is
PATCHed and downloads start at once:

- Download pins the tracks; Remove Download excludes them, with auto-download on or off. Both are
  in a track row's context menu and swipe actions, in an album's or playlist's toolbar menu, and
  in the context menu of album and playlist cells (`Downloads/DownloadControls.swift`).
- A track row shows a small icon: downloaded, waiting, downloading (a ring with its progress),
  out of date or removing; nothing when not downloaded.
- The Computer tab has a Downloads section: the auto-download switch, "Download over Cellular",
  space used, songs waiting, and "Paused: not enough space" when the next file would leave less
  than 1 GiB free. Switching on asks "Download Everything" (songs removed earlier too) or "Not
  Now" (only songs added from now on), with the size and free space. Switching off keeps
  what is downloaded.
- Automatic downloads try a song once, when it's added to the library. One removed here stays off
  until it is downloaded again, or everything is.

Logs are under the `downloads` category:

```bash
xcrun simctl spawn booted log stream --level info \
  --predicate 'subsystem == "com.spiralpowered.music" AND category == "downloads"'
```

## Staying connected

`LiveConnection` (`Host/LiveConnection.swift`) holds the live channel open
(`libs/host-api/README.md` › The live channel), which is what shows this phone as connected on the
computer. It is open while the app is on screen, or playing in the background, and closes cleanly
otherwise: iOS suspends the app then, and a suspended app has no connection.

It pings the host every 10 s and takes one missed pong (5 s) as a dead host. It tries again after
1 s, doubling to 30 s, or at once when the network changes, Bonjour sees the host, or the app comes
to the front. A refused token stops it, and the sync that follows shows the phone as removed.

## Theme

The app is drawn in the paired computer's theme, or Sprig Dark before pairing and whenever the
computer's can't be shown. Phones never get a `.spk`: the hello says the app renders `theme@1` in
any theme font, the computer sends the theme's authored colours and font id in the `appearance`
slot of `GET /v1/customization`, and the Rust `CustomizationCache` (`libs/ffi`) keeps it for the
next launch. Rust checks it and derives every colour with `spiral-appearance`, exactly as the
desktop does; Swift (`Customization/Customization.swift`) only fetches, after each sync and on a
live `customization_changed`, and reports how it went (`PUT /v1/devices/self/customization/status`).
A theme with a colour that isn't hex or a missing token falls back to Sprig Dark, and the report
says why. A font this phone doesn't have is replaced with Rubik; the theme still shows, and the
report says the font was replaced.

`Theme` (`Brand/Brand.swift`) is in the SwiftUI environment (`@Environment(\.theme)`), set once at
the root: the accent tint, the default font and light or dark. The splash and the welcome stay in
Sprig Dark, since the mark and its art are drawn for it. Inter, Rubik, Outfit and M PLUS Rounded 1c
are bundled as the desktop bundles them (woff2, which CoreText reads; OFL licences beside them in
`Brand/Fonts`); the other font ids use iOS's own Helvetica Neue, Verdana, Trebuchet MS, Georgia,
Palatino, SF Mono and SF.

To try themes in the simulator, run dev-host with `--theme <theme.json>` (a copy of one of
`apps/desktop/src-tauri/packs/builtin/themes/*/theme.json`) and edit the file while the app runs.

## Visualizer

Now Playing can show a visualizer in place of the cover: the computer's `visualizer@1` slot when
it works, else the built-in bars. The phone never gets a `.spk`. The computer sends the resolved
layer list and the files it names, which the app fetches by hash (`GET /v1/files/{sha256}`) into
the Rust `CustomizationCache`, which checks each one's hash. `visualizer_layers` (`libs/ffi`) checks
the layers again: known kinds, files the slot carries with the right media type, clamped numbers,
at most 8 layers.

The layers run in the desktop's sandbox (`libs/viz-runtime`): each script layer is a Worker with
its own OffscreenCanvas, under the worker CSP and the runtime's global lockdown. On iOS the page
around it is a locked-down `WKWebView` (`Visualizer/VizStage.swift`):

- Everything loads from `spiral-viz://app/`, served by `VizSchemeHandler` from a fixed table (the
  page, the runtime, its worker) plus the media of the visualizer on show, by hash. GET only, and
  every answer carries a CSP. Pack scripts never come through it: the app reads them from the cache
  and hands them to the runtime as text.
- A content rule list blocks every other URL; the navigation delegate refuses everything after the
  first load; no windows, link previews, persistent storage, camera or microphone.
- One message handler, `vizStatus`, whose messages are parsed strictly and capped.
- The runtime runs in the page's world, not an isolated `WKContentWorld`: WebKit drops a worker's
  CSP header when an isolated world starts the worker. `VizStageTests` show it.

Audio comes from an `MTAudioProcessingTap` on each player item (`Playback/AudioTap.swift`). The tap
sees audio when it's decoded, which is well ahead of when it's heard (about 190 ms on the speaker,
up to minutes over AirPlay), so a Rust `AudioFrameTimeline` keeps analyser frames by item time and
the view draws the one for the player's current time. Where there is none (a new item before its
audio arrives, a seek), `AnalyserFrameHold` decays the last frame through silence as the desktop's
analyser does, with a flat waveform, so a visualizer never gets nothing between tracks.

A visualizer's `artColors` are the cover's swatches, picked by `spiral_appearance` the way the
desktop picks them, once per cover when the player loads it; with no usable cover they are shades
of the theme's accent.

A new track reaches the running layers without starting them again. A layer whose worker fails
restarts after a delay that doubles each time. One that fails three times in a row (only 10 s of
frames on screen clears that) or ten times in all, or that takes the web process down twice within
a minute or four times in all, stops the computer's visualizer until it sends another, and the
status report says why. The page is always reloaded first, so the built-in bars have somewhere to
run. `VizStageTests` run attacks from inside a worker (network, eval, imports, the
message handler) and through the real runtime, each with a positive control.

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

It syncs at launch, on returning to the foreground, on pull to refresh, from Sync Now, during
background app refresh (when iOS grants it) and when the play queue ends, one sync at a time (`SyncEngine`, an actor). Applies and reads run on their own queue, off the main actor.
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
