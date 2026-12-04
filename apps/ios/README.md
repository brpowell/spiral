# Spiral (iOS)

A minimal app for checking LAN pairing with the desktop library host (`libs/host-api`) on a real
iPhone. It is not the start of the real iOS app.

It reads a `spiral://pair?` code from the camera or a pasted string. It doesn't handle `spiral://`
links, so a web page or message can't start a pairing. It pins the host's key (SHA-256 of the P-256
SPKI, never system trust), claims the code with `POST /v1/pair`, then shows the check code (made
from its own nonce and the host's, from the claim's answer) while `POST /v1/pair/wait` waits for
the computer, saves the host in the Keychain and checks
`GET /v1/sync/state`. An invite with the saved pin reconnects without pairing again, following
`libs/host-api/README.md` › Reconnecting, then sends the code's secret to
`POST /v1/devices/self/reconnect` so the computer closes its Connect a device dialog. A refused pairing says why, from the 403's `reason`.
Forget host asks the host to remove this phone (`DELETE /v1/devices/self`) before forgetting it
here. Every pairing sends this install's id (a UUID made once and kept in the Keychain, apart from
the host, so forgetting a host keeps it), so a host this phone paired with before replaces that
pairing instead of listing the phone twice. Each connection starts with `PUT /v1/devices/self`
and the name in the name field, so a rename shows on the computer the next time they connect.

## Build and test

Open `Spiral.xcodeproj` in Xcode, or:

```bash
xcodebuild test -project Spiral.xcodeproj -scheme Spiral \
  -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath build
```

Signing uses the Spiral Powered LLC team (`75WH3U3D3U`) with automatic signing. To install on a
device that isn't registered yet, add `-allowProvisioningUpdates -allowProvisioningDeviceRegistration`.

## Pairing with dev-host in the simulator

Run `dev-host --pair` (see `libs/host-api/README.md`) on a LAN address, then paste its invite
into the code field in the simulator.
