import Foundation
import SpiralCore
import UIKit
import XCTest
@testable import Spiral

/// The app's background download, not SpiralCore's customization one.
typealias FileDownload = Spiral.FileDownload

/// A host in memory for the download engine. Calls are logged in order.
actor FakeDownloadHost: DownloadHost {
    enum Call: Equatable {
        case hello(freeBytes: UInt64?)
        case report(inventory: Bool)
        case patch
        case plan(ifNoneMatch: String?)
        case endpoint
    }

    private(set) var calls: [Call] = []
    private(set) var reports: [Data] = []
    private(set) var patches: [Data] = []
    var plan = Data(#"{"auto":false}"#.utf8)
    var etag = "\"e1\""
    /// Answers to held reports, in order; then `ok`.
    var reportAnswers: [String] = []
    var helloError: TransportError?
    /// While set, `hello` and `reportHeld` wait until `release()`.
    private var holding = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    func hold() { holding = true }
    func release() {
        holding = false
        waiters.forEach { $0.resume() }
        waiters.removeAll()
    }
    private func gate() async {
        if holding { await withCheckedContinuation { waiters.append($0) } }
    }

    func set(plan: Data, etag: String) {
        self.plan = plan
        self.etag = etag
    }
    func set(reportAnswers: [String]) { self.reportAnswers = reportAnswers }
    func set(helloError: TransportError?) { self.helloError = helloError }

    func hello(deviceName: String, freeBytes: UInt64?) async throws(TransportError) {
        calls.append(.hello(freeBytes: freeBytes))
        await gate()
        if let helloError { throw helloError }
    }

    func downloadPlan(ifNoneMatch: String?) async throws(TransportError) -> PlanAnswer? {
        calls.append(.plan(ifNoneMatch: ifNoneMatch))
        return ifNoneMatch == etag ? nil : PlanAnswer(body: plan, etag: etag)
    }

    func patchDownloadPlan(_ body: Data) async throws(TransportError) -> PlanAnswer {
        calls.append(.patch)
        patches.append(body)
        // Pins and exclusions, as the host merges them; the answer is the
        // whole plan, under a new ETag.
        var plan = (try? JSONSerialization.jsonObject(with: plan) as? [String: Any]) ?? [:]
        var tracks = plan["tracks"] as? [String: Any] ?? [:]
        let edits = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["edits"] as? [[String: Any]] ?? []
        for edit in edits {
            let state = edit["op"] as? String == "pin" ? "pinned" : "excluded"
            for id in edit["track_ids"] as? [String] ?? [] {
                tracks[id] = ["state": state, "at_ms": edit["at_ms"] ?? 0]
            }
        }
        plan["tracks"] = tracks
        self.plan = try! JSONSerialization.data(withJSONObject: plan)
        etag = "\"e\(patches.count + 1)\""
        return PlanAnswer(body: self.plan, etag: etag)
    }

    func reportHeld(_ body: Data) async throws(TransportError) -> Data {
        let inventory = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["type"] as? String == "inventory"
        calls.append(.report(inventory: inventory))
        await gate()
        reports.append(body)
        let status = reportAnswers.isEmpty ? "ok" : reportAnswers.removeFirst()
        return Data(#"{"status":"\#(status)"}"#.utf8)
    }

    func downloadEndpoint() async throws(TransportError) -> (base: URL, token: String) {
        calls.append(.endpoint)
        return (URL(string: "https://127.0.0.1:1")!, "token")
    }
}

/// The background session, in memory.
actor FakeDownloader: FileDownloading {
    private(set) var started: [FileDownload] = []
    private(set) var cancelled: Set<String> = []
    var running: [FileDownload] = []

    func set(running: [FileDownload]) { self.running = running }

    func inFlight() async -> [FileDownload] { running }

    func start(_ download: FileDownload, base: URL, token: String) async {
        started.append(download)
        running.append(download)
    }

    func cancel(trackIds: Set<String>) async {
        cancelled.formUnion(trackIds)
        running.removeAll { trackIds.contains($0.trackId) }
    }

    /// The addresses downloads were kept at, when asked.
    private(set) var keptAt: [URL] = []

    func cancel(notAt base: URL) async { keptAt.append(base) }
}

final class DownloadEngineTests: XCTestCase {
    private var root: URL!
    private var replica: Replica!
    private var folder: DownloadFolder!
    private var host: FakeDownloadHost!
    private var downloader: FakeDownloader!
    private var defaults: UserDefaults!
    /// Free space the engines see; changing it changes what a running engine reads.
    private let freeSpace = FreeSpace()
    private var free: UInt64? {
        get { freeSpace.value }
        set { freeSpace.value = newValue }
    }

    override func setUpWithError() throws {
        root = URL.temporaryDirectory.appending(path: "downloads-\(UUID().uuidString)")
        replica = try ReplicaFiles(
            folder: root.appending(path: "Replica"), unsentListens: root.appending(path: "unsent.sqlite")).open(for: "pairing")
        _ = try replica.applySnapshotJson(json: snapshotFixture)
        folder = DownloadFolder(root: root.appending(path: "Downloads"))
        host = FakeDownloadHost()
        downloader = FakeDownloader()
        defaults = UserDefaults(suiteName: "DownloadEngineTests-\(UUID().uuidString)")
    }

    override func tearDown() {
        replica = nil
        try? FileManager.default.removeItem(at: root)
    }

    private func engine(replicaId: String = "pairing") -> DownloadEngine {
        let freeSpace = freeSpace
        return DownloadEngine(
            replica: replica, replicaId: replicaId, host: host, downloader: downloader, folder: folder,
            deviceName: "Test Phone", worker: .shared, etags: ETagStore(defaults: defaults),
            freeBytes: { freeSpace.value })
    }

    /// A finished download of `trackId` waiting in Incoming, as the
    /// background session leaves it.
    @discardableResult
    private func arrive(_ trackId: String, version: String = "1", bytes: Int = 1000, replicaId: String = "pairing") throws -> String {
        let temp = root.appending(path: UUID().uuidString)
        try Data(count: bytes).write(to: temp)
        let name = DownloadFolder.newFileName(extension: "flac")
        try folder.receive(temp, as: .init(trackId: trackId, audioVersion: version, replicaId: replicaId, fileName: name))
        return name
    }

    private func pin(_ ids: [String]) throws {
        try replica.editDownloadPlan(edit: .pin(trackIds: ids))
    }

    // MARK: Plan and reports

    func testAPassSaysHelloReportsThenSyncsThePlan() async throws {
        await engine().run()

        let calls = await host.calls
        XCTAssertEqual(calls, [.hello(freeBytes: 64 << 30), .report(inventory: false), .plan(ifNoneMatch: nil)])
        XCTAssertTrue(try replica.downloadPlan().fromHost)
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty, "nothing is pinned and auto is off")
    }

    func testTheHeldSetIsReportedBeforeThePlanEditsAreSent() async throws {
        try pin(["t1"])
        await engine().run()

        let calls = await host.calls
        let report = try XCTUnwrap(calls.firstIndex(of: .report(inventory: false)))
        let patch = try XCTUnwrap(calls.firstIndex(of: .patch))
        XCTAssertLessThan(report, patch, "a switch-off with Keep pins what the host was last told")
        XCTAssertNil(try replica.pendingPlanPatch(), "the answer acknowledged the edits")
    }

    func testThePlanIsRevalidatedWithItsETag() async throws {
        let engine = engine()
        await engine.run()
        await engine.run()

        let plans = await host.calls.filter { if case .plan = $0 { true } else { false } }
        XCTAssertEqual(plans, [.plan(ifNoneMatch: nil), .plan(ifNoneMatch: "\"e1\"")])
    }

    func testNoETagIsSentUntilTheReplicaHasAPlan() async throws {
        ETagStore(defaults: defaults).save("\"stale\"", for: "pairing")
        await engine().run()

        let calls = await host.calls
        XCTAssertTrue(calls.contains(.plan(ifNoneMatch: nil)))
    }

    func testAnInventoryFollowsWhenTheHostAsks() async throws {
        await host.set(reportAnswers: ["inventory_needed"])
        await engine().run()

        let reports = await host.calls.filter { if case .report = $0 { true } else { false } }
        XCTAssertEqual(reports, [.report(inventory: false), .report(inventory: true)])
    }

    func testABusyHelloStillSyncs() async throws {
        await host.set(helloError: .busy(retryAfter: 5))
        await engine().run()

        let calls = await host.calls
        XCTAssertTrue(calls.contains(.plan(ifNoneMatch: nil)))
    }

    // MARK: Downloads

    func testPinnedTracksAllStartInOrder() async throws {
        try pin(["t1", "t2", "t3", "t4", "t5"])
        await engine().run()

        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t1", "t2", "t3", "t4", "t5"])
        XCTAssertEqual(Set(started.map(\.audioVersion)), ["1"])
        XCTAssertEqual(Set(started.map(\.replicaId)), ["pairing"])
    }

    func testDownloadsInFlightAreNotStartedAgain() async throws {
        try pin(["t1", "t2", "t3", "t4"])
        await downloader.set(running: [
            FileDownload(trackId: "t1", audioVersion: "1", replicaId: "pairing"),
            FileDownload(trackId: "t2", audioVersion: "1", replicaId: "pairing"),
        ])
        await engine().run()

        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t3", "t4"], "those in flight aren't started again")
    }

    func testDownloadsInFlightKeepTheirSpace() async throws {
        // Room for three of 1000 bytes, two of them in flight.
        free = DownloadEngine.reserveBytes + 3500
        try pin(["t1", "t2", "t3", "t4"])
        await downloader.set(running: [
            FileDownload(trackId: "t1", audioVersion: "1", replicaId: "pairing"),
            FileDownload(trackId: "t2", audioVersion: "1", replicaId: "pairing"),
        ])
        let engine = engine()
        await engine.run()

        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t3"])
        let paused = await engine.pausedForSpace
        XCTAssertFalse(paused, "some are downloading")
    }

    func testAFullPassDropsDownloadsFromAnOldAddress() async throws {
        try pin(["t1"])
        await downloader.set(running: [FileDownload(trackId: "t1", audioVersion: "1", replicaId: "pairing")])
        let engine = engine()
        await engine.run(.files)
        var keptAt = await downloader.keptAt
        XCTAssertTrue(keptAt.isEmpty)
        await engine.run(.full)
        keptAt = await downloader.keptAt
        XCTAssertEqual(keptAt.count, 1)
    }

    func testDownloadsNoLongerWantedAreCancelled() async throws {
        try pin(["t1"])
        await downloader.set(running: [
            FileDownload(trackId: "t4", audioVersion: "1", replicaId: "pairing"),
            FileDownload(trackId: "t1", audioVersion: "1", replicaId: "old pairing"),
        ])
        await engine().run()

        let (cancelled, started) = await (downloader.cancelled, downloader.started)
        XCTAssertEqual(cancelled, ["t4", "t1"])
        XCTAssertEqual(started.map(\.trackId), ["t1"])
    }

    func testAFailedTrackWaitsBeforeTryingAgain() async throws {
        try pin(["t1", "t2"])
        let engine = engine()
        await engine.failed(trackId: "t1", cancelled: false)
        await engine.failed(trackId: "t2", cancelled: true)
        await engine.run()

        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t2"], "a cancelled download isn't a failure")
    }

    func testFailuresInARowPauseAllDownloads() async throws {
        try pin(["t1", "t2", "t3", "t4", "t5"])
        let engine = engine()
        for id in ["t1", "t2", "t3"] { await engine.failed(trackId: id, cancelled: false) }
        await engine.run(.files)
        var started = await downloader.started
        XCTAssertTrue(started.isEmpty, "the host failed 3 in a row: t4 and t5 wait too")

        // Any success lifts it.
        try arrive("t4")
        await engine.run(.files)
        started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t5"])
    }

    func testBackoffDoublesToAnHour() {
        XCTAssertEqual(DownloadEngine.backoffSeconds(1), 60)
        XCTAssertEqual(DownloadEngine.backoffSeconds(2), 120)
        XCTAssertEqual(DownloadEngine.backoffSeconds(20), 3600)
    }

    func testDownloadsWaitForFreeSpace() async throws {
        free = DownloadEngine.reserveBytes + 1500
        try pin(["t1", "t2"])
        await engine().run()

        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t1"], "t2 would eat into the reserve")
    }

    func testTheEngineSaysWhenItIsPausedForSpace() async throws {
        free = DownloadEngine.reserveBytes + 500
        try pin(["t1"])
        let engine = engine()
        let states = StateLog()
        await engine.observe { states.append($0) }
        await engine.run()

        var paused = await engine.pausedForSpace
        XCTAssertTrue(paused)
        XCTAssertEqual(states.all.last, DownloadEngine.State(pausedForSpace: true))
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty)

        // Room again: the same engine's next pass starts it and the pause ends.
        free = 64 << 30
        await engine.run(.files)
        paused = await engine.pausedForSpace
        XCTAssertFalse(paused)
        XCTAssertEqual(states.all.last, DownloadEngine.State(pausedForSpace: false, downloading: true))
        let startedNow = await downloader.started
        XCTAssertEqual(startedNow.map(\.trackId), ["t1"])
    }

    func testANewPassClearsThePauseWhenNothingIsQueued() async throws {
        free = DownloadEngine.reserveBytes + 500
        try pin(["t1"])
        let engine = engine()
        await engine.run()
        var paused = await engine.pausedForSpace
        XCTAssertTrue(paused)

        try replica.editDownloadPlan(edit: .exclude(trackIds: ["t1"]))
        await engine.run(.files)
        paused = await engine.pausedForSpace
        XCTAssertFalse(paused)
    }

    func testAPassThatStartsNothingStillRecomputesThePause() async throws {
        free = DownloadEngine.reserveBytes + 500
        try pin(["t1"])
        let engine = engine()
        await engine.run()
        var paused = await engine.pausedForSpace
        XCTAssertTrue(paused)

        // Offline, only recording: the pause still follows the free space.
        free = 64 << 30
        await engine.run(.record)
        paused = await engine.pausedForSpace
        XCTAssertFalse(paused)
    }

    func testOnlyPassesThatChangeSomethingAreTold() async throws {
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))
        let engine = engine()
        let states = StateLog()
        await engine.observe { states.append($0) }
        await engine.run(.files)
        let told = states.all.count
        await engine.run(.files)
        await engine.run(.files)
        XCTAssertEqual(states.all.count, told, "nothing changed")

        try arrive("t1")
        try pin(["t1"])
        await engine.run(.files)
        XCTAssertEqual(states.all.count, told + 1, "a file was recorded")
    }

    func testAFileEventRunsNoPlanSync() async throws {
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))
        try pin(["t1", "t2"])
        try arrive("t1")
        await engine().run(.files)

        let calls = await host.calls
        XCTAssertEqual(calls, [.report(inventory: false), .endpoint], "a report, as t1 was recorded, then t2 starts")
        let started = await downloader.started
        XCTAssertEqual(started.map(\.trackId), ["t2"])
    }

    func testARecordPassUsesNoNetwork() async throws {
        try arrive("t1")
        await engine().run(.record)

        let calls = await host.calls
        XCTAssertTrue(calls.isEmpty)
        XCTAssertNotNil(try replica.heldFile(trackId: "t1"))
    }

    func testABackgroundLaunchRecordsFilesWithoutWaitingForTheHost() async throws {
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))
        try pin(["t1"])
        try arrive("t1")
        await host.hold()
        let engine = engine()
        let started = ContinuousClock.now
        await engine.run(.files, waitingAtMost: 0.2)

        XCTAssertLessThan(ContinuousClock.now - started, .seconds(2))
        XCTAssertNotNil(try replica.heldFile(trackId: "t1"), "recorded before the report")
        await host.release()
        await engine.close()
    }

    // MARK: One pass at a time

    func testEveryRunGetsAPassThatStartedAfterIt() async throws {
        let engine = engine()
        let ran = await withTaskGroup(of: Bool.self) { group in
            for i in 0..<200 {
                group.addTask(priority: i % 2 == 0 ? .high : .low) {
                    await engine.run(i % 3 == 0 ? .files : .record)
                }
            }
            var all: [Bool] = []
            for await result in group { all.append(result) }
            return all
        }
        XCTAssertEqual(ran.count, 200)
        XCTAssertTrue(ran.allSatisfy { $0 }, "a call returned without a pass after it")
    }

    func testARunDuringAPassGetsAnotherPass() async throws {
        await host.hold()
        let engine = engine()
        let first = Task { await engine.run() }
        while await host.calls.isEmpty { await Task.yield() }
        let second = Task { await engine.run(.record) }
        while await engine.passes.count < 1 { await Task.yield() }
        await host.release()
        let (a, b) = await (first.value, second.value)

        XCTAssertTrue(a)
        XCTAssertTrue(b)
        let passes = await engine.passes
        XCTAssertEqual(passes, [.full, .record])
    }

    func testClosingStopsThePassUnderWayBeforeReturning() async throws {
        try pin(["t1"])
        await host.hold()
        let engine = engine()
        let running = Task { await engine.run() }
        while await host.calls.isEmpty { await Task.yield() }

        let closing = Task { await engine.close() }
        // The pass is waiting on the host: close can't return until it stops.
        try await Task.sleep(for: .milliseconds(50))
        await host.release()
        await closing.value
        // What the app does next on Forget host.
        folder.delete()
        _ = await running.value

        let ranAgain = await engine.run()
        XCTAssertFalse(ranAgain, "a closed engine runs nothing")
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.root.path(percentEncoded: false)))
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty, "nothing started after close")
    }

    func testANewPairingsDownloadsWaitForTheOldOnesToBeDeleted() async throws {
        let deleted = Flag()
        let cleanup = Task<Void, Never> {
            try? await Task.sleep(for: .milliseconds(100))
            await deleted.set()
        }
        let engine = DownloadEngine(
            replica: replica, replicaId: "pairing", host: host, downloader: downloader, folder: folder,
            deviceName: "Test Phone", worker: .shared, etags: ETagStore(defaults: defaults),
            freeBytes: { 64 << 30 }, after: cleanup)
        await engine.run()

        let wasDeleted = await deleted.value
        XCTAssertTrue(wasDeleted, "the pass waited for the old pairing's cleanup")
    }

    // MARK: Files

    func testAFinishedFileIsMovedRecordedAndReported() async throws {
        try pin(["t1"])
        let name = try arrive("t1")
        await engine().run()

        let held = try XCTUnwrap(try replica.heldFile(trackId: "t1"))
        XCTAssertEqual(held.fileName, name)
        XCTAssertEqual(held.byteSize, 1000)
        XCTAssertTrue(folder.exists(name))
        XCTAssertTrue(folder.arrivals().isEmpty)
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty, "t1 is held")
        let reports = await host.reports
        let report = try XCTUnwrap(reports.first)
        XCTAssertTrue(String(decoding: report, as: UTF8.self).contains("t1"))
    }

    func testAFileOfTheWrongSizeIsDeleted() async throws {
        try pin(["t1"])
        let name = try arrive("t1", bytes: 10)
        await engine().run()

        XCTAssertNil(try replica.heldFile(trackId: "t1"))
        XCTAssertFalse(folder.exists(name))
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty, "a bad file waits before t1 is tried again")
    }

    func testAnotherPairingsFileIsDeleted() async throws {
        let name = try arrive("t1", replicaId: "old pairing")
        await engine().run()

        XCTAssertNil(try replica.heldFile(trackId: "t1"))
        XCTAssertFalse(folder.exists(name))
        XCTAssertTrue(folder.arrivals().isEmpty)
    }

    func testAReplacementDeletesTheOldFileOnlyOnceRecorded() async throws {
        try pin(["t1"])
        // Held at an older audio version: the queue asks for the new one.
        let old = HeldFile(trackId: "t1", audioVersion: "0", byteSize: 900, fileName: "old.flac")
        try folder.prepare()
        try Data(count: 900).write(to: folder.file("old.flac"))
        _ = try replica.recordDownload(file: old)
        XCTAssertEqual(try replica.downloadQueue().first?.replaces, old)

        let name = try arrive("t1", version: "1")
        await engine().run()

        XCTAssertEqual(try replica.heldFile(trackId: "t1")?.fileName, name)
        XCTAssertTrue(folder.exists(name))
        XCTAssertFalse(folder.exists("old.flac"))
    }

    func testStrayFilesAreRemovedOnTheFirstPass() async throws {
        try folder.prepare()
        try Data(count: 3).write(to: folder.file("stray.flac"))
        try Data(count: 1000).write(to: folder.file("kept.flac"))
        try pin(["t2"])
        _ = try replica.recordDownload(
            file: HeldFile(trackId: "t2", audioVersion: "1", byteSize: 1000, fileName: "kept.flac"))
        await engine().run()

        XCTAssertFalse(folder.exists("stray.flac"))
        XCTAssertTrue(folder.exists("kept.flac"))
    }

    func testUnwantedFilesAreRemovedOnceTheHostSendsAPlan() async throws {
        try folder.prepare()
        try Data(count: 1000).write(to: folder.file("t2.flac"))
        _ = try replica.recordDownload(
            file: HeldFile(trackId: "t2", audioVersion: "1", byteSize: 1000, fileName: "t2.flac"))
        await host.set(helloError: .unreachable("offline"))
        let engine = engine()
        await engine.run()
        XCTAssertTrue(folder.exists("t2.flac"), "no plan from the host yet")

        await host.set(helloError: nil)
        await engine.run()
        XCTAssertFalse(folder.exists("t2.flac"), "the host's plan doesn't want t2")
        XCTAssertNil(try replica.heldFile(trackId: "t2"))
    }

    func testOfflineStillRecordsFinishedFiles() async throws {
        try pin(["t1", "t2"])
        try arrive("t1")
        await host.set(helloError: .unreachable("offline"))
        await engine().run()

        XCTAssertNotNil(try replica.heldFile(trackId: "t1"))
        let started = await downloader.started
        XCTAssertTrue(started.isEmpty, "nothing starts without the host")
    }

    func testTheFolderIsExcludedFromBackup() async throws {
        await engine().run()
        let values = try folder.root.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(values.isExcludedFromBackup, true)
    }

    // MARK: Playback lookup

    func testPlaybackFindsAHeldFile() throws {
        try folder.prepare()
        try Data(count: 1000).write(to: folder.file("t1.flac"))
        _ = try replica.recordDownload(
            file: HeldFile(trackId: "t1", audioVersion: "1", byteSize: 1000, fileName: "t1.flac"))
        let files = HeldFiles(replica: replica, folder: folder)

        XCTAssertEqual(files.lookup("t1"), .file(folder.file("t1.flac")))
        XCTAssertEqual(files.lookup("t2"), .notHeld)
    }

    func testAMissingFileIsRecordedAndQueuedAgain() throws {
        try replica.storeDownloadPlanJson(json: Data(#"{"auto":false}"#.utf8))
        try pin(["t1"])
        _ = try replica.recordDownload(
            file: HeldFile(trackId: "t1", audioVersion: "1", byteSize: 1000, fileName: "gone.flac"))
        let files = HeldFiles(replica: replica, folder: folder)

        XCTAssertEqual(files.lookup("t1"), .missing)
        XCTAssertNil(try replica.heldFile(trackId: "t1"))
        XCTAssertEqual(try replica.downloadQueue().map(\.trackId), ["t1"])
        XCTAssertEqual(files.lookup("t1"), .notHeld)
    }

    // MARK: Folder

    func testIncomingDropsBrokenArrivals() throws {
        try folder.prepare()
        let noSidecar = folder.incoming.appending(path: "a.flac")
        try FileManager.default.createDirectory(at: noSidecar, withIntermediateDirectories: true)
        try Data(count: 5).write(to: noSidecar.appending(path: "a.flac"))
        let noFile = folder.incoming.appending(path: "b.flac")
        try FileManager.default.createDirectory(at: noFile, withIntermediateDirectories: true)
        try JSONEncoder().encode(DownloadFolder.Arrival(
            trackId: "t1", audioVersion: "1", replicaId: "pairing", fileName: "b.flac"
        )).write(to: noFile.appending(path: "arrival.json"))
        let staging = folder.incoming.appending(path: ".staging-c.flac")
        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)

        XCTAssertTrue(folder.arrivals().isEmpty)
        let left = try FileManager.default.contentsOfDirectory(atPath: folder.incoming.path(percentEncoded: false))
        XCTAssertEqual(left, [".staging-c.flac"], "a new staging folder may still be filling")
    }

    func testFileNamesAreUniqueAndSafe() {
        let a = DownloadFolder.newFileName(extension: "flac")
        let b = DownloadFolder.newFileName(extension: "flac")
        XCTAssertNotEqual(a, b)
        XCTAssertTrue(a.hasSuffix(".flac"))
        XCTAssertTrue(DownloadFolder.newFileName(extension: "../x").hasSuffix(".audio"))
    }

    func testTheHelloSaysDownloadsAreSupported() throws {
        let body = try JSONEncoder().encode(DeviceHello(deviceName: "Phone", freeBytes: 42, totalBytes: 64))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(json["device_name"] as? String, "Phone")
        XCTAssertEqual(json["supports_downloads"] as? Bool, true)
        XCTAssertEqual(json["free_bytes"] as? Int, 42)
        XCTAssertEqual(json["total_bytes"] as? Int, 64)
    }

    func testTheHelloCarriesTheDevicesShape() throws {
        let shape = DeviceShape(
            kind: .phone, screen: CGSize(width: 1206, height: 2622),
            insets: UIEdgeInsets(top: 62, left: 0, bottom: 34, right: 0))
        let body = try JSONEncoder().encode(DeviceHello(deviceName: "Phone", freeBytes: 42, shape: shape))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(
            json["shape"] as? NSDictionary,
            ["kind": "phone", "screen": [1206, 2622], "front": "pill"])
    }

    func testTheScreensFrontComesFromTheSafeArea() {
        func front(_ insets: UIEdgeInsets) -> DeviceShape.Front {
            DeviceShape(kind: .phone, screen: CGSize(width: 750, height: 1334), insets: insets).front
        }
        // A notch upright, then on its side.
        XCTAssertEqual(front(UIEdgeInsets(top: 44, left: 0, bottom: 34, right: 0)), .pill)
        XCTAssertEqual(front(UIEdgeInsets(top: 0, left: 44, bottom: 21, right: 44)), .pill)
        // A home button: a status bar upright, nothing on its side.
        XCTAssertEqual(front(UIEdgeInsets(top: 20, left: 0, bottom: 0, right: 0)), .homeButton)
        XCTAssertEqual(front(.zero), .homeButton)
        // Neither, like a modern iPad: a status bar and a home indicator.
        XCTAssertEqual(front(UIEdgeInsets(top: 24, left: 0, bottom: 20, right: 0)), .plain)
    }

    func testTheShapeIsKeptForBackgroundHellos() throws {
        let name = "shape-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        XCTAssertNil(DeviceShape.saved(in: defaults))
        let shape = DeviceShape(kind: .phone, screen: CGSize(width: 750, height: 1334), insets: .zero)
        shape.save(in: defaults)
        XCTAssertEqual(DeviceShape.saved(in: defaults), shape)
    }
}

private actor Flag {
    private(set) var value = false
    func set() { value = true }
}

/// States an engine told, in order.
final class FreeSpace: @unchecked Sendable {
    private let lock = NSLock()
    private var bytes: UInt64? = 64 << 30

    var value: UInt64? {
        get { lock.withLock { bytes } }
        set { lock.withLock { bytes = newValue } }
    }
}

final class StateLog: @unchecked Sendable {
    private let lock = NSLock()
    private var states: [DownloadEngine.State] = []

    func append(_ state: DownloadEngine.State) { lock.withLock { states.append(state) } }
    var all: [DownloadEngine.State] { lock.withLock { states } }
}
