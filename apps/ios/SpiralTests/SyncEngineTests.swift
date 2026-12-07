import Foundation
import SpiralCore
import XCTest
@testable import Spiral

/// The snapshot the Rust and SpiralCore tests use: library `lib-1` at rev 5,
/// five tracks (t1–t5), one playlist.
let snapshotFixture: Data = {
    let url = URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "../libs/ffi/tests/fixtures/snapshot.json")
    return try! Data(contentsOf: url.standardizedFileURL)
}()

/// `GET /v1/sync/changes` bodies.
enum ChangesBody {
    static func deleteTrack(_ id: String, since: UInt64, rev: UInt64, library: String = "lib-1") -> Data {
        Data("""
            {"type":"changes","library_id":"\(library)","since":\(since),"rev":\(rev),
             "changes":[{"op":"delete","rev":\(rev),"key":{"entity":"track","id":"\(id)"}}]}
            """.utf8)
    }

    static func resnapshot(_ reason: String, rev: UInt64) -> Data {
        Data("""
            {"type":"resnapshot","reason":"\(reason)",
             "host":{"library_id":"lib-1","rev":\(rev),"oldest_rev":\(rev)}}
            """.utf8)
    }
}

/// A host in memory. Each answer can be set, and calls are counted.
actor FakeTransport: SyncTransport {
    var state = HostState(libraryId: "lib-1", rev: 5, oldestRev: 0)
    var stateError: TransportError?
    var snapshotBody = snapshotFixture
    var changesBody = Data()
    /// While set, `snapshot()` waits until `release()`.
    private var gate: CheckedContinuation<Void, Never>?
    private var holdSnapshot = false

    private(set) var stateCalls = 0
    private(set) var snapshotCalls = 0
    private(set) var changesCalls: [(String, UInt64)] = []

    func set(state: HostState) { self.state = state }
    func set(stateError: TransportError?) { self.stateError = stateError }
    func set(changes: Data) { changesBody = changes }
    func hold() { holdSnapshot = true }
    func release() {
        holdSnapshot = false
        gate?.resume()
        gate = nil
    }

    func syncState() async throws(TransportError) -> HostState {
        stateCalls += 1
        if let stateError { throw stateError }
        return state
    }

    func snapshot() async throws(TransportError) -> Data {
        snapshotCalls += 1
        if holdSnapshot { await withCheckedContinuation { gate = $0 } }
        return snapshotBody
    }

    func changes(libraryId: String, since: UInt64) async throws(TransportError) -> Data {
        changesCalls.append((libraryId, since))
        return changesBody
    }
}

final class SyncEngineTests: XCTestCase {
    private var folder: URL!
    private var replica: Replica!

    override func setUpWithError() throws {
        folder = URL.temporaryDirectory.appending(path: "replica-\(UUID().uuidString)")
        replica = try ReplicaFiles(folder: folder).open()
    }

    override func tearDown() {
        replica = nil
        try? FileManager.default.removeItem(at: folder)
    }

    func testTheReplicaFolderIsExcludedFromBackup() throws {
        let values = try folder.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(values.isExcludedFromBackup, true)
    }

    func testANewReplicaTakesASnapshot() async throws {
        let host = FakeTransport()
        let result = try await SyncEngine(replica: replica, transport: host).sync()

        XCTAssertEqual(result, .snapshot(
            reason: .neverSynced, cursor: SyncCursor(libraryId: "lib-1", rev: 5), bytes: snapshotFixture.count))
        let (snapshots, changes) = await (host.snapshotCalls, host.changesCalls.count)
        XCTAssertEqual(snapshots, 1)
        XCTAssertEqual(changes, 0)
        XCTAssertEqual(try replica.tracks().count, 5)
    }

    func testAHostAheadSendsChanges() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()

        await host.set(state: HostState(libraryId: "lib-1", rev: 6, oldestRev: 0))
        await host.set(changes: ChangesBody.deleteTrack("t3", since: 5, rev: 6))
        let result = try await engine.sync()

