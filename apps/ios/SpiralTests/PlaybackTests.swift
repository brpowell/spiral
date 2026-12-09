import MediaPlayer
import os
import SpiralCore
import XCTest
@testable import Spiral

private func track(_ id: String) -> TrackInfo {
    TrackInfo(
        id: id, title: id, artist: nil, album: nil, albumArtist: nil, trackNumber: nil, totalTracks: nil,
        discNumber: nil, totalDiscs: nil, year: nil, genre: nil, durationSeconds: nil, sampleRate: nil,
        bitrate: nil, codec: nil, dateAdded: "2024-01-01T00:00:00Z", albumKey: "", albumArtistKey: "",
        performerKeys: [], frontArtwork: nil, audioVersion: "1")
}

/// A seeded generator, so shuffles repeat.
private struct SplitMix64: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

final class PlayQueueTests: XCTestCase {
    private let tracks = (0..<6).map { track("t\($0)") }

    func testAnEmptyListMakesNoQueue() {
        XCTAssertNil(PlayQueue(tracks: [], start: 0))
    }

    func testInOrderFromARowPlaysOnToTheEnd() throws {
        var queue = try XCTUnwrap(PlayQueue(tracks: tracks, start: 4))
        XCTAssertEqual(queue.current.id, "t4")
        XCTAssertEqual(queue.upNext?.id, "t5")
        XCTAssertTrue(queue.hasPrevious)
        XCTAssertTrue(queue.advance())
        XCTAssertEqual(queue.current.id, "t5")
        XCTAssertNil(queue.upNext)
        XCTAssertFalse(queue.advance(), "stays on the last track")
        XCTAssertEqual(queue.current.id, "t5")
        XCTAssertTrue(queue.retreat())
        XCTAssertEqual(queue.current.id, "t4")
    }

    func testStartIsClampedToTheList() throws {
        XCTAssertEqual(try XCTUnwrap(PlayQueue(tracks: tracks, start: 99)).current.id, "t5")
        XCTAssertEqual(try XCTUnwrap(PlayQueue(tracks: tracks, start: -3)).current.id, "t0")
        XCTAssertEqual(try XCTUnwrap(PlayQueue(tracks: tracks, start: nil)).current.id, "t0")
    }

    func testShuffleFromARowPlaysThatRowFirstThenEveryOtherOnce() throws {
        var generator = SplitMix64(state: 7)
        var queue = try XCTUnwrap(PlayQueue(tracks: tracks, start: 2, shuffled: true, using: &generator))
        XCTAssertEqual(queue.current.id, "t2")
        XCTAssertFalse(queue.hasPrevious)
        var played = [queue.current.id]
        while queue.advance() { played.append(queue.current.id) }
        XCTAssertEqual(Set(played), Set(tracks.map(\.id)))
        XCTAssertEqual(played.count, tracks.count)
    }

    func testShuffleAllIsAPermutationThatRepeatsForASeed() throws {
        var first = SplitMix64(state: 42)
        var second = SplitMix64(state: 42)
        let a = try XCTUnwrap(PlayQueue(tracks: tracks, start: nil, shuffled: true, using: &first))
        let b = try XCTUnwrap(PlayQueue(tracks: tracks, start: nil, shuffled: true, using: &second))
        XCTAssertEqual(a.order, b.order)
        XCTAssertEqual(a.order.sorted(), Array(tracks.indices))
        XCTAssertEqual(a.upcoming.count, tracks.count - 1)
    }

    func testPreviousRestartsPastTheThresholdOrAtTheStart() throws {
        let middle = try XCTUnwrap(PlayQueue(tracks: tracks, start: 3))
        XCTAssertEqual(middle.previousAction(elapsed: 1), .back)
        XCTAssertEqual(middle.previousAction(elapsed: PlayQueue.restartThreshold), .restart)
        let first = try XCTUnwrap(PlayQueue(tracks: tracks, start: 0))
        XCTAssertEqual(first.previousAction(elapsed: 0), .restart)
    }

    func testMoveFollowsTheQueuedItemOnly() throws {
        var queue = try XCTUnwrap(PlayQueue(tracks: tracks, start: 0))
        XCTAssertTrue(queue.move(to: 1))
        XCTAssertEqual(queue.current.id, "t1")
        XCTAssertFalse(queue.move(to: 6))
        XCTAssertEqual(queue.current.id, "t1")
    }
}

final class StreamMappingTests: XCTestCase {
    func testContentInformationOnlyAsksForTwoBytes() {
        XCTAssertEqual(StreamLoader.range(for: nil, maxChunk: 1 << 20).header, "bytes=0-1")
    }

