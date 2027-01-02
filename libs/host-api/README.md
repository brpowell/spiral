# spiral-host-api

The HTTP API a Spiral library host serves to its clients, such as the iOS app.

## How the pieces fit

| Item | What it does |
| --- | --- |
| `HostLibrary` | Where the data comes from. `SqliteHostLibrary` reads a `Library.db`, read-only. |
| `Authenticator` | Decides which bearer tokens are valid. `DeviceAuth` accepts paired devices' tokens. |
| `DeviceStore` | The paired devices, in `devices.db`. Add, list, revoke; each device's download plan and held set. |
| `PairingWindow` | The closed-by-default window during which a device may pair. |
| `PairingConfirm` | The host's "Pair <name>?" prompt. |
| `Pairing` | The window, store and prompt, set with `HostApi::with_pairing`. |
| `CustomizationSource` | What the host shows its devices (themes, visualizers), set with `HostApi::with_customization`. The host app implements it; this crate never opens a pack. |
| `router(HostApi)` | Builds the API from a library and an authenticator. |
| `HostLimits` | Per-request limits, set with `HostApi::with_limits`. |
| `HostIdentity` | The host's TLS key and certificate. |
| `serve_tls(...)` | Serves the router over TLS on a listener the host opened. |
| `serve_connection(io, router)` | Serves one stream that is already connected, such as a USB tunnel. |
| `Advertiser` | Announces a running host over Bonjour (feature `bonjour`). A hint only; see Discovery. |

A host wires them together like this:

