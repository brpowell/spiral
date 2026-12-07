import Foundation
import SpiralCore
import XCTest

/// Proves the XCFramework links and the bindings work end to end: open a replica, apply the
/// snapshot fixture (libs/ffi/tests/fixtures), read groups, hear the update.
final class SmokeTests: XCTestCase {
    private final class Heard: ReplicaObserver, @unchecked Sendable {
        private let lock = NSLock()
        private var updates: [ReplicaUpdate] = []

        func replicaChanged(update: ReplicaUpdate) {
            lock.withLock { updates.append(update) }
        }

        var all: [ReplicaUpdate] { lock.withLock { updates } }
    }

    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testSnapshotReadsBackAsAlbums() throws {
        let replica = try Replica.open(path: dir.appendingPathComponent("replica.db").path)
        XCTAssertNil(try replica.cursor())

        let heard = Heard()
        replica.setObserver(observer: heard)

        let url = try XCTUnwrap(Bundle.module.url(forResource: "snapshot", withExtension: "json"))
        let update = try replica.applySnapshotJson(json: try Data(contentsOf: url))
        XCTAssertEqual(update.cursor, SyncCursor(libraryId: "lib-1", rev: 5))
        XCTAssertTrue(update.replaced)
        XCTAssertEqual(heard.all.count, 1)

        let albums = try replica.albums()
        XCTAssertEqual(albums.count, 3)
        XCTAssertTrue(isUnknown(part: albums[0].artistKey))
        XCTAssertNil(albums[0].title)
        XCTAssertEqual(albums[1].title, "Homogenic")
        XCTAssertEqual(albums[1].trackIds, ["t1", "t2", "t3"])

        let performers = try replica.artists(mode: .performers)
        XCTAssertEqual(performers.compactMap(\.name), ["Björk", "Thom Yorke"])

        XCTAssertEqual(try replica.playlists().first?.trackIds, ["t4", "t1"])
        XCTAssertEqual(
            try replica.plan(host: HostState(libraryId: "lib-1", rev: 6, oldestRev: 0)),
            .fetchChanges(since: 5)
        )
    }

    func testBadBytesThrow() throws {
        let replica = try Replica.open(path: dir.appendingPathComponent("replica.db").path)
        XCTAssertThrowsError(try replica.applySnapshotJson(json: Data("{".utf8))) { error in
            guard case SpiralError.InvalidResponse = error else {
                return XCTFail("\(error)")
            }
        }
    }
}