    func testARequestedLengthIsCappedAtTheChunk() {
        let bytes = RequestedBytes(requestedOffset: 100, requestedLength: 50, currentOffset: 100, toEnd: false)
        XCTAssertEqual(StreamLoader.range(for: bytes, maxChunk: nil), ByteRange(start: 100, end: 149))
        XCTAssertEqual(StreamLoader.range(for: bytes, maxChunk: 10), ByteRange(start: 100, end: 109))
    }

    func testToTheEndIsOneChunkOrOpen() {
        let bytes = RequestedBytes(requestedOffset: 0, requestedLength: 0, currentOffset: 0, toEnd: true)
        XCTAssertEqual(StreamLoader.range(for: bytes, maxChunk: 1 << 20).header, "bytes=0-1048575")
        XCTAssertEqual(StreamLoader.range(for: bytes, maxChunk: nil).header, "bytes=0-")
    }

    func testAPartlyAnsweredRequestResumesAtTheCurrentOffset() {
        let bytes = RequestedBytes(requestedOffset: 1000, requestedLength: 500, currentOffset: 1200, toEnd: false)
        XCTAssertEqual(StreamLoader.range(for: bytes, maxChunk: nil), ByteRange(start: 1200, end: 1499))
    }

    func testStreamURLsNameOneTrack() {
        let id = "018d0000-0000-7000-8000-000000000001"
        XCTAssertEqual(StreamLoader.track(from: StreamLoader.url(track: id)), id)
        XCTAssertNil(StreamLoader.track(from: URL(string: "https://host/v1/tracks/\(id)/audio")))
        XCTAssertNil(StreamLoader.track(from: URL(string: "spiral-stream://artwork/\(id)")))
        XCTAssertNil(StreamLoader.track(from: URL(string: "spiral-stream://track/a/b")))
        XCTAssertNil(StreamLoader.track(from: URL(string: "spiral-stream://track/")))
        XCTAssertEqual(PinnedAudioFetcher.pathSegment("../x"), "%2E%2E%2Fx")
    }

    func testMimeTypesMapToTypesAVFoundationReads() {
        XCTAssertEqual(StreamLoader.uti(forMime: "audio/mp4"), "com.apple.m4a-audio")
        XCTAssertEqual(StreamLoader.uti(forMime: "audio/m4a"), "com.apple.m4a-audio")
        XCTAssertEqual(StreamLoader.uti(forMime: "audio/mpeg"), "public.mp3")
        XCTAssertEqual(StreamLoader.uti(forMime: "audio/flac"), "org.xiph.flac")
        XCTAssertEqual(StreamLoader.uti(forMime: nil), "public.audio")
    }

    func testContentRangeGivesTheStartAndTotal() {
        let partial = AudioHead(status: 206, mimeType: "audio/mp4", contentRange: "bytes 200-299/10000", contentLength: 100)
        XCTAssertEqual(partial.firstByte, 200)
        XCTAssertEqual(partial.totalLength, 10000)
        let whole = AudioHead(status: 200, mimeType: nil, contentRange: nil, contentLength: 4096)
        XCTAssertEqual(whole.firstByte, 0)
        XCTAssertEqual(whole.totalLength, 4096)
        let unknown = AudioHead(status: 206, mimeType: nil, contentRange: "bytes 0-1/*", contentLength: 2)
        XCTAssertNil(unknown.totalLength)
        XCTAssertNil(AudioHead.parse(contentRange: "items 0-1/2"))
    }
}

final class PlaybackErrorTests: XCTestCase {
    func testStatusesMapToFailures() {
        XCTAssertNil(StreamFailure.from(status: 200))
        XCTAssertNil(StreamFailure.from(status: 206))
        XCTAssertEqual(StreamFailure.from(status: 401), .unauthorized)
        XCTAssertEqual(StreamFailure.from(status: 403), .unauthorized)
        XCTAssertEqual(StreamFailure.from(status: 404), .notFound)
        XCTAssertEqual(StreamFailure.from(status: 429), .busy)
        XCTAssertEqual(StreamFailure.from(status: 503), .busy)
        XCTAssertEqual(StreamFailure.from(status: 416), .badResponse(416))
    }

    func testAPinMismatchIsNeverMistakenForACancel() {
        // The pinning delegate cancels the challenge, which surfaces as a cancel.
        XCTAssertEqual(StreamFailure.from(URLError(.cancelled), otherKey: true), .otherKey)
        XCTAssertNil(StreamFailure.from(URLError(.cancelled), otherKey: false))
        XCTAssertEqual(StreamFailure.from(URLError(.networkConnectionLost), otherKey: false), .unreachable)
        XCTAssertEqual(StreamFailure.from(URLError(.timedOut), otherKey: false), .unreachable)
    }

