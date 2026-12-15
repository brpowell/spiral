import Foundation
import Network
import UIKit

@MainActor
final class PairingModel: ObservableObject {
    enum Phase: Equatable {
        case idle
        case busy(String)
        /// The question, and the check code the computer shows too.
        case waitingForConfirm(String, code: String)
        case succeeded(String)
        case failed(String)
    }

    @Published private(set) var phase = Phase.idle
    @Published private(set) var saved: SavedHost? {
        didSet { if saved != oldValue { onSavedChange?(saved) } }
    }
    /// Hears each change of the saved host: paired, new addresses, forgotten.
    var onSavedChange: ((SavedHost?) -> Void)?
    /// Hears Bonjour find what may be the saved host. A hint only.
    var onHostSeen: (() -> Void)?
    @Published private(set) var log: [String] = []
    @Published var deviceName = UIDevice.current.name

    private let keychain: HostKeychain
    private let identity: InstallIdentity
    private var browser: NWBrowser?

    init(keychain: HostKeychain = HostKeychain(), identity: InstallIdentity = InstallIdentity()) {
        self.keychain = keychain
        self.identity = identity
        saved = keychain.load()
    }

    var isBusy: Bool {
        switch phase {
        case .busy, .waitingForConfirm: true
        default: false
        }
    }

    /// Puts a failure away, so the next scan starts clean.
    func clearFailure() {
        if case .failed = phase { phase = .idle }
    }

    // MARK: Codes

    func handle(code text: String) async {
        guard !isBusy else { return }
        let code: PairingInvite
        do {
            code = try PairingInvite.parse(text)
        } catch {
            fail("That isn't a code this app can use: \(error.localizedDescription).")
            return
        }
        note("Read a pairing invite: \(describe(code.addresses)).")

        if let saved {
            guard let addresses = code.addresses(forSavedPin: saved.addresses.pin) else {
                fail("This code is for a different computer than \(saved.hostName). "
                    + "Forget this host first to pair with another one.")
                return
            }
            await reconnect(to: addresses, saved: saved, secret: code.secret)
            return
        }
        await pair(with: code.addresses, secret: code.secret)
    }

    // MARK: Pairing

    private func pair(with addresses: HostAddresses, secret: Data) async {
        let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            fail("Enter a device name first.")
            return
        }
        let client = HostClient(pin: addresses.pin)
        guard case .reached(let base) = await reach(addresses, client: client, token: nil) else {
            fail(unreachableMessage(addresses, client: client))
            return
        }

        let nonce = PairingCheck.newNonce()
        let response: PairResponse
        do {
            phase = .busy("Asking the computer…")
            let claim = try await client.claim(
                base, secret: secret, deviceName: name, nonce: nonce, installId: identity.id())
            // Only now is there a code: it takes the host's nonce too.
            let code = PairingCheck.code(secret: secret, deviceNonce: nonce, hostNonce: claim.hostNonce)
            phase = .waitingForConfirm(
                "Confirm on your computer: pair \u{201C}\(name)\u{201D}? Approve only if it shows this code.",
                code: code)
            note("Claimed the code at \(base.host() ?? "?"). Waiting for the computer.")
            response = try await client.wait(base, secret: secret, attempt: claim.attempt)
        } catch HostError.pairRefused(let reason) {
            note("Pairing answered 403, reason \(reason).")
            switch reason {
            case .declined:
                fail("The computer declined this device.")
            case .timedOut:
                fail("No one confirmed on the computer within a minute. Scan a new code to try again.")
            case .windowClosed:
                fail("The computer closed Connect a device before this phone was paired. "
                    + "Open it again and scan the new code.")
            case .contested:
                fail(Self.contestedMessage)
            case .unknown:
                fail("The computer didn't approve this phone. Scan a new code to try again.")
            }
            return
        } catch HostError.status(let status, let message) {
            note("Pairing answered \(status) \u{201C}\(message)\u{201D}.")
            switch status {
            case 401:
                fail("This code has expired or was already used. On the computer, open "
                    + "Connect a device again and scan the new code.")
            case 409:
                fail(Self.contestedMessage)
            default:
                fail("The computer answered \(status): \(message).")
            }
            return
        } catch HostError.unreachable(let error) {
            note("Lost the computer while waiting: \(error.localizedDescription)")
            fail("Lost connection to the computer.")
            return
        } catch {
            fail("The computer's answer wasn't readable: \(error.localizedDescription)")
            return
        }