        XCTAssertEqual(result, .changes(since: 5, cursor: SyncCursor(libraryId: "lib-1", rev: 6)))
        let (snapshots, changes) = await (host.snapshotCalls, host.changesCalls)
        XCTAssertEqual(snapshots, 1, "no second snapshot")
        XCTAssertEqual(changes.map(\.0), ["lib-1"])
        XCTAssertEqual(changes.map(\.1), [5])
        XCTAssertEqual(try replica.tracks().map(\.id).sorted(), ["t1", "t2", "t4", "t5"])
    }

    func testUpToDateFetchesNothing() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()
        let result = try await engine.sync()

        XCTAssertEqual(result, .upToDate)
        let (snapshots, changes) = await (host.snapshotCalls, host.changesCalls.count)
        XCTAssertEqual(snapshots, 1)
        XCTAssertEqual(changes, 0)
    }

    func testAResnapshotAnswerFallsBackToASnapshot() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()

        await host.set(state: HostState(libraryId: "lib-1", rev: 9, oldestRev: 0))
        await host.set(changes: ChangesBody.resnapshot("compacted", rev: 9))
        let result = try await engine.sync()

        guard case .snapshot(.compacted, _, _) = result else { return XCTFail("\(result)") }
        let snapshots = await host.snapshotCalls
        XCTAssertEqual(snapshots, 2)
    }

    func testChangesThatDontContinueTheCursorFallBackToASnapshot() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()

        await host.set(state: HostState(libraryId: "lib-1", rev: 8, oldestRev: 0))
        await host.set(changes: ChangesBody.deleteTrack("t3", since: 7, rev: 8))
        let result = try await engine.sync()

        guard case .snapshot(.cursorMismatch, _, _) = result else { return XCTFail("\(result)") }
        XCTAssertEqual(try replica.tracks().count, 5, "the mismatched changes weren't applied")
    }

    func testAnotherLibraryTakesASnapshot() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()

        await host.set(state: HostState(libraryId: "lib-2", rev: 5, oldestRev: 0))
        let result = try await engine.sync()

        guard case .snapshot(.differentLibrary, _, _) = result else { return XCTFail("\(result)") }
    }

    func testARevokedTokenKeepsTheReplica() async throws {
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()

        await host.set(stateError: .unauthorized)
        do {
            _ = try await engine.sync()
            XCTFail("synced with a revoked token")
        } catch {
            XCTAssertEqual(error, .unauthorized)
        }
        XCTAssertEqual(try replica.cursor(), SyncCursor(libraryId: "lib-1", rev: 5))
        XCTAssertEqual(try replica.tracks().count, 5)
    }

    func testRetryAfterHoldsOffTheNextSync() async throws {
        let host = FakeTransport()
        await host.set(stateError: .busy(retryAfter: 30))
        let engine = SyncEngine(replica: replica, transport: host)

        for _ in 0..<2 {
            do {
                _ = try await engine.sync()
                XCTFail("synced while busy")
            } catch {
                guard case .busy(let seconds) = error else { return XCTFail("\(error)") }
                XCTAssertGreaterThan(seconds, 0)
                XCTAssertLessThanOrEqual(seconds, 31)
            }
        }
        let calls = await host.stateCalls
        XCTAssertEqual(calls, 1, "the second sync didn't ask the host")
    }

    func testOneSyncAtATime() async throws {
        let host = FakeTransport()
        await host.hold()
        let engine = SyncEngine(replica: replica, transport: host)

        async let first = engine.sync()
        // Let the first sync reach the snapshot before the second starts.
        while await host.snapshotCalls == 0 { await Task.yield() }
        async let second = engine.sync()
        try await Task.sleep(for: .milliseconds(50))
        await host.release()

        let (a, b) = try await (first, second)
        XCTAssertEqual(a, b)
        let (states, snapshots) = await (host.stateCalls, host.snapshotCalls)
        XCTAssertEqual(states, 1)
        XCTAssertEqual(snapshots, 1)
    }

    func testTheObserverHearsEachApply() async throws {
        let heard = Heard()
        replica.setObserver(observer: ReplicaRelay { update in heard.append(update) })
        let host = FakeTransport()
        let engine = SyncEngine(replica: replica, transport: host)
        _ = try await engine.sync()
        await host.set(state: HostState(libraryId: "lib-1", rev: 6, oldestRev: 0))
        await host.set(changes: ChangesBody.deleteTrack("t3", since: 5, rev: 6))
        _ = try await engine.sync()

        let updates = heard.updates
        XCTAssertEqual(updates.map(\.replaced), [true, false])
        XCTAssertEqual(updates.last?.entities, [.track])
        XCTAssertEqual(LibraryLists.affected(by: updates[0]), .all)
        XCTAssertEqual(LibraryLists.affected(by: updates[1]), [.tracks, .albums, .artists])
    }
}