    func testOnlyHostWideFailuresStopEverything() {
        XCTAssertTrue(StreamFailure.unreachable.isHostWide)
        XCTAssertTrue(StreamFailure.otherKey.isHostWide)
        XCTAssertTrue(StreamFailure.unauthorized.isHostWide)
        XCTAssertFalse(StreamFailure.notFound.isHostWide)
        XCTAssertFalse(StreamFailure.busy.isHostWide)
    }

    func testFailuresMapToWhatThePlayerShows() {
        XCTAssertEqual(PlaybackFailure(StreamFailure.otherKey), .otherKey)
        XCTAssertEqual(PlaybackFailure(StreamFailure.badResponse(500)), .host(500))
        XCTAssertEqual(PlaybackFailure(TransportError.unauthorized), .unauthorized)
        XCTAssertEqual(PlaybackFailure(TransportError.unreachable("no route")), .unreachable)
        XCTAssertEqual(PlaybackFailure(TransportError.busy(retryAfter: 5)), .busy)
        XCTAssertNil(PlaybackFailure(TransportError.cancelled))
        let message = PlaybackFailure.unauthorized.message(host: "Studio Mac")
        XCTAssertTrue(message.contains("Studio Mac"))
    }
}

// MARK: The loader with a fake fetcher

private final class FakeTask: AudioFetchTask {
    private let cancelled = OSAllocatedUnfairLock(initialState: false)
    var isCancelled: Bool { cancelled.withLock { $0 } }
    func cancel() { cancelled.withLock { $0 = true } }
}

private final class FakeFetcher: AudioFetching {
    struct Call: Sendable {
        let track: String
        let range: ByteRange
        let handlers: AudioFetchHandlers
        let task: FakeTask
    }

    private let calls = OSAllocatedUnfairLock(initialState: [Call]())
    var all: [Call] { calls.withLock { $0 } }

    func fetch(track: String, range: ByteRange, handlers: AudioFetchHandlers) -> any AudioFetchTask {
        let call = Call(track: track, range: range, handlers: handlers, task: FakeTask())
        calls.withLock { $0.append(call) }
        return call.task
    }
}

private final class FakeRequest: LoadingRequest {
    let streamURL: URL?
    let wantsContentInfo: Bool
    let requestedBytes: RequestedBytes?
    var isCancelled = false
    private(set) var isFinished = false
    private(set) var info: ContentInfo?
    private(set) var received = Data()
    private(set) var error: (any Error)?

    init(track: String = "track-1", contentInfo: Bool = false, bytes: RequestedBytes?) {
        streamURL = StreamLoader.url(track: track)
        wantsContentInfo = contentInfo
        requestedBytes = bytes
    }

    func fill(_ info: ContentInfo) { self.info = info }
    func respond(_ data: Data) { received.append(data) }
    func finishLoading() { isFinished = true }

    func finishLoading(with error: (any Error)?) {
        isFinished = true
        self.error = error
    }
}

final class StreamLoaderTests: XCTestCase {
    private let failures = OSAllocatedUnfairLock(initialState: [StreamFailure]())

    private func makeLoader(_ fetcher: FakeFetcher, maxChunk: Int64? = 1 << 20) -> StreamLoader {
        StreamLoader(fetcher: fetcher, maxChunk: maxChunk) { [failures] _, failure in
            failures.withLock { $0.append(failure) }
        }
    }

    private func range(_ offset: Int64, _ length: Int) -> RequestedBytes {
        RequestedBytes(requestedOffset: offset, requestedLength: length, currentOffset: offset, toEnd: false)
    }

    func testContentInformationIsFilledFromTheFirstAnswerAndRemembered() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let first = FakeRequest(contentInfo: true, bytes: nil)
        XCTAssertTrue(loader.queue.sync { loader.start(first) })
        XCTAssertEqual(fetcher.all.first?.range.header, "bytes=0-1")
        fetcher.all[0].handlers.head(
            AudioHead(status: 206, mimeType: "audio/mp4", contentRange: "bytes 0-1/5000", contentLength: 2))
        loader.queue.sync {}
        XCTAssertEqual(first.info, ContentInfo(uti: "com.apple.m4a-audio", length: 5000))
        XCTAssertTrue(first.isFinished)
        XCTAssertNil(first.error)
        XCTAssertTrue(fetcher.all[0].task.isCancelled, "the info request needs no body")