```rust
let host_dir = app_data.join("host");
let identity = HostIdentity::load_or_create(&host_dir)?;
let devices = Arc::new(DeviceStore::open(&host_dir)?);
let window = Arc::new(PairingWindow::default());
let pairing = Pairing::new(window.clone(), devices.clone(), confirm, "Studio Mac");
let app = router(
    HostApi::new(library, DeviceAuth::new(devices.clone()), cache_dir).with_pairing(pairing),
);
serve_tls(listener, identity.server_config()?, app, ServeConfig::default(), shutdown).await?;

// Later, when the user opens "Connect a device":
let opened = window.open()?;
let invite = PairingInvite {
    hosts,
    port,
    spki_sha256: identity.spki_sha256(),
    local_name: None,
    secret: opened.secret,
};
show_qr_code(&invite.to_uri());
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
- **Bearer tokens.** Every route but `POST /v1/pair` and `POST /v1/pair/wait`, unknown paths
  included, needs `Authorization: Bearer <token>`.
- **Per-device tokens.** Each paired device gets its own 256-bit token. `devices.db` keeps only
  its SHA-256, so a copy of the file can't sign in. It gets the same file checks as
  `identity.key`. A revoke holds from the device's next request.
- **One device store.** A host opens one `DeviceStore` and shares it between the server and its
  UI. A second open of the same file fails with `DeviceStoreError::InUse` (a lock on
  `devices.db.lock`), since two stores would keep separate token indexes.
- **Trusted connections.** A connection is untrusted until a request on it authenticates.
  Untrusted connections get a short life and can be closed to make room for newcomers; trusted
  ones can't, but one device may hold at most 12 of them (`max_trusted_per_device`), so a
  single token can't take every slot. A route that checks a credential of its own, such as
  pairing, marks its connection trusted with the `ConnectionTrust` in the request's extensions.
  A trusted connection whose request then fails auth, such as a revoked device's, loses its
  trust and closes after the 401.
- **No trust by address.** A request from loopback or the LAN gets nothing without a token. The
  peer's IP is used only to limit how many untrusted connections it may open.
- **Files by id or hash only, and never the host's own.** `Library.db` names the files, so a
  crafted one could point a source at `/`. `SqliteHostLibrary` serves track audio only for
  the extensions in `AUDIO_EXTENSIONS`, and nothing inside a folder given to
  `with_private_dirs`. A host passes the folders that hold its state, such as its key's.

## Discovery

With the `bonjour` cargo feature, `Advertiser` announces a running host on the LAN through the
operating system's own mDNS responder. The process never opens UDP 5353 or reads mDNS traffic
itself. The feature is off by default; `dev-host` turns it on.

| Platform | How |
| --- | --- |
| macOS | `DNSServiceRegister` from `dns_sd.h` (libSystem), one registration per interface on a shared connection |
| Windows 10 1809+ | `DnsServiceRegister` / `DnsServiceDeRegister` (dnsapi) |
| Linux and others | Not supported yet: `start` returns `AdvertiseError::Unsupported` and logs it once. The pairing invite carries the addresses, and a fresh invite updates them (see Reconnecting). |

- Service type `_spiral._tcp`, only on interfaces that hold a LAN address a listener serves.
  Never loopback, link-local only interfaces, VPNs or tunnels (`utun`, WireGuard and the like).
  Pairing invites list addresses by the same rule
  (`advertise::lan_addresses`), so they never send a device to a VPN or a tunnel such as
  Xcode's CoreDevice link.
  The interfaces are picked at start; the desktop host restarts the advertiser with the server.
- The instance name is the host's display name, cut to 63 bytes. If the name is taken on the
  LAN, the responder renames it (`Studio Mac (2)`) and logs the new name.
- TXT records, defined in `spiral_sync::discovery`, and nothing else:
  - `v=1`
  - `ph=<pin hint>`: the first 8 bytes of the SPKI SHA-256 (the pin), unpadded base64url.
- `Advertiser::stop` unregisters, so the system responder sends goodbye packets, and returns
  within 1 second. Dropping it
  sends the goodbye without waiting.
- A failure to advertise is never fatal. Log it and serve anyway.

**Discovery is only a hint.** Anyone on the LAN can advertise any name and any TXT records. A
paired client uses an advertisement only to find its host's current address, for example after
a DHCP change, and the pin hint only to pick its host out of several before connecting. It
trusts the host only if the key in the TLS handshake matches the full pin it saved at pairing.

## Pairing

A device pairs by scanning a QR code on the host. The code is a `PairingInvite` (in
`spiral-sync`) as a URI:

```text
spiral://pair?v=1&host=192.168.1.20&host=fd00::20&port=7878&pin=<base64url>&mdns=Studio-Mac.local&secret=<base64url>
```

| Key | Value |
| --- | --- |
| `v` | Protocol version, `1`. Others are refused. |
| `host` | An IP address to try. 1 to 8 of them, IPv6 without brackets. |
| `port` | The TCP port. |
| `pin` | SHA-256 of the host key's SPKI, unpadded base64url. |
| `mdns` | Optional. The host's multicast DNS name, one DNS label plus `.local`. A hint, like `host`. |
| `secret` | The window's one-time secret, 256 bits, unpadded base64url. |

Unknown keys are ignored, so a client older than `mdns` reads an invite that has it.

The client connects trusting only the pin, then pairs in two steps on the same connection:

1. **Claim.** `POST /v1/pair` with
   `{ "secret": "...", "device_name": "...", "nonce": "...", "install_id": "..." }`. `nonce` is the
   device's 32 random bytes, unpadded base64url, new for each attempt. `install_id` is optional:
   an id the device makes once and keeps, 1 to 64 letters, digits, `-` or `_` (a UUID, say). The
   host only compares it, to recognize the device pairing again. With the right secret the host
   asks the user "Pair <name>?" at once, and answers **202** with a `PairClaimResponse`:
   `{ "attempt": "...", "host_nonce": "..." }`, each 32 random bytes the host drew for this claim.
2. **Wait.** The device shows the check code, then sends `POST /v1/pair/wait` with
   `{ "secret": "...", "attempt": "..." }` and waits for the user's answer.

The window is closed by default. `PairingWindow::open()` makes a new secret and opens it for
2 minutes. It closes when it expires, when the host closes it, or once a device claims it with
the right secret, whatever the user then decides. Opening it again replaces the secret. Wrong
secrets never close it: the secret has 256 bits, so a cap would add nothing and would only let
anyone on the LAN switch pairing off.

`POST /v1/pair` (the claim):

| Answer | When |
| --- | --- |
| 202 | Claimed. The body is a `PairClaimResponse`. The host is asking the user. |
| 401 | Anything but a well-formed request with the right secret, in any window state: closed, expired, a wrong secret, a malformed body, a wrong content type, a name with nothing visible, or another method than POST. |
| 403 `contested` | The right secret while another claim with it is being confirmed (see below). |
| 413 | Body over 4 KiB. |

`POST /v1/pair/wait`:

| Answer | When |
| --- | --- |
| 200 | Approved. The body is a `PairResponse`: `device_id`, `token`, `library_id`, `host_name`. |
| 401 | A malformed body, a wrong secret, or the right secret with an unknown attempt once the window has moved on. The same 401 as everywhere else. |
| 403 | The secret was right but the device wasn't paired. The body says why (below). |
| 409 | This attempt already has a request waiting. |
| 413 | Body over 4 KiB. |

The 403 body is a `PairRefused` (in `spiral-sync`):

```json
{ "error": "pairing was not approved", "reason": "declined" }
```

| `reason` | When |
| --- | --- |
| `declined` | The user said no. |
| `timed_out` | The user didn't answer within 60 s, or the wait came after the claim was dropped for never waiting. |
| `window_closed` | The host closed or reopened the window first: Connect a device closed, a new code, or the host stopped. Sent at once, not after the timeout. |
| `contested` | Two requests presented the secret: someone else has the code. Both are refused and the prompt is dropped. |

Clients treat an unknown reason like a refusal with no detail. Only a request with the right
secret gets a 403, so the reason tells nothing to anyone without it.

Without the secret, every request gets the same 401, so a prober can't tell whether the window is
open. Malformed requests don't spend the secret.

- **The secret is the proof.** It is compared in constant time, on both calls, and claims the
  window once. The peer's address never counts.
- **The attempt id ties the wait to its claim.** It is 256 random bits, drawn per claim and good
  only for the window that issued it.
- **The user confirms.** The host's `PairingConfirm` shows "Pair <name>?" from the moment of the
  claim. `clean_device_name`
  drops Unicode Cc, Cf, Zl and Zp characters and ones that render as nothing (Hangul fillers,
  the braille blank, variation selectors), keeps at most 2 combining marks per character, trims
  it and cuts it to 64 grapheme clusters and 256 bytes, between clusters. A name with no visible
  character left is refused.
- **Both screens show a check code.** `pairing_check_code` turns the secret, the device's nonce
  and the host's nonce into 4 digits: the first 4 bytes of
  SHA-256(`"spiral pairing check v2"` ‖ secret ‖ device nonce ‖ host nonce), big-endian, modulo
  10 000, zero-padded. The host shows them with "Pair <name>?" and the device shows them while
  it waits, but only once it has the host's nonce for its own claim: a claim lost on the way
  shows no code. Another device holding the secret sends its own nonce, so its code won't match
  the one on the user's device. It can't copy that device's nonce, which goes only to the pinned
  host inside TLS. Nor can it search offline for a nonce of its own that gives the code it saw on
  the user's screen: the host draws its nonce only after the claim has committed to the device's.
- **A second holder of the secret aborts.** If another request presents the secret while a claim
  is being confirmed (a second claim, a wait for another attempt, or a paired device's
  reconnect), the window closes as `Contested`, the prompt is dropped, and both claimants are
  refused with `contested`. So someone who saw the QR code and claimed first, even under the
  user's own phone's name, never leaves the user approving them: the real phone's claim ends it,
  and the phone says another device used the code. The host's dialog offers a new code.
- **Waits are bounded.** The question runs from the claim for at most the confirm timeout. A
  claim whose wait doesn't arrive within 10 s (`wait_timeout`), or whose wait disconnects, is
  dropped as if the device left: the prompt goes away and the window closes as `DeviceLeft`. An
  answer that comes before the wait is held for it.
- **Names don't repeat.** A device stored under a name another paired device already has (the
  same after NFKC folding, ignoring case) gets the first free number: `iPhone (2)`. Names are
  labels only: a device is known by its id and token.
- **A device pairing again replaces itself.** A pairing with an `install_id` the host already has
  (the device removed the host, perhaps while away from it, and scanned a new code) updates that
  device in place: same id, the name it sends now, a new token, and the old token stops working.
  Its own old name doesn't count as taken, so it isn't numbered against itself. The install id
  proves nothing: the user still approves with the check code. It only keeps the list tidy.
- **Only a 200 stores a device.** The wait stores the device and closes the window as paired in
  one step under the window's lock, after its last await, so a decline, a timeout, a close, a
  contest or a dropped wait leaves no device row behind.
- **A refusal closes the connection.** The secret marks the wait's connection trusted, so it
  outlives the 10 s untrusted limit while the user decides. When the pairing then fails, the
  connection loses that trust and closes once the answer has gone out
  (`Connection: close` on HTTP/1, a graceful GOAWAY on HTTP/2). It holds no token, so it can't
  keep a slot. A connection already trusted by a valid token keeps its trust.
- **Timeouts.** The pairing routes' response timeout is the confirm timeout plus the usual 30 s.
- **No pairing, no route.** Without `HostApi::with_pairing`, `/v1/pair` and `/v1/pair/wait`
  answer 401 like any unknown path.

## Reconnecting

A paired device knows its host only by the addresses it saved, plus Bonjour where that works.
When the host's addresses change (a new DHCP lease, or the laptop on another network), the
device can lose it: on Linux, which doesn't advertise, on networks that filter multicast, or
anywhere Bonjour doesn't reach. Pairing again would work but leaves a second device row.

Instead the device scans a fresh invite (Settings › Devices › Connect a device). The same code
pairs a new device and reconnects a paired one; the device decides by the pin
(`PairingInvite::addresses_for` in `spiral-sync` does the check):

- **Same pin: try, then save; never pair.** If the invite's pin is the one the device saved, it
  tries the invite's addresses and port with its saved pin and token, and ignores the secret.
  It replaces its saved addresses, port and `mdns` hint only after a pinned TLS handshake to
  one of them succeeds, better still an authenticated request with its token. If none works,
  it keeps the old ones and says it couldn't reach the host at the new addresses. It keeps its
  token and device id and never calls `/v1/pair`, so the host lists no second device.
- **Why try first.** The pin is public: any TLS handshake shows the key. Anyone can make an
  invite with the real pin and their own addresses. That breaches no trust, since the pinned
  handshake fails there, but a client that saved the addresses on sight would be stranded.
  Trying first makes such a code a no-op.
- **Trust is unchanged.** The new addresses are hints like the old ones. The device still trusts
  only a TLS key that matches the saved pin.
- **Different pin: another host.** That needs a normal pairing, with the user's approval on
  that host.

Once it has reached the host, the device tells it so: `POST /v1/devices/self/reconnect` with
`{ "secret": "..." }` from the code it scanned and its bearer token. If that code is still open,
the host closes it as `Reconnected`, naming the device (`WindowState::device_id`), and answers 204,
so the host's dialog can close and say which device came back. Otherwise it answers 410: the code
expired, a newer one replaced it, or it is confirming a pairing. The right secret while a pairing
confirms means someone else has the code too, so it contests the window as at `/v1/pair`; the
answer is still 410. Nothing is paired either way, and the device treats any answer as done: the
reconnect already worked. An older device that never sends it leaves the code open
until the dialog closes.

The `mdns` hint is the name the computer's own responder answers to: macOS's Local Hostname,
or on Linux the host name's first label, which avahi-daemon publishes even though Spiral
doesn't register a service there. Windows invites omit it. A device can resolve it when every
saved address fails.

### Networks that isolate devices

Guest networks, hotel and some home "isolation" modes block traffic between clients, and
usually multicast with it. There neither Bonjour, the `mdns` hint nor a fresh invite helps:
the phone can't reach the laptop at any address. The fallback is to put both on a network the
user controls. The simplest is the phone's Personal Hotspot: join it from the laptop, then
scan a fresh invite, since the laptop now has an address on the hotspot's network. The
phone is that network's router, so it should reach the laptop directly. (Not yet checked with
a real phone.)

## Connection limits

The defaults in `ServeConfig`:

| Limit | Default | Notes |
| --- | --- | --- |
| Open connections | 64 | When every slot is trusted, new connections are closed at once. |
| Untrusted connections | 16 | When full, one is closed for the newcomer: the oldest still in its TLS handshake, else the oldest. |
| Untrusted connections per peer | 8 | A peer is one IP address. Over it, the peer's own oldest goes. |
| Trusted connections per device | 12 | Per paired device (token). Its next connection's request gets 503 and the connection closes; other devices are unaffected. |
| TLS handshake | 10 s | |
| Untrusted life | 10 s | From the handshake to the first authenticated request. |
| HTTP/1 request headers | 15 s | |
| Idle connection | 30 s | No request in flight. A response still streaming counts as in flight. |
| Write stall | 30 s | Per response: how long the peer may leave a chunk untaken. HTTP/2 pings don't count. |
| HTTP/2 streams per connection | 8 | |
| HTTP/2 ping interval | 30 s | A peer that doesn't answer is disconnected. |
| Drain | 10 s | How long in-flight requests get once a connection is asked to close. |

A client that stops reading a response for longer than the write-stall limit, such as a paused
audio stream, is disconnected. It reconnects and resumes with a `Range` request. Files go out in
64 KiB chunks, so a client must read at least 64 KiB per write-stall limit.

These limits make a denial of service from the LAN harder, not impossible. A peer without a token
can't hold a slot or push out a client that has authenticated, and one token can't hold more than
its device's share. One that completes TLS handshakes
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
| Audio responses at once | 64 | Each counts until its body is sent or dropped. |
| Request body | 4 KiB | Larger is 413, checked before auth. |
| Download request body | 16 MiB | `PUT /v1/devices/self/downloads` and `PATCH /v1/devices/self/downloads/plan` only (see below). |
| Listens request body | 512 KiB | `POST /v1/listens` only, which takes at most 500 listens. |
| Download requests at once | 2 | The two download routes, across all devices. One more is 503 before its body is read. |
| Name changes | 1 per 10 s per device | `PUT /v1/devices/self` with a new name sooner is 429 with `Retry-After`. |

A request over a count limit gets 503 `busy` with `Retry-After` at once. It is never queued.

A held-set inventory lists every track a device holds: about 75 bytes a track, so some 7.5 MB
for a 100,000-track library. The two download routes that take a body get their own limit for
that (`max_downloads_body_bytes`). The check before auth lets those two paths declare up to it,
but nothing reads a body before auth: without a valid token the answer is 401 and the body is
never read. Inside auth the routes check their limit again, and take one of
`max_downloads_requests` before reading, so at most that many large bodies are in memory at once.

## Endpoints

Sync routes (`/v1/sync/*`) let a client mirror the catalog. Content routes serve files.

| Route | Returns |
| --- | --- |
| `POST /v1/pair` | Claims the pairing window: an attempt id and the host's nonce (see Pairing). No bearer token. |
| `POST /v1/pair/wait` | A device id and token once the user approves (see Pairing). No bearer token. |
| `GET /v1/sync/state` | Library id and current rev |
| `GET /v1/sync/snapshot` | The whole catalog |
| `GET /v1/sync/changes?library_id=&since=` | Changes since `since`, or a resnapshot |
| `GET /v1/tracks/{id}/audio` | The track's audio file. Supports range requests (`206`). |
| `GET /v1/artwork/{hash}?max=N` | An image by content hash, original or resized |
| `PUT /v1/devices/self` | 204: the calling device says its name now (see below) |
| `DELETE /v1/devices/self` | 204: the calling device unpairs itself (see below) |
| `GET /v1/devices/self/live` | A WebSocket: the calling device's live channel (see below) |
| `PUT /v1/devices/self/sync` | 204: the calling device holds the library up to a rev (see below) |
| `GET /v1/devices/self/downloads/plan` | The calling device's download plan, with an `ETag` (see below) |
| `PATCH /v1/devices/self/downloads/plan` | The whole plan, after the device's edits |
| `PUT /v1/devices/self/downloads` | `ok`, or `inventory_needed`: what the calling device holds |
| `GET /v1/listens?epoch=&after=&last=` | A page of the listening history (see below) |
| `POST /v1/listens` | Whether the host records history, after adding the calling device's listens |
| `GET /v1/customization` | What the calling device should show, with an `ETag` (see below) |
| `GET /v1/files/{sha256}` | A file a current customization slot names. Immutable. |
| `PUT /v1/devices/self/customization/status` | 204: how showing its customization went, as the device reports it |

### Saying hello

Each time a device connects, it sends `PUT /v1/devices/self` with `{ "device_name": "..." }` and
its bearer token. The device owns its name, so the host takes it: cleaned and numbered against the
other devices as at pairing, except that a device keeps the number it has while no other device
has that name. A name is state, not an event, so nothing is queued while a device is away: it
sends its name now on every connection, changed or not, and the latest one wins. Unknown keys are
ignored, so later fields don't break an older host. A name with nothing visible in it is 400. A
change tells the host's UI to reload its device list, so a device may change its name only once
every 10 s (`HostLimits::rename_interval`): a change sooner is 429 with `Retry-After` and is
dropped, and the name it sends on its next connection wins. The name it has already is always
204.

The hello may also say `"supports_downloads": true`, `"free_bytes": N` and
`"total_bytes": N` (the size of its storage). The host stores them in `devices.db` whatever happens to the name, 429 included, for its device page. Leaving them out
means no downloads and unknown storage.

It may also say roughly what the device looks like, for the host to draw a generic one:
`"shape": { "kind": "phone", "screen": [1206, 2622], "front": "pill" }`. `kind` is `phone` or
`tablet`, `screen` its width and height in pixels held upright, and `front` one of `pill` (a notch
or island), `punch`, `home_button` or `plain`. It never names the model. Values the host doesn't
know read as `phone` and `plain`; a shape it can't read counts as left out.

And it may say which customization kinds and fonts it renders:
`"capabilities": { "kinds": { "theme": [1], "visualizer": [1] }, "fonts": ["inter", "rubik"] }`.
The host keeps them for `GET /v1/customization`. Leaving them out means the device renders none;
capabilities the host can't read count as left out.

### Reporting a sync

After a sync, a device sends `PUT /v1/devices/self/sync` with the cursor it holds now,
`{ "library_id": "...", "rev": N }`: after storing the changes or snapshot it fetched, or when
`GET /v1/sync/state` showed nothing new. Fetching alone doesn't count, since a download can drop
or fail to apply. The host keeps the time and rev in `devices.db` (`last_synced_at_ms`,
`last_synced_rev`) so its UI can show when each device last synced and how far behind it is. A
cursor for another library, or past the latest rev, is 409 and isn't kept. A new rev is stored at
once; the same rev again refreshes the time at most once a minute. Each stored sync tells the
host's UI to reload its device list (`DeviceStore::subscribe`). Pairing again clears it.

A report of what the device holds (`PUT /v1/devices/self/downloads`) refreshes the time too, at
most once a minute: removing a download, or finishing one, is also a sync.

### The live channel

A device holds `wss://…/v1/devices/self/live` open for as long as it can, and is connected
(`DeviceStore::presence`) meanwhile. It is an HTTP/1.1 upgrade with the usual bearer token.

- The host pings every 8 s. Two pings unanswered, and it drops the device: 16 to 24 s after it
  vanished.
- A close by the device, or a broken connection, drops it at once, unless a request of its is
  still in flight (an audio stream); then, when that ends.
- The host closes with 1008 when the device is revoked or pairs again (the next call answers
  401), and 1001 when it stops.
- Without a channel, a device is connected during a request and for 20 s after (`IDLE_WINDOW`).

Messages are JSON text, `{ "v": 1, "type": ... }` (`libs/sync/src/live.rs`). Either end ignores a
`v` or `type` it doesn't know. They are only notices; data stays on the HTTP routes. A device says
which types it wants with `{ "v": 1, "type": "subscribe", "types": ["plan_changed"] }`. The host
sends `plan_changed` when its device page edits the device's download plan, so the device syncs
at once.

While a device syncs it says how far along it is, `{ "v": 1, "type": "sync", "percent": 42 }`, and
a `null` percent when it's done. The host keeps that for its UI (`DeviceStore::sync_progress`) until
the channel closes.

The host sees for itself which tracks a device is downloading (`DeviceStore::transfers`): those it
asks for whole, since playing a track asks for ranges of it. So this shows even while iOS downloads
with the app suspended.

### Customization

Devices never receive `.spk` packs. The host app resolves what each device shows, slot by slot,
and serves it through a `CustomizationSource`; without one, the routes below are 404.

- `GET /v1/customization` answers `{ "revision": N, "slots": [...] }` (`spiral_sync::CustomizationResponse`)
  for the capabilities in the device's last hello. The host drops slots of kinds the device didn't
  list, and slots whose files are outside their kind's limits (`SlotKind::limits`: media types,
  a size per file by media type, and one per slot). The `ETag` is a hash of the body, so it changes with the revision
  and with the device's capabilities; `If-None-Match` with it is 304.
- `GET /v1/files/{sha256}` serves a file only while a current slot names it, only within its kind's
  limits, and only if its bytes still hash to the name. Anything else, a malformed hash included,
  is 404. The host opens the file once (refusing a symlink at the path's last part; the hash check
  covers the rest), hashes it in chunks, then streams that same handle, so a file replaced after
  the check isn't what's sent. A whole-file response also hashes as it sends and holds back its
  last piece until the hash matches: a file rewritten in place mid-send ends short, never whole
  and wrong. One range per request is honoured (others get the whole file); each range checks the
  whole file again, which is fine because devices download files whole into their cache. Devices
  still hash what they download. The body is `Cache-Control: private, max-age=31536000,
  immutable`. Four are checked or sent at once across all devices; one more is 503.
- The live channel sends `{ "v": 1, "type": "customization_changed", "revision": N }` to a device
  subscribed to `customization_changed` when the revision moves on. A change while it isn't
  subscribed is sent when it subscribes.
- `PUT /v1/devices/self/customization/status` takes `spiral_sync::CustomizationStatus`: per slot,
  `shown`, `fallback` or `failed`, with an optional `detail`. The host keeps the latest in
  `devices.db` for its device page, with details cut to 200 characters and control characters
  dropped. More than 16 slots is 400.

Pairing again clears a device's capabilities and status.

### Offline downloads

The host keeps a download plan per device (`spiral_sync::DownloadPlan`): the auto-download
switch, and pinned or excluded tracks. The device alone says what it holds: the held set, each
track with its audio version. Both live in `devices.db`, keyed by device. A revoke or unpair
deletes them; pairing again with the same install id keeps them, since the device may still hold
the files.

- `GET /v1/devices/self/downloads/plan` answers the plan with a strong `ETag` and
  `Cache-Control: private, no-cache`. `If-None-Match` with the current tag is 304. A device that
  never edited it gets the default: auto off, no overrides.
- `PATCH /v1/devices/self/downloads/plan` takes `{ "edits": [...] }` (`PlanPatch`), applies them
  in order and answers the whole plan with its tag. An edit time ahead of the host's clock is
  clamped to it. Switching off with `"downloaded": "keep"` pins the held set the host has, so a
  device reports what it holds first.
- `PUT /v1/devices/self/downloads` takes a `HeldReport`. A `delta` is applied to the host's copy
  and the result hashed (`HeldSet::hash`): a match answers `{ "status": "ok" }` and is kept; a
  mismatch answers `{ "status": "inventory_needed" }` and changes nothing, and the device sends
  an `inventory`, which replaces the host's copy.

The host's own UI reads and edits plans through `DeviceStore` (`download_plan`, `held_set`,
`edit_download_plan_as_host`, whose edits carry the host's clock now) and hears of changes with
`DeviceStore::subscribe_downloads`. `spiral_sync::download_status` says where one track stands.

### Listening history

The library has one history, kept by the host. Devices send the listens they recorded and read
everyone's back, then work out play counts and scores themselves with `spiral-listening`. Counts
are never sent. Every paired device can read the whole history.

- `POST /v1/listens` takes a `ListenUpload`. A 200 means the device is done with all of them: each
  is stored, was stored before, or never will be (its track is gone, its values make no sense, or
  history is off). Sending again after a lost answer is safe, since the host keeps one of each id.
  The host works out the device from the token. 409 is another library's upload.
- `GET /v1/listens` answers up to 1,000 listens after the device's place, and the place to read on
  from. `last` is the id of the last listen the device was sent. `reset` says to start over: the
  history was cleared, or the library restored, which the host can tell from `last` even once it
  has as many plays as before.
- `recording: false` in either answer means history is off on the host. Devices then record nothing
  and drop what they haven't sent.

Streaming a track adds nothing to the history. The device that plays it says so, as it does for a
downloaded one. A host that doesn't share its history (`SqliteHostLibrary` without
`with_listen_log`) answers 501.

### Unpairing

A device that forgets its host calls `DELETE /v1/devices/self` with its bearer token, so the
host doesn't keep listing it. The host removes the device that token belongs to, and only that
one: there is no id in the request. The token stops working at once, and the connection closes
after the 204. A valid token that names no paired device (a development token, or a host
without pairing) gets 404; no token or a wrong one gets the usual 401. `DeviceStore::subscribe`
tells the host's UI to reload its device list.

### Errors

Errors are JSON, `{ "error": "..." }`, with status 400, 401, 403, 404, 405, 409, 413, 416, 429,
500, 501 or 503.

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
| `--pair` | Off. Lets devices pair (see below). |
| `--advertise` | Off. Advertises over Bonjour while it runs. Needs a LAN `--addr`, such as `0.0.0.0:7878`. |
| `--share-listens` | Off. Devices read the listening history and add to it. It writes to `--db`. |
| `--theme` | None. A theme pack's `theme.json` to show devices in their `appearance` slot (see below). |

- The per-user data folder is `spiral-dev-host` in `~/Library/Application Support` (macOS),
  `$XDG_DATA_HOME` or `~/.local/share` (Linux) or `%LOCALAPPDATA%` (Windows). It is never the
  shared temp folder, where another user could plant a key.
- The token comes from `SPIRAL_DEV_TOKEN` or `--token-file`, never a command-line argument,
  because other processes can read those. It must be at least 22 characters (128 bits). With
  `--pair` it is optional.
- The cache and identity folders can't be inside the Spiral folder.
- With `--theme`, devices get the file's colour tokens and `font-ui` as a `theme@1` slot, as the
  desktop app will send its active theme. dev-host reads the file again when it changes and tells
  subscribed devices (`customization_changed`). It sends the tokens unchecked, so a broken file
  tests a device's fallback.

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

### Pairing with dev-host

With `--pair`, dev-host keeps paired devices in `devices.db` in its identity folder, opens a
pairing window at start-up and prints its invite URI and the curl commands. Each claim is
confirmed on the terminal: `Pair "<name>" (code 1234)? [y/N]`. dev-host gives the wait as long as
the user to arrive, so the two curl steps can be run by hand. Restart dev-host to pair another
device.

Both kinds of token work: a paired device's, and the dev token if one is set. Device tokens are
tried first.

```bash
cargo run -p spiral-host-api --features dev-host --bin dev-host -- --db /path/to/Library.db --pair

# In another terminal, with the secret it printed. Claim, answer y in the first terminal,
# then wait with the attempt id the claim returned.
SECRET='<secret>'
ATTEMPT=$(curl -sk --pinnedpubkey "$PIN" -H 'Content-Type: application/json' \
  -d "{\"secret\":\"$SECRET\",\"device_name\":\"curl\",\"nonce\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}" \
  https://127.0.0.1:7878/v1/pair | sed -E 's/.*"attempt":"([^"]+)".*/\1/')
curl -k --pinnedpubkey "$PIN" -H 'Content-Type: application/json' \
  -d "{\"secret\":\"$SECRET\",\"attempt\":\"$ATTEMPT\"}" \
  https://127.0.0.1:7878/v1/pair/wait

curl -k --pinnedpubkey "$PIN" -H "Authorization: Bearer <token>" \
  https://127.0.0.1:7878/v1/sync/state
```

### Advertising with dev-host

```bash
cargo run -p spiral-host-api --features dev-host --bin dev-host -- \
  --db /path/to/Library.db --addr 0.0.0.0:7878 --advertise

# In another terminal: it appears, then goes away on Ctrl-C.
dns-sd -B _spiral._tcp
dns-sd -L dev-host _spiral._tcp   # shows v=1 ph=<pin hint>
```