        let host = SavedHost(
            addresses: addresses,
            deviceId: response.deviceId,
            token: response.token,
            hostName: response.hostName,
            libraryId: response.libraryId
        )
        do {
            try keychain.save(host)
        } catch {
            fail("Paired, but couldn't save it in the Keychain: \(error.localizedDescription)")
            return
        }
        saved = host
        note("Paired with \(response.hostName) as device \(response.deviceId). Saved in the Keychain.")
        await checkState(client: client, base: base, token: host.token, verb: "Paired with")
    }

    /// A second device used the code, or this one is already waiting on it.
    static let contestedMessage = "Another device used this code. Decline on your computer if "
        + "it's asking, then scan a new code."

    // MARK: Reconnecting

    /// The rule from `libs/host-api/README.md` › Reconnecting: same pin, so try
    /// the new addresses with the saved token, save them only once one works,
    /// and never pair again. Then show the host the code's secret, so the
    /// computer knows which device scanned its code and can close it.
    private func reconnect(to addresses: HostAddresses, saved: SavedHost, secret: Data) async {
        note("The pin matches \(saved.hostName). Trying the code's addresses with the saved token; "
            + "this doesn't pair again.")
        let client = HostClient(pin: saved.addresses.pin)
        let base: URL
        switch await reach(addresses, client: client, token: saved.token) {
        case .reached(let url):
            base = url
        case .tokenRefused:
            failRemoved()
            return
        case .unreachable:
            fail("Couldn't reach \(saved.hostName) at the code's addresses, so the saved ones are kept. "
                + unreachableHint(client))
            return
        }
        var updated = saved
        updated.addresses = addresses
        do {
            try keychain.save(updated)
            self.saved = updated
            note("Saved the new addresses: \(describe(addresses)).")
        } catch {
            note("Reached the host but couldn't save the new addresses: \(error.localizedDescription)")
        }
        await checkState(client: client, base: base, token: saved.token, verb: "Reconnected to")
        // After the hello, so the computer names this phone by its name now.
        await sayReconnected(client: client, base: base, token: saved.token, secret: secret)
    }

    /// `POST /v1/devices/self/reconnect`: tells the computer this phone
    /// scanned its code, so Connect a device closes. Any answer is fine (410
    /// when the code closed already): the reconnect worked either way, so
    /// it's only noted.
    private func sayReconnected(client: HostClient, base: URL, token: String, secret: Data) async {
        do {
            let status = try await client.reconnect(base, token: token, secret: secret)
            note(status == 204
                ? "POST /v1/devices/self/reconnect: the computer closed its code."
                : "POST /v1/devices/self/reconnect answered \(status).")
        } catch {
            note("Couldn't tell the computer this phone scanned its code: \(error.localizedDescription)")
        }
    }

    func checkConnection() async {
        guard let saved, !isBusy else { return }
        let client = HostClient(pin: saved.addresses.pin)
        let base: URL
        switch await reach(saved.addresses, client: client, token: saved.token) {
        case .reached(let url):
            base = url
        case .tokenRefused:
            failRemoved()
            return
        case .unreachable:
            fail("Couldn't reach \(saved.hostName) at its saved addresses. If the computer changed "
                + "networks, scan its code in Settings › Devices › Connect a device. " + unreachableHint(client))
            return
        }
        await checkState(client: client, base: base, token: saved.token, verb: "Connected to")
    }

    /// Asks the host to remove this phone (`DELETE /v1/devices/self`), then
    /// forgets it here whatever the answer, so a host that can't be reached
    /// never keeps the phone stuck to it.
    func forget() async {
        guard let saved, !isBusy else { return }
        let client = HostClient(pin: saved.addresses.pin)
        var removed = false
        if case .reached(let base) = await reach(saved.addresses, client: client, token: nil) {
            phase = .busy("Removing this phone from \(saved.hostName)…")
            do {
                let status = try await client.unpairSelf(base, token: saved.token)
                note("DELETE /v1/devices/self answered \(status).")
                // 401: the computer had removed it already.
                removed = status == 204 || status == 401
            } catch {
                note("Couldn't remove this phone on the computer: \(error)")
            }
        }
        keychain.delete()
        self.saved = nil
        phase = .idle
        note(removed
            ? "Forgot \(saved.hostName), and it no longer lists this phone."
            : "Forgot the saved host. The computer still lists this phone until it's removed there.")
    }

    // MARK: Helpers

    enum Reach {
        case reached(URL)
        /// The right host (pinned TLS worked), but it refused the saved token.
        case tokenRefused
        case unreachable
    }

    /// The first address, in the code's order, where a pinned handshake works.
    /// With a token, the host must also accept it.
    private func reach(_ addresses: HostAddresses, client: HostClient, token: String?) async -> Reach {
        for host in addresses.hosts {
            let base = HostClient.baseURL(host: host, port: addresses.port)
            phase = .busy("Connecting to \(host)…")
            do {
                let status = try await client.probe(base, token: token)
                if token == nil || status == 200 {
                    note("Reached \(host) (pinned TLS ok).")
                    return .reached(base)
                }
                note("\(host) answered \(status) to the saved token.")
                if status == 401 {
                    return .tokenRefused
                }
            } catch HostError.unreachable(let error) {
                note("\(host): \(error.localizedDescription) (\(error.code.rawValue))")
            } catch {
                note("\(host): \(error.localizedDescription)")
            }
        }
        return .unreachable
    }

    private func checkState(client: HostClient, base: URL, token: String, verb: String) async {
        phase = .busy("Checking the connection…")
        await sayHello(client: client, base: base, token: token)
        do {
            let state = try await client.syncState(base, token: token)
            let name = saved?.hostName ?? "the host"
            note("GET /v1/sync/state: library \(state.libraryId), rev \(state.rev).")
            phase = .succeeded("\(verb) \(name). Library rev \(state.rev).")
        } catch HostError.status(401, _) {
            failRemoved()
        } catch {
            fail("Reached the computer, but the authenticated request failed: \(error)")
        }
    }

    /// Tells the host this phone's name now, on every connection: the phone
    /// owns its name, so a rename here shows on the computer the next time
    /// they connect. Nothing to queue: only the latest name counts. A
    /// failure is only noted; the connection doesn't depend on it.
    private func sayHello(client: HostClient, base: URL, token: String) async {
        let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        do {
            let status = try await client.hello(
                base, token: token, deviceName: name, freeBytes: DownloadFolder.standard.freeBytes())
            note(status == 204
                ? "PUT /v1/devices/self: sent this phone's name, \u{201C}\(name)\u{201D}."
                : "PUT /v1/devices/self answered \(status).")
        } catch {
            note("Couldn't tell the computer this phone's name: \(error.localizedDescription)")
        }
    }

    private func unreachableMessage(_ addresses: HostAddresses, client: HostClient) -> String {
        String(localized: "Couldn't reach the computer at \(addresses.hosts.joined(separator: ", ")).")
            + " " + unreachableHint(client)
    }

    private func unreachableHint(_ client: HostClient) -> String {
        if client.delegate.otherKeys > 0 {
            return String(localized: "Something answered, but with a different key than the code's, so it isn't that computer.")
        }
        return String(localized: "Check that both are on the same Wi-Fi and that Local Network access is on for Spiral in Settings › Privacy & Security.")
    }

    private func describe(_ addresses: HostAddresses) -> String {
        let hosts = addresses.hosts.joined(separator: ", ")
        let mdns = addresses.localName.map { ", \($0)" } ?? ""
        return "\(hosts) port \(addresses.port)\(mdns), pin \(base64url(addresses.pin).prefix(8))…"
    }

    /// The host refused the saved token (sync found out).
    func showRemoved() {
        failRemoved()
    }

    private func failRemoved() {
        fail("The computer no longer accepts this phone. It was probably removed in "
            + "Settings › Devices. Forget this host and pair again.")
    }

    private func fail(_ message: String) {
        phase = .failed(message)
        note(message)
    }

    func note(_ line: String) {
        let time = Date().formatted(date: .omitted, time: .standard)
        log.append("\(time) \(line)")
    }

    // MARK: Bonjour (a hint only)

    /// Browses `_spiral._tcp` and logs what it sees. Nothing here is trusted;
    /// it also brings up the Local Network prompt early.
    func startBrowsing() {
        guard browser == nil else { return }
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: "_spiral._tcp", domain: nil), using: .tcp)
        browser.browseResultsChangedHandler = { [weak self] _, changes in
            Task { @MainActor in
                for change in changes {
                    switch change {
                    case .added(let result), .changed(old: _, new: let result, flags: _):
                        self?.noteBonjour(result)
                    default: break
                    }
                }
            }
        }
        browser.stateUpdateHandler = { [weak self] state in
            if case .failed(let error) = state {
                Task { @MainActor in
                    self?.note("Bonjour browse failed: \(error)")
                    // The next start tries again.
                    self?.browser = nil
                }
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }

    private func noteBonjour(_ result: NWBrowser.Result) {
        guard case .service(let name, _, _, _) = result.endpoint else { return }
        var hint = ""
        var maybeMine = true
        if case .bonjour(let txt) = result.metadata, let ph = txt["ph"] {
            let mine = saved.map { base64url($0.addresses.pin.prefix(8)) == ph } ?? false
            maybeMine = mine
            hint = mine ? " (pin hint matches the saved host)" : " (ph=\(ph))"
        }
        note("Bonjour: \u{201C}\(name)\u{201D}\(hint)")
        if maybeMine { onHostSeen?() }
    }
}
