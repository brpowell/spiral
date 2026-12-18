import XCTest
@testable import Spiral

private final class FakeSocket: LiveSocket, @unchecked Sendable {
    private let lock = NSLock()
    private var _answers = true
    private var _closed = false
    private let notices = AsyncStream.makeStream(of: HostNotice.self)

    /// Whether pings are answered.
    var answers: Bool {
        get { lock.withLock { _answers } }
        set { lock.withLock { _answers = newValue } }
    }
    /// This end closed it.
    var closed: Bool { lock.withLock { _closed } }

    /// The host closes it.
    func drop() { notices.continuation.finish() }

    /// The host says something.
    func say(_ notice: HostNotice) { notices.continuation.yield(notice) }

    func next() async -> HostNotice? {
        var iterator = notices.stream.makeAsyncIterator()
        return await iterator.next()
    }

    func ping(within timeout: Duration) async -> Bool { answers }

    /// What this end sent.
    var sent: [LiveMessage] { lock.withLock { _sent } }
    private var _sent: [LiveMessage] = []

    func send(_ message: LiveMessage) async {
        lock.withLock { _sent.append(message) }
    }

    func close() async {
        lock.withLock { _closed = true }
        drop()
    }
}

/// A host that opens channels or fails, and a clock that doesn't make the
/// tests wait.
private final class FakeHost: @unchecked Sendable {
    private let lock = NSLock()
    private var _error: TransportError?
    private var _sockets: [FakeSocket] = []
    private var _tries = 0
    private var _waits: [Duration] = []
    private var _pingsAreDue = false
    private var _waitsPass = true

    var error: TransportError? {
        get { lock.withLock { _error } }
        set { lock.withLock { _error = newValue } }
    }
    /// The channels opened, in order.
    var sockets: [FakeSocket] { lock.withLock { _sockets } }
    /// Every try to open one.
    var tries: Int { lock.withLock { _tries } }
    /// The waits between tries.
    var waits: [Duration] { lock.withLock { _waits } }
    /// Whether the ping interval passes at once, or never.
    var pingsAreDue: Bool {
        get { lock.withLock { _pingsAreDue } }
        set { lock.withLock { _pingsAreDue = newValue } }
    }
    /// Whether a wait between tries passes at once, or never.
    var waitsPass: Bool {
        get { lock.withLock { _waitsPass } }
        set { lock.withLock { _waitsPass = newValue } }
    }

    func open() async throws(TransportError) -> any LiveSocket {
        lock.withLock { _tries += 1 }
        if let error { throw error }
        let socket = FakeSocket()
        lock.withLock { _sockets.append(socket) }
        return socket
    }

    func sleep(_ duration: Duration) async throws {
        let passes = lock.withLock {
            if duration == LiveConnection.pingInterval { return _pingsAreDue }
            _waits.append(duration)
            return _waitsPass
        }
        try await Task.sleep(for: passes ? .milliseconds(1) : .seconds(600))
    }
}

@MainActor
final class LiveConnectionTests: XCTestCase {
    private let host = FakeHost()
    private lazy var live = {
        let host = host
        return LiveConnection(
            open: { () async throws(TransportError) in try await host.open() },
            sleep: { try await host.sleep($0) })
    }()

    override func tearDown() async throws {
        await MainActor.run { live.stop() }
    }

    private func until(
        _ what: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool
    ) async {
        for _ in 0..<500 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("never: \(what)", file: file, line: line)
    }

    /// Long enough for anything about to happen to have happened.
    private func settle() async {
        try? await Task.sleep(for: .milliseconds(100))
    }

    func testBackoffDoublesToThirtySeconds() {
        var backoff = Backoff()
        XCTAssertEqual((0..<7).map { _ in backoff.next() }, [1, 2, 4, 8, 16, 30, 30].map(Duration.seconds))
        backoff.reset()
        XCTAssertEqual(backoff.next(), .seconds(1))
    }

    func testConnectsOnlyInTheForeground() async {
        await settle()
        XCTAssertEqual(host.tries, 0)
        live.isForeground = true
        await until("connected") { live.state == .connected }

        var closing: Task<Void, Never>?
        live.onClosing = { closing = $0 }
        live.isForeground = false
        XCTAssertEqual(live.state, .off)
        // The work iOS is asked to wait for ends with a clean close.
        await closing?.value
        XCTAssertTrue(host.sockets[0].closed)
        await settle()
        XCTAssertEqual(host.tries, 1)

        live.isForeground = true
        await until("connected again") { live.state == .connected }
        XCTAssertEqual(host.sockets.count, 2)
    }

    func testPlayingKeepsItInTheBackground() async {
        live.isForeground = true
        live.isPlaying = true
        await until("connected") { live.state == .connected }
        live.isForeground = false
        await settle()
        XCTAssertEqual(live.state, .connected)
        XCTAssertFalse(host.sockets[0].closed)

        live.isPlaying = false
        await until("closed") { host.sockets[0].closed }
        // And back from the lock screen's Play.
        live.isPlaying = true
        await until("connected") { live.state == .connected }
    }

    func testRetriesWithGrowingWaits() async {
        host.error = .unreachable("no")
        live.isForeground = true
        await until("tried") { host.tries >= 7 }
        XCTAssertEqual(Array(host.waits.prefix(6)), [1, 2, 4, 8, 16, 30].map(Duration.seconds))
        host.error = nil
        await until("connected") { live.state == .connected }
    }