private final class Heard: @unchecked Sendable {
    private let lock = NSLock()
    private var _updates: [ReplicaUpdate] = []
    var updates: [ReplicaUpdate] { lock.withLock { _updates } }
    func append(_ update: ReplicaUpdate) { lock.withLock { _updates.append(update) } }
}

final class LibraryListsTests: XCTestCase {
    private func update(_ entities: [SyncEntity], replaced: Bool = false) -> ReplicaUpdate {
        ReplicaUpdate(cursor: SyncCursor(libraryId: "l", rev: 1), entities: entities, replaced: replaced)
    }

    func testEachEntityReloadsOnlyItsLists() {
        XCTAssertEqual(LibraryLists.affected(by: update([.playlist])), .playlists)
        XCTAssertEqual(LibraryLists.affected(by: update([.playlistTrack])), .playlists)
        XCTAssertEqual(LibraryLists.affected(by: update([.trackArtwork])), [.tracks, .albums])
        XCTAssertEqual(LibraryLists.affected(by: update([.trackLyrics, .genreSetting])), [])
        XCTAssertEqual(LibraryLists.affected(by: update([.artistArtwork])), .artists)
        XCTAssertEqual(LibraryLists.affected(by: update([], replaced: true)), .all)
    }
}

final class HostTransportTests: XCTestCase {
    private func response(_ status: Int, _ headers: [String: String] = [:]) -> HTTPURLResponse {
        HTTPURLResponse(url: URL(string: "https://10.0.0.5:1")!, statusCode: status,
                        httpVersion: "HTTP/2", headerFields: headers)!
    }

    private func error(_ status: Int, _ headers: [String: String] = [:], body: String = "") -> TransportError? {
        do {
            _ = try HostTransport.check(response(status, headers), Data(body.utf8))
            return nil
        } catch {
            return error
        }
    }

    func testStatusesMapToErrors() {
        XCTAssertNil(error(200))
        XCTAssertEqual(error(401), .unauthorized)
        XCTAssertEqual(error(403), .unauthorized)
        XCTAssertEqual(error(429, ["Retry-After": "7"]), .busy(retryAfter: 7))
        XCTAssertEqual(error(503, ["Retry-After": "2"]), .busy(retryAfter: 2))
        XCTAssertEqual(error(500, body: #"{"error":"boom"}"#), .status(500, "boom"))
    }

    func testRetryAfterIsKeptSane() {
        XCTAssertEqual(HostTransport.retryAfter(nil), 5)
        XCTAssertEqual(HostTransport.retryAfter("soon"), 5)
        XCTAssertEqual(HostTransport.retryAfter("0"), 1)
        XCTAssertEqual(HostTransport.retryAfter(" 12 "), 12)
        XCTAssertEqual(HostTransport.retryAfter("86400"), 300)
    }
}
