import AVFoundation
import Foundation
import SpiralCore
import XCTest
@testable import Spiral

/// A test replica's file for plays not sent yet, next to its folder.
func unsentListens(beside folder: URL) -> URL {
    folder.deletingLastPathComponent().appending(path: "\(folder.lastPathComponent)-unsent.sqlite")
}

private func play(_ track: String, seconds: Double = 200) -> LocalListen {
    LocalListen(
        trackId: track, startedAtMs: 1_784_505_400_000, endedAtMs: 1_784_505_600_000,
        listenedSeconds: seconds, trackDurationSeconds: 200.5)
}

final class ListenTimerTests: XCTestCase {
    private func moment(_ seconds: Double) -> ListenTimer.Moment {
        .init(uptime: .seconds(seconds), date: Date(timeIntervalSince1970: 1_000_000 + seconds))
    }

    func testPausesAndWaitsAreLeftOut() throws {
        var timer = ListenTimer(trackId: "t1", duration: 200)
        XCTAssertNil(timer.listen(at: moment(5)), "nothing was heard")

        // Two seconds of loading, 10 s heard, a pause, then 20 s more.
        XCTAssertTrue(timer.setHeard(true, at: moment(2)))
        XCTAssertFalse(timer.setHeard(true, at: moment(4)), "no change")
        XCTAssertTrue(timer.setHeard(false, at: moment(12)))
        XCTAssertTrue(timer.setHeard(true, at: moment(100)))

        let listen = try XCTUnwrap(timer.listen(at: moment(120)))
        XCTAssertEqual(listen.listenedSeconds, 30, accuracy: 1e-9)
        XCTAssertEqual(listen.startedAtMs, 1_000_002_000)
        XCTAssertEqual(listen.endedAtMs, 1_000_120_000)
        XCTAssertEqual(listen.trackDurationSeconds, 200)
    }

    func testAPlayLeftPausedEndsWhenItWasLastHeard() throws {
        var timer = ListenTimer(trackId: "t1", duration: nil)
        timer.setHeard(true, at: moment(0))
        timer.setHeard(false, at: moment(40))
        let listen = try XCTUnwrap(timer.listen(at: moment(40_000)))
        XCTAssertEqual(listen.listenedSeconds, 40, accuracy: 1e-9)
        XCTAssertEqual(listen.endedAtMs, 1_000_040_000)
    }
}