    func testWaitsAsLongAsABusyHostAsks() async {
        host.error = .busy(retryAfter: 12)
        host.waitsPass = false
        live.isForeground = true
        await until("waiting") { host.waits == [.seconds(12)] }
    }

    func testReconnectsWhenTheHostCloses() async {
        live.isForeground = true
        await until("connected") { live.state == .connected }
        host.sockets[0].drop()
        await until("connected again") { host.sockets.count == 2 && live.state == .connected }
        XCTAssertEqual(host.waits, [.seconds(1)])
    }

    func testChannelsThatDropAtOnceWaitLongerEachTime() async {
        live.isForeground = true
        for count in 1...3 {
            await until("connected") { host.sockets.count == count && live.state == .connected }
            host.sockets[count - 1].drop()
        }
        await until("waited") { host.waits.count == 3 }
        XCTAssertEqual(host.waits, [1, 2, 4].map(Duration.seconds))
    }

    func testAMissedPongIsADeadHost() async {
        live.isForeground = true
        await until("connected") { live.state == .connected }
        host.sockets[0].drop()
        await until("connected again") { host.sockets.count == 2 && live.state == .connected }
        host.sockets[1].drop()
        host.pingsAreDue = true
        await until("connected with pings") { host.sockets.count == 3 && live.state == .connected }
        await settle()
        XCTAssertEqual(live.state, .connected)

        host.pingsAreDue = false
        let dead = host.sockets[2]
        dead.answers = false
        host.pingsAreDue = true
        live.nudge()
        await until("replaced") { dead.closed && host.sockets.count == 4 }
        // It had been answering, so the waits start over.
        XCTAssertEqual(host.waits, [1, 2, 1].map(Duration.seconds))
    }

    func testANudgeTriesAtOnce() async {
        host.error = .unreachable("no")
        host.waitsPass = false
        live.isForeground = true
        await until("waiting") { host.waits.count == 1 }
        host.error = nil
        live.nudge()
        await until("connected") { live.state == .connected }
        XCTAssertEqual(host.tries, 2)
    }

    func testANudgeChecksAnOpenChannel() async {
        live.isForeground = true
        await until("connected") { live.state == .connected }
        live.nudge()
        await settle()
        XCTAssertEqual(host.tries, 1)
        host.sockets[0].answers = false
        live.nudge()
        await until("replaced") { host.sockets.count == 2 }
    }

    func testARefusedTokenStopsForGood() async {
        var refusals = 0
        live.onRefused = { refusals += 1 }
        host.error = .unauthorized
        live.isForeground = true
        await until("refused") { refusals == 1 }
        live.nudge()
        live.isForeground = false
        live.isForeground = true
        live.isPlaying = true
        await settle()
        XCTAssertEqual(host.tries, 1)
        XCTAssertEqual(live.state, .off)

        // Unless the host is saved anew.
        host.error = nil
        live.resume()
        await until("connected") { live.state == .connected }
    }

    func testTheSubscriptionIsWhatTheHostReads() throws {
        // As in `libs/sync/src/live.rs`.
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(LiveMessage.subscribe)) as? NSDictionary
        XCTAssertEqual(json, ["v": 1, "type": "subscribe", "types": ["plan_changed", "customization_changed"]])
    }

    func testReadsOnlyTheNoticesItKnows() {
        // As in `libs/sync/src/live.rs`.
        XCTAssertEqual(HostNotice(text: #"{"v":1,"type":"plan_changed"}"#), .planChanged)
        XCTAssertEqual(
            HostNotice(text: #"{"v":1,"type":"customization_changed","revision":4}"#), .customizationChanged)
        for text in [#"{"v":2,"type":"plan_changed"}"#, #"{"v":1,"type":"later"}"#, "hi"] {
            XCTAssertNil(HostNotice(text: text), text)
        }
    }

    func testHearsEveryNotice() async {
        var heard = 0
        live.onNotice = { if $0 == .planChanged { heard += 1 } }
        live.isForeground = true
        await until("connected") { live.state == .connected }
        host.sockets[0].say(.planChanged)
        await until("heard") { heard == 1 }
        host.sockets[0].say(.planChanged)
        await until("heard again") { heard == 2 }
        XCTAssertEqual(live.state, .connected)
    }

    func testASyncIsWhatTheHostReads() throws {
        func json(_ message: LiveMessage) throws -> NSDictionary? {
            try JSONSerialization.jsonObject(with: JSONEncoder().encode(message)) as? NSDictionary
        }
        XCTAssertEqual(try json(.sync(percent: 42)), ["v": 1, "type": "sync", "percent": 42])
        XCTAssertEqual(try json(.sync(percent: nil)), ["v": 1, "type": "sync", "percent": NSNull()])
    }

    func testTheHostHearsHowFarASyncIs() async throws {
        live.syncPercent = 10
        live.isForeground = true
        await until("the sync under way") { self.host.sockets.first?.sent == [.sync(percent: 10)] }

        live.syncPercent = 60
        live.syncPercent = 60
        live.syncPercent = nil
        await until("its end") {
            self.host.sockets.first?.sent == [.sync(percent: 10), .sync(percent: 60), .sync(percent: nil)]
        }
    }
}