        // A second info request is answered without asking the host.
        let second = FakeRequest(contentInfo: true, bytes: nil)
        loader.queue.sync { _ = loader.start(second) }
        XCTAssertEqual(second.info?.length, 5000)
        XCTAssertTrue(second.isFinished)
        XCTAssertEqual(fetcher.all.count, 1)
    }

    func testDataIsPassedOnInOrderAndFinishesTheRequest() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let request = FakeRequest(bytes: range(100, 6))
        loader.queue.sync { _ = loader.start(request) }
        let handlers = fetcher.all[0].handlers
        XCTAssertEqual(fetcher.all[0].range, ByteRange(start: 100, end: 105))
        handlers.head(AudioHead(status: 206, mimeType: "audio/flac", contentRange: "bytes 100-105/1000", contentLength: 6))
        handlers.data(Data([1, 2, 3]))
        handlers.data(Data([4, 5, 6]))
        handlers.done(nil)
        loader.queue.sync {}
        XCTAssertEqual(request.received, Data([1, 2, 3, 4, 5, 6]))
        XCTAssertTrue(request.isFinished)
        XCTAssertNil(request.error)
    }

    func testMoreThanAskedForIsCutAtTheRange() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let request = FakeRequest(bytes: range(0, 4))
        loader.queue.sync { _ = loader.start(request) }
        let call = fetcher.all[0]
        call.handlers.head(AudioHead(status: 206, mimeType: nil, contentRange: "bytes 0-3/100", contentLength: 4))
        call.handlers.data(Data([1, 2, 3, 4, 5, 6]))
        loader.queue.sync {}
        XCTAssertEqual(request.received, Data([1, 2, 3, 4]))
        XCTAssertTrue(request.isFinished)
        XCTAssertTrue(call.task.isCancelled)
    }

    func testAnAnswerForTheWrongRangeFails() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let shifted = FakeRequest(bytes: range(500, 10))
        let whole = FakeRequest(bytes: range(500, 10))
        loader.queue.sync {
            _ = loader.start(shifted)
            _ = loader.start(whole)
        }
        fetcher.all[0].handlers.head(AudioHead(status: 206, mimeType: nil, contentRange: "bytes 0-9/1000", contentLength: 10))
        // A 200 is the whole file from byte 0, not the range asked for.
        fetcher.all[1].handlers.head(AudioHead(status: 200, mimeType: nil, contentRange: nil, contentLength: 1000))
        loader.queue.sync {}
        XCTAssertEqual(shifted.error as? StreamFailure, .badResponse(206))
        XCTAssertEqual(whole.error as? StreamFailure, .badResponse(200))
        XCTAssertTrue(shifted.received.isEmpty)
    }

    func testATrackFailureFailsOnlyThatRequest() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let missing = FakeRequest(track: "gone", bytes: range(0, 10))
        loader.queue.sync { _ = loader.start(missing) }
        fetcher.all[0].handlers.head(AudioHead(status: 404, mimeType: nil, contentRange: nil, contentLength: nil))
        loader.queue.sync {}
        XCTAssertEqual(missing.error as? StreamFailure, .notFound)

        let next = FakeRequest(track: "here", bytes: range(0, 10))
        loader.queue.sync { _ = loader.start(next) }
        XCTAssertEqual(fetcher.all.count, 2, "a missing file doesn't stop other tracks")
        XCTAssertEqual(failures.withLock { $0 }, [.notFound])
    }

    func testARevokedTokenStopsEveryRequestAndNeverAsksAgain() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let current = FakeRequest(bytes: range(0, 10))
        let preloading = FakeRequest(track: "track-2", bytes: range(0, 10))
        loader.queue.sync {
            _ = loader.start(current)
            _ = loader.start(preloading)
        }
        fetcher.all[0].handlers.head(AudioHead(status: 401, mimeType: nil, contentRange: nil, contentLength: nil))
        loader.queue.sync {}
        XCTAssertEqual(current.error as? StreamFailure, .unauthorized)
        XCTAssertEqual(preloading.error as? StreamFailure, .unauthorized)
        XCTAssertTrue(fetcher.all[1].task.isCancelled)

        // AVFoundation asks again: answered at once, with no new request.
        let retry = FakeRequest(bytes: range(0, 10))
        loader.queue.sync { _ = loader.start(retry) }
        XCTAssertEqual(retry.error as? StreamFailure, .unauthorized)
        XCTAssertEqual(fetcher.all.count, 2)
        XCTAssertEqual(failures.withLock { $0 }, [.unauthorized])
    }

    func testThePinFailingMidTrackStopsWithoutRetrying() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let request = FakeRequest(bytes: range(0, 1000))
        loader.queue.sync { _ = loader.start(request) }
        let handlers = fetcher.all[0].handlers
        handlers.head(AudioHead(status: 206, mimeType: nil, contentRange: "bytes 0-999/5000", contentLength: 1000))
        handlers.data(Data(count: 100))
        handlers.done(.otherKey)
        loader.queue.sync {}
        XCTAssertEqual(request.received.count, 100)
        XCTAssertEqual(request.error as? StreamFailure, .otherKey)
        let again = FakeRequest(bytes: range(100, 900))
        loader.queue.sync { _ = loader.start(again) }
        XCTAssertEqual(again.error as? StreamFailure, .otherKey)
        XCTAssertEqual(fetcher.all.count, 1)
    }

    func testACancelledRequestCancelsItsFetchAndIgnoresLateData() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let request = FakeRequest(bytes: range(0, 10))
        loader.queue.sync { _ = loader.start(request) }
        loader.queue.sync {
            request.isCancelled = true
            loader.cancel(request)
        }
        XCTAssertTrue(fetcher.all[0].task.isCancelled)
        fetcher.all[0].handlers.data(Data([1]))
        fetcher.all[0].handlers.done(nil)
        loader.queue.sync {}
        XCTAssertTrue(request.received.isEmpty)
        XCTAssertFalse(request.isFinished)
    }

    func testInvalidateFailsOpenRequestsAndRefusesNewOnes() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        let open = FakeRequest(bytes: range(0, 10))
        loader.queue.sync {
            _ = loader.start(open)
            loader.invalidate()
        }
        XCTAssertTrue(fetcher.all[0].task.isCancelled)
        XCTAssertTrue(open.isFinished)
        let later = FakeRequest(bytes: range(0, 10))
        loader.queue.sync { _ = loader.start(later) }
        XCTAssertTrue(later.isFinished)
        XCTAssertEqual(fetcher.all.count, 1)
        XCTAssertTrue(failures.withLock { $0 }.isEmpty, "letting go isn't reported as a failure")
    }

    func testOtherURLsAreNotTaken() {
        let fetcher = FakeFetcher()
        let loader = makeLoader(fetcher)
        final class Other: LoadingRequest {
            let streamURL = URL(string: "https://example.com/a.m4a")
            let wantsContentInfo = true
            let requestedBytes: RequestedBytes? = nil
            let isCancelled = false
            let isFinished = false
            func fill(_ info: ContentInfo) {}
            func respond(_ data: Data) {}
            func finishLoading() {}
            func finishLoading(with error: (any Error)?) {}
        }
        XCTAssertFalse(loader.queue.sync { loader.start(Other()) })
        XCTAssertTrue(fetcher.all.isEmpty)
    }
}