/// A host's listening history in memory. Its pages hold one play each.
private actor FakeListenHost: ListenTransport {
    struct Play: Codable {
        let id, track_id, started_at, ended_at, completion: String
        let listened_seconds: Double
        let track_duration_seconds: Double?
        var device_id: String?
    }
    private struct Upload: Decodable { let listens: [Play] }
    private struct Device: Encodable { let id = "phone", kind = "phone", name = "iPhone" }
    private struct Page: Encodable {
        let library_id = "lib-1", epoch = "e1"
        let reset: Bool
        let seq: Int
        let more, recording: Bool
        let listens: [Play]
        let devices = [Device()]
    }

    private(set) var plays: [Play] = []
    private(set) var uploads = 0
    private(set) var reads = 0
    private var recording = true
    private var error: TransportError?
    /// The next upload is stored, but its answer is lost.
    private var loseAnswer = false

    func set(error: TransportError?) { self.error = error }
    func set(recording: Bool) { self.recording = recording }
    func loseNextAnswer() { loseAnswer = true }

    var tracks: [String] { plays.map(\.track_id) }

    func sendListens(_ body: Data) async throws(TransportError) -> Data {
        if let error { throw error }
        uploads += 1
        for var play in try! JSONDecoder().decode(Upload.self, from: body).listens
        where recording && !plays.contains(where: { $0.id == play.id }) {
            play.device_id = "phone"
            plays.append(play)
        }
        if loseAnswer {
            loseAnswer = false
            throw .unreachable("lost")
        }
        return Data(#"{"recording":\#(recording)}"#.utf8)
    }

    func listens(from place: ListensPlace) async throws(TransportError) -> Data {
        if let error { throw error }
        reads += 1
        let after = place.epoch == nil ? 0 : Int(place.after)
        return try! JSONEncoder().encode(Page(
            reset: place.epoch == nil, seq: min(after + 1, plays.count), more: after + 1 < plays.count,
            recording: recording, listens: Array(plays.dropFirst(after).prefix(1))))
    }
}

final class ListenSyncTests: XCTestCase {
    private var folder: URL!
    private var files: ReplicaFiles!
    private var replica: Replica!
    private var recorder: ListenRecorder!

    override func setUpWithError() throws {
        folder = URL.temporaryDirectory.appending(path: "listens-\(UUID().uuidString)")
        files = ReplicaFiles(folder: folder.appending(path: "Replica"), unsentListens: folder.appending(path: "unsent.sqlite"))
        try pair("one")
    }

    override func tearDown() {
        recorder = nil
        replica = nil
        try? FileManager.default.removeItem(at: folder)
    }

    /// A new pairing, with the library synced.
    private func pair(_ id: String) throws {
        replica = try files.open(for: id)
        _ = try replica.applySnapshotJson(json: snapshotFixture)
        recorder = ListenRecorder(replica: replica)
    }

    private func sync(with host: FakeListenHost) -> ListenSync {
        ListenSync(replica: replica, recorder: recorder, transport: host)
    }

    private func playCounts() throws -> [String: UInt32] {
        try replica.playStats().mapValues(\.playCount)
    }

    func testPlaysMadeOfflineReachTheHostOnceAndComeBack() async throws {
        let host = FakeListenHost()
        await host.set(error: .unreachable("away"))
        let sync = sync(with: host)
        recorder.record(play("t1"), .finished)
        recorder.record(play("t2", seconds: 4), .skipped)
        recorder.record(play("t1"), .finished)
        await sync.sync()
        XCTAssertEqual(try playCounts(), ["t1": 2])
        XCTAssertNotNil(try replica.pendingListens())

        // Back home, and the answer to the first upload is lost.
        await host.set(error: nil)
        await host.loseNextAnswer()
        await sync.send()
        XCTAssertNotNil(try replica.pendingListens())
        await sync.sync()

        XCTAssertNil(try replica.pendingListens())
        let (tracks, uploads, reads) = await (host.tracks, host.uploads, host.reads)
        XCTAssertEqual(tracks, ["t1", "t2", "t1"])
        XCTAssertEqual(uploads, 2)
        XCTAssertEqual(reads, 3, "every page")
        XCTAssertEqual(try playCounts(), ["t1": 2])
    }

    func testAnOlderHostLeavesThePlaysWaiting() async throws {
        let host = FakeListenHost()
        await host.set(error: .status(404, "not found"))
        recorder.record(play("t1"), .finished)
        await sync(with: host).sync()
        XCTAssertEqual(try playCounts(), ["t1": 1])
        XCTAssertNotNil(try replica.pendingListens())
    }

    func testAHostThatKeepsNoHistoryStopsTheRecording() async throws {
        let host = FakeListenHost()
        await host.set(recording: false)
        let sync = sync(with: host)
        recorder.record(play("t1"), .finished)
        await sync.sync()
        recorder.record(play("t1"), .finished)
        await recorder.written()
        XCTAssertEqual(try playCounts(), [:])
        XCTAssertNil(try replica.pendingListens())
    }

    func testPlaysNotSentOutliveForgettingTheHost() async throws {
        recorder.record(play("t1"), .finished)
        // Cut short by the app being killed.
        recorder.save(play("t2", seconds: 60))
        await recorder.written()
        files.delete()

        try pair("two")
        await recorder.written()
        XCTAssertEqual(try playCounts(), ["t1": 1, "t2": 1])
        let host = FakeListenHost()
        await sync(with: host).sync()
        let tracks = await host.tracks
        XCTAssertEqual(tracks, ["t1", "t2"])
    }
}

/// What the player reports of its plays, playing downloaded files with no
/// host to reach.
@MainActor
final class PlayerListenTests: XCTestCase {
    private static let seconds = 2.0
    private var root: URL!
    private var player: Player!
    private var tracks: [TrackInfo] = []
    private var plays: [(track: String, seconds: Double, end: ListenEnd)] = []
    private var progress: [LocalListen] = []

    override func setUp() async throws {
        root = URL.temporaryDirectory.appending(path: "player-\(UUID().uuidString)")
        let folder = DownloadFolder(root: root.appending(path: "Downloads"))
        try folder.prepare()
        let wav = Self.silence(seconds: Self.seconds)
        let replica = try ReplicaFiles(
            folder: root.appending(path: "Replica"), unsentListens: root.appending(path: "unsent.sqlite")
        ).open(for: "pairing")
        let snapshot = String(decoding: snapshotFixture, as: UTF8.self)
            .replacingOccurrences(of: #""file_size": 1000"#, with: #""file_size": \#(wav.count)"#)
        _ = try replica.applySnapshotJson(json: Data(snapshot.utf8))
        for id in ["t1", "t2"] {
            try wav.write(to: folder.file("\(id).wav"))
            _ = try replica.recordDownload(file: HeldFile(
                trackId: id, audioVersion: "1", byteSize: UInt64(wav.count), fileName: "\(id).wav"))
        }
        tracks = try replica.tracks().filter { ["t1", "t2"].contains($0.id) }.sorted { $0.id < $1.id }
        XCTAssertEqual(tracks.count, 2)

        let transport = HostTransport(host: SavedHost(
            addresses: HostAddresses(hosts: [], port: 1, pin: Data(count: 32)), deviceId: "d", token: "t",
            hostName: "Mac", libraryId: "lib-1"))
        player = Player(
            transport: transport, artwork: ArtworkStore(transport: transport, folder: root.appending(path: "Artwork")),
            files: HeldFiles(replica: replica, folder: folder), artworkHash: { _ in nil })
        player.onListen = { [weak self] in self?.plays.append(($0.trackId, $0.listenedSeconds, $1)) }
        player.onListenProgress = { [weak self] in self?.progress.append($0) }
    }

    override func tearDown() async throws {
        player.shutdown()
        try? FileManager.default.removeItem(at: root)
    }

    /// 16-bit mono silence.
    private static func silence(seconds: Double) -> Data {
        let rate: UInt32 = 8000
        let bytes = UInt32(seconds * Double(rate)) * 2
        var wav = Data()
        func add(_ text: String) { wav.append(contentsOf: text.utf8) }
        func add<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { wav.append(contentsOf: $0) } }
        add("RIFF"); add(36 + bytes); add("WAVEfmt "); add(UInt32(16)); add(UInt16(1)); add(UInt16(1))
        add(rate); add(rate * 2); add(UInt16(2)); add(UInt16(16)); add("data"); add(bytes)
        wav.append(Data(count: Int(bytes)))
        return wav
    }

    private func wait(_ what: String, until done: @MainActor () -> Bool) async throws {
        for _ in 0..<200 {
            if done() { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTFail("timed out: \(what)")
    }

    func testAQueuePlayedThroughIsOneFinishedPlayPerTrack() async throws {
        player.play(tracks, startingAt: 0)
        try await wait("the queue to end") { plays.count == 2 }
        XCTAssertEqual(plays.map(\.track), ["t1", "t2"])
        XCTAssertEqual(plays.map(\.end), [.finished, .finished])
        for play in plays { XCTAssertEqual(play.seconds, Self.seconds, accuracy: 0.6) }
    }

    func testSkippingAndPausing() async throws {
        player.play(tracks, startingAt: 0)
        try await wait("sound") { player.isPlaying && !player.isBuffering }
        try await Task.sleep(for: .milliseconds(500))
        player.pause()
        try await wait("the pause") { !progress.isEmpty }
        XCTAssertEqual(progress.last?.trackId, "t1")
        try await Task.sleep(for: .seconds(1))
        player.next()
        XCTAssertEqual(plays.map(\.track), ["t1"])
        XCTAssertEqual(plays.first?.end, .skipped)
        XCTAssertLessThan(try XCTUnwrap(plays.first?.seconds), 1.2, "the pause doesn't count")

        // Nothing of the second was heard: it's no play.
        player.shutdown()
        XCTAssertEqual(plays.count, 1)
    }

    func testAnotherQueueCutsThePlayShort() async throws {
        player.play(tracks, startingAt: 0)
        try await wait("sound") { player.isPlaying && !player.isBuffering }
        try await Task.sleep(for: .milliseconds(300))
        player.play(tracks, startingAt: 1)
        try await wait("the queue to end") { plays.count == 2 }
        XCTAssertEqual(plays.map(\.track), ["t1", "t2"])
        XCTAssertEqual(plays.map(\.end), [.skipped, .finished])
    }
}
