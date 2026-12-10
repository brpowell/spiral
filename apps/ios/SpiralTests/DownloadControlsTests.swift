import Foundation
import SpiralCore
import XCTest
@testable import Spiral

/// The download controls: the plan edits each action makes, progress, and
/// the cellular setting.
@MainActor
final class DownloadControlsTests: XCTestCase {
    private var root: URL!
    private var replica: Replica!
    private var defaults: UserDefaults!
    private var kicks: KickLog!

    override func setUp() async throws {
        root = URL.temporaryDirectory.appending(path: "controls-\(UUID().uuidString)")
        replica = try ReplicaFiles(folder: root.appending(path: "Replica")).open(for: "pairing")
        _ = try replica.applySnapshotJson(json: snapshotFixture)
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))
        defaults = UserDefaults(suiteName: "DownloadControlsTests-\(UUID().uuidString)")
        kicks = KickLog()
    }

    override func tearDown() async throws {
        replica = nil
        try? FileManager.default.removeItem(at: root)
    }

    private func model(free: UInt64? = 64 << 30) -> DownloadsModel {
        let kicks = kicks!
        return DownloadsModel(
            replica: replica, settings: DownloadSettings(defaults: defaults), freeSpace: { free },
            engineReloadInterval: .zero
        ) { kicks.append($0) }
    }

    private func hold(_ id: String) throws {
        _ = try replica.recordDownload(
            file: HeldFile(trackId: id, audioVersion: "1", byteSize: 1000, fileName: "\(id).flac"))
    }

    // MARK: Plan edits

    func testDownloadPinsAndStartsAPass() async throws {
        let model = model()
        await model.download(["t1", "t2"])

        let plan = try replica.downloadPlan()
        XCTAssertEqual(Set(plan.pinned), ["t1", "t2"])
        XCTAssertEqual(kicks.all, [.planEdited])
        XCTAssertEqual(model.status("t1"), .queued)
        XCTAssertEqual(model.status("t3"), .notDownloaded)
        XCTAssertNotNil(try replica.pendingPlanPatch(), "the edit waits to be PATCHed")
    }

    func testRemoveDownloadExcludesWithAutoOffAndOn() async throws {
        try hold("t1")
        let model = model()
        await model.download(["t1"])
        await model.removeDownload(["t1"])
        var plan = try replica.downloadPlan()
        XCTAssertEqual(plan.excluded, ["t1"])
        XCTAssertTrue(plan.pinned.isEmpty)
        XCTAssertEqual(model.status("t1"), .removing)

        await model.switchOn(everything: true)
        // Edits are stamped in ms, and a removal in the same one is cleared too.
        try await Task.sleep(for: .milliseconds(2))
        await model.removeDownload(["t1", "t2"])
        plan = try replica.downloadPlan()
        XCTAssertTrue(plan.auto)
        XCTAssertEqual(Set(plan.excluded), ["t1", "t2"])
        XCTAssertEqual(model.status("t3"), .queued)
        XCTAssertEqual(kicks.all, Array(repeating: .planEdited, count: 4))
    }

    func testEmptyActionsEditNothing() async throws {
        let model = model()
        await model.download([])
        await model.removeDownload([])
        XCTAssertNil(try replica.pendingPlanPatch())
        XCTAssertTrue(kicks.all.isEmpty)
    }

    func testSwitchingOnDownloadsEverythingOrOnlyNewSongs() async throws {
        let model = model()
        await model.download(["t2"])
        await model.removeDownload(["t1"])
        await model.switchOn(everything: false)
        XCTAssertTrue(model.auto)
        XCTAssertEqual(model.status("t1"), .notDownloaded)
        XCTAssertEqual(model.status("t2"), .queued, "what was sent still downloads")
        XCTAssertEqual(model.status("t3"), .notDownloaded, "the rest of the library waits")

        await model.switchOn(everything: true)
        XCTAssertTrue(try replica.downloadPlan().excluded.isEmpty)
        XCTAssertEqual(model.status("t1"), .queued)
        XCTAssertEqual(model.status("t3"), .queued)

        // Edits are stamped in ms, and a removal in the same one is cleared too.
        try await Task.sleep(for: .milliseconds(2))
        await model.removeDownload(["t3"])
        XCTAssertEqual(model.status("t3"), .notDownloaded, "a song removed after that stays off")
    }

    func testSwitchingOffKeepsOrRemovesDownloads() async throws {
        try hold("t1")
        let model = model()
        await model.switchOn(everything: true)
        await model.switchOff(keepDownloaded: true)
        var plan = try replica.downloadPlan()
        XCTAssertFalse(plan.auto)
        XCTAssertEqual(plan.pinned, ["t1"], "Keep pins what's held")

        await model.switchOn(everything: true)
        await model.switchOff(keepDownloaded: false)
        plan = try replica.downloadPlan()
        XCTAssertTrue(plan.pinned.isEmpty)
        XCTAssertEqual(model.status("t1"), .removing)
    }

    func testTheSwitchOnPreviewCountsEverythingMissing() async throws {
        try hold("t1")
        let model = model()
        await model.removeDownload(["t5"])
        let preview = await model.switchOnPreview()
        let found = try XCTUnwrap(preview)
        XCTAssertEqual(found.tracks, 4)
        XCTAssertEqual(found.bytes, 4000)
        XCTAssertEqual(model.freeBytes(), 64 << 30)
    }

    func testGroupsOfferTheActionsThatApply() async throws {
        try hold("t1")
        let model = model()
        await model.reload()
        XCTAssertEqual(model.status("t1"), .removing)
        var actions = DownloadActions(model.group(["t1", "t2"]))
        XCTAssertTrue(actions.download)
        XCTAssertTrue(actions.remove, "t1 is still on the phone")

        await model.download(["t1", "t2"])
        let group = model.group(["t1", "t2"])
        XCTAssertEqual(group.coverage, .some)
        actions = DownloadActions(group)
        XCTAssertFalse(actions.download)
        XCTAssertTrue(actions.remove)

        actions = DownloadActions(model.group(["t3"]))
        XCTAssertEqual(actions, DownloadActions(model.group(["t4"])))
        XCTAssertTrue(actions.download)
        XCTAssertFalse(actions.remove)
    }

    func testTheSwipeOffersDownloadUnlessTheTrackIsWanted() {
        XCTAssertEqual(SwipeAction(.notDownloaded), .download)
        XCTAssertEqual(SwipeAction(.removing), .download, "still on the phone, but not wanted")
        XCTAssertEqual(SwipeAction(.queued), .remove)
        XCTAssertEqual(SwipeAction(.outOfDate), .remove)
        XCTAssertEqual(SwipeAction(.downloaded), .remove)
    }

    func testWaitingCountsQueuedTracks() async throws {
        let model = model()
        await model.download(["t1", "t2"])
        XCTAssertEqual(model.waitingCount, 2)
        try hold("t1")
        await model.reload()
        XCTAssertEqual(model.waitingCount, 1)
    }

    func testOverlappingReloadsEachSeeTheLatestState() async throws {
        let model = model()
        async let first: Void = model.reload()
        try hold("t1")
        async let second: Void = model.reload()
        _ = await (first, second)
        XCTAssertEqual(model.heldCount, 1, "the second reload read after the file was held")
    }

    func testSpaceUsedCountsHeldFiles() async throws {
        try hold("t1")
        try hold("t2")
        let model = model()
        await model.reload()
        XCTAssertEqual(model.usedBytes, 2000)
        XCTAssertEqual(model.heldCount, 2)
    }

    func testThePauseComesFromTheEngine() async {
        let model = model()
        await model.engineChanged(.init(pausedForSpace: true))
        XCTAssertTrue(model.pausedForSpace)
        await model.engineChanged(.init(pausedForSpace: false))
        XCTAssertFalse(model.pausedForSpace)
    }

    // MARK: Progress

    func testProgressIsKeptWhileADownloadRuns() async throws {
        let model = model()
        await model.download(["t1", "t2"])
        model.progressed(DownloadProgress(trackId: "t1", written: 250, expected: 1000))
        model.progressed(DownloadProgress(trackId: "t2", written: 10, expected: nil))
        XCTAssertEqual(model.progress["t1"]?.fraction, 0.25)
        XCTAssertNil(model.progress["t2"]?.fraction, "size unknown")

        model.ended("t2")
        XCTAssertNil(model.progress["t2"])

        // Recorded: no longer queued, so no longer in progress.
        try hold("t1")
        await model.reload()
        XCTAssertEqual(model.status("t1"), .downloaded)
        XCTAssertNil(model.progress["t1"])
    }

    func testTheSessionTellsProgressOncePerPercent() throws {
        let downloads = BackgroundDownloads(
            identifier: "test-\(UUID().uuidString)", folder: DownloadFolder(root: root), pin: { nil })
        let told = ProgressLog()
        downloads.onProgress = { told.append($0) }
        let session = URLSession(configuration: .ephemeral)
        let task = session.downloadTask(with: URL(string: "https://127.0.0.1:1/v1/tracks/t1/audio")!)
        task.taskDescription = String(decoding: try JSONEncoder().encode(
            FileDownload(trackId: "t1", audioVersion: "1", replicaId: "pairing")), as: UTF8.self)

        for written: Int64 in [100, 105, 109, 200, 1000] {
            downloads.urlSession(
                session, downloadTask: task, didWriteData: 0, totalBytesWritten: written,
                totalBytesExpectedToWrite: 1000)
        }
        XCTAssertEqual(told.all.map(\.written), [100, 200, 1000])
        XCTAssertEqual(told.all.last?.fraction, 1)
        XCTAssertEqual(told.all.first?.trackId, "t1")
        session.invalidateAndCancel()
    }

    // MARK: Cellular

    func testCellularIsOffByDefaultAndSaved() async {
        XCTAssertFalse(DownloadSettings(defaults: defaults).overCellular)
        let model = model()
        XCTAssertFalse(model.overCellular)

        model.overCellular = true
        XCTAssertTrue(DownloadSettings(defaults: defaults).overCellular)
        XCTAssertTrue(self.model().overCellular, "a new launch reads it back")
        await kicks.waitFor(count: 1)
        XCTAssertEqual(kicks.all, [.cellularChanged])
    }

    func testRequestsCarryTheCellularSetting() {
        let download = FileDownload(trackId: "t1", audioVersion: "1", replicaId: "pairing")
        let base = URL(string: "https://127.0.0.1:1")!
        let wifi = BackgroundDownloads.request(for: download, base: base, token: "tok", overCellular: false)
        XCTAssertFalse(wifi.allowsCellularAccess)
        XCTAssertFalse(wifi.allowsExpensiveNetworkAccess)
        XCTAssertFalse(wifi.allowsConstrainedNetworkAccess)
        XCTAssertEqual(wifi.url?.path(), "/v1/tracks/t1/audio")
        XCTAssertEqual(wifi.value(forHTTPHeaderField: "Authorization"), "Bearer tok")

        let cellular = BackgroundDownloads.request(for: download, base: base, token: "tok", overCellular: true)
        XCTAssertTrue(cellular.allowsCellularAccess)
        XCTAssertTrue(cellular.allowsExpensiveNetworkAccess)
        XCTAssertFalse(cellular.allowsConstrainedNetworkAccess, "Low Data Mode is respected")
    }
}

/// Kicks a model asked for, in order.
final class KickLog: @unchecked Sendable {
    private let lock = NSLock()
    private var kicks: [DownloadsModel.Kick] = []

    func append(_ kick: DownloadsModel.Kick) { lock.withLock { kicks.append(kick) } }
    var all: [DownloadsModel.Kick] { lock.withLock { kicks } }

    /// Waits (up to a second) for kicks made from a task.
    func waitFor(count: Int) async {
        for _ in 0..<100 where all.count < count {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }
}

final class ProgressLog: @unchecked Sendable {
    private let lock = NSLock()
    private var updates: [DownloadProgress] = []

    func append(_ update: DownloadProgress) { lock.withLock { updates.append(update) } }
    var all: [DownloadProgress] { lock.withLock { updates } }
}