final class LastAnsweredTests: XCTestCase {
    private let a = URL(string: "https://10.0.0.5:47474")!
    private let b = URL(string: "https://192.168.1.9:47474")!

    func testTheLastToAnswerIsTriedFirst() {
        var last = LastAnswered()
        XCTAssertEqual(last.candidates([a, b]), [a, b])
        last.answered(b)
        XCTAssertEqual(last.candidates([a, b]), [b, a])
    }

    /// A stream that lost the host at `b` (the desktop moved to `a`) must not
    /// send the next Play back to `b`: every saved address is tried again.
    func testAStreamLosingTheHostForgetsItsAddress() {
        var last = LastAnswered()
        last.answered(b)
        last.failed(b)
        XCTAssertNil(last.url, "the next audio endpoint looks for an address again")
        XCTAssertEqual(last.candidates([a, b]), [a, b])
    }

    /// A late failure from an old address doesn't forget one that has
    /// answered since.
    func testForgettingAnOlderAddressKeepsTheNewOne() {
        var last = LastAnswered()
        last.answered(a)
        last.failed(b)
        XCTAssertEqual(last.url, a)
    }
}

final class NowPlayingArtworkTests: XCTestCase {
    /// MediaPlayer asks for the image on its own queue. A handler isolated to
    /// the main actor traps there (it crashed the app on the first cover).
    @MainActor
    func testTheCoverCanBeDrawnOffTheMainThread() {
        let image = UIGraphicsImageRenderer(size: CGSize(width: 8, height: 8)).image { context in
            UIColor.systemTeal.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
        }
        let artwork = Player.artwork(image)
        let drawn = expectation(description: "drawn off the main thread")
        DispatchQueue.global().async {
            XCTAssertNotNil(artwork.image(at: CGSize(width: 8, height: 8)))
            drawn.fulfill()
        }
        wait(for: [drawn], timeout: 5)
    }
}
