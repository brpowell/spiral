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

    /// Download bookkeeping as the download engine drives it: pin, download, report, remove.
    func testDownloadBookkeeping() throws {
        let replica = try Replica.open(path: dir.appendingPathComponent("replica.db").path)
        let url = try XCTUnwrap(Bundle.module.url(forResource: "snapshot", withExtension: "json"))
        _ = try replica.applySnapshotJson(json: try Data(contentsOf: url))
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))

        try replica.editDownloadPlan(edit: .pin(trackIds: ["t2"]))
        XCTAssertEqual(try replica.downloadPlan().pinned, ["t2"])
        let queued = try replica.downloadQueue()
        XCTAssertEqual(queued.map(\.trackId), ["t2"])
        XCTAssertEqual(queued.first?.fileSize, 1000)
        XCTAssertNotNil(try replica.pendingPlanPatch())

        let file = HeldFile(trackId: "t2", audioVersion: "1", byteSize: 1000, fileName: "t2.flac")
        XCTAssertNil(try replica.recordDownload(file: file))
        XCTAssertEqual(try replica.heldFile(trackId: "t2"), file)
        XCTAssertTrue(try replica.downloadQueue().isEmpty)

        let report = try replica.nextHeldReport()
        XCTAssertFalse(report.isInventory)
        XCTAssertEqual(
            try replica.heldReportAnsweredJson(sent: report.body, response: Data(#"{"status":"ok"}"#.utf8)),
            .acknowledged
        )

        try replica.editDownloadPlan(edit: .exclude(trackIds: ["t2"]))
        XCTAssertEqual(try replica.pendingRemovals().map(\.reason), [.notWanted])
        XCTAssertEqual(try replica.recordRemoval(trackId: "t2"), "t2.flac")

        XCTAssertThrowsError(
            try replica.recordDownload(
                file: HeldFile(trackId: "t1", audioVersion: "1", byteSize: 5, fileName: "t1.flac")
            )
        ) { error in
            guard case SpiralError.SizeMismatch(_, 1000, 5) = error else {
                return XCTFail("\(error)")
            }
        }
    }

    /// The listening history as the app drives it: record, send, read back.
    func testListens() throws {
        let replica = try Replica.openWithUnsent(
            path: dir.appendingPathComponent("replica.db").path,
            unsentPath: dir.appendingPathComponent("unsent.db").path
        )
        let url = try XCTUnwrap(Bundle.module.url(forResource: "snapshot", withExtension: "json"))
        _ = try replica.applySnapshotJson(json: try Data(contentsOf: url))

        let listen = LocalListen(
            trackId: "t1", startedAtMs: 1_784_505_400_000, endedAtMs: 1_784_505_600_000,
            listenedSeconds: 200, trackDurationSeconds: 200.5
        )
        XCTAssertTrue(try replica.recordListen(listen: listen, end: .finished))
        XCTAssertEqual(try replica.playStats()["t1"]?.playCount, 1)
        let score = try XCTUnwrap(try replica.trackScores(nowMs: 1_784_505_600_000)["t1"])
        XCTAssertEqual(score, 1, accuracy: 1e-9)

        let pending = try XCTUnwrap(try replica.pendingListens())
        XCTAssertFalse(pending.more)
        try replica.listensUploadedJson(sent: pending.body, response: Data(#"{"recording":true}"#.utf8))
        XCTAssertNil(try replica.pendingListens())
        XCTAssertEqual(try replica.listensPlace(), ListensPlace(epoch: nil, after: 0, last: nil))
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
