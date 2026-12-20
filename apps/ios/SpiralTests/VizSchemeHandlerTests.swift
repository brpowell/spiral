import SpiralCore
import WebKit
import XCTest
@testable import Spiral

/// A scheme task that keeps what the handler answers.
private final class FakeSchemeTask: NSObject, WKURLSchemeTask {
    let request: URLRequest
    private(set) var response: HTTPURLResponse?
    private(set) var body = Data()
    private(set) var chunks = 0
    private(set) var finished = false
    private(set) var error: Error?

    init(_ url: String, method: String = "GET", headers: [String: String] = [:]) {
        var request = URLRequest(url: URL(string: url)!)
        request.httpMethod = method
        for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
        self.request = request
    }

    func didReceive(_ response: URLResponse) { self.response = response as? HTTPURLResponse }
    func didReceive(_ data: Data) {
        body.append(data)
        chunks += 1
    }
    func didFinish() { finished = true }
    func didFailWithError(_ error: Error) { self.error = error }

    var done: Bool { finished || error != nil }
}

@MainActor
final class VizSchemeHandlerTests: XCTestCase {
    private var dir: URL!
    private var handler: VizSchemeHandler!
    private let webView = WKWebView()
    private let mediaHash = String(repeating: "ab", count: 32)
    private var media = Data()

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "vizscheme-\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: dir.appending(path: "assets"), withIntermediateDirectories: true)
        try Data("<p>page</p>".utf8).write(to: dir.appending(path: "index.html"))
        try Data("1".utf8).write(to: dir.appending(path: "runtime.js"))
        try Data("2".utf8).write(to: dir.appending(path: "assets/vizRenderer.worker.js"))
        try Data("secret".utf8).write(to: dir.appending(path: "Info.plist"))
        // Bigger than a chunk and a range cap, so both show.
        media = Data((0..<(5 << 20)).map { UInt8($0 % 251) })
        let file = dir.appending(path: "media.bin")
        try media.write(to: file)
        handler = try XCTUnwrap(VizSchemeHandler(bundle: dir))
        handler.media = [
            mediaHash: VizMedia(
                CachedFile(
                    path: "a.png", sha256: mediaHash, size: UInt64(media.count), mediaType: "image/png",
                    localPath: file.path))
        ]
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func run(_ task: FakeSchemeTask) async throws -> FakeSchemeTask {
        handler.webView(webView, start: task)
        let deadline = ContinuousClock.now + .seconds(10)
        while !task.done {
            if ContinuousClock.now > deadline { XCTFail("no answer"); break }
            try await Task.sleep(for: .milliseconds(5))
        }
        return task
    }

    func testItServesTheFixedFilesWithACsp() async throws {
        let page = try await run(FakeSchemeTask("spiral-viz://app/index.html"))
        XCTAssertEqual(page.response?.statusCode, 200)
        XCTAssertEqual(page.response?.value(forHTTPHeaderField: "Content-Security-Policy"), VizSchemeHandler.pageCsp)
        let worker = try await run(FakeSchemeTask("spiral-viz://app/assets/vizRenderer.worker.js"))
        XCTAssertEqual(
            worker.response?.value(forHTTPHeaderField: "Content-Security-Policy"), VizSchemeHandler.workerCsp)
        let runtime = try await run(FakeSchemeTask("spiral-viz://app/runtime.js"))
        XCTAssertEqual(
            runtime.response?.value(forHTTPHeaderField: "Content-Security-Policy"), VizSchemeHandler.otherCsp)
    }

    func testItRefusesEverythingElse() async throws {
        let refused = [
            FakeSchemeTask("spiral-viz://app/index.html", method: "POST"),
            FakeSchemeTask("spiral-viz://app/index.html", method: "HEAD"),
            FakeSchemeTask("spiral-viz://app/index.html?x=1"),
            FakeSchemeTask("spiral-viz://other/index.html"),
            FakeSchemeTask("spiral-viz://app/Info.plist"),
            FakeSchemeTask("spiral-viz://app/assets/../Info.plist"),
            FakeSchemeTask("spiral-viz://app/assets/%2e%2e/Info.plist"),
            FakeSchemeTask("spiral-viz://app/%69ndex.html"),
            FakeSchemeTask("spiral-viz://app/media/\(mediaHash.uppercased())"),
            FakeSchemeTask("spiral-viz://app/media/" + String(repeating: "0", count: 64)),
            FakeSchemeTask("spiral-viz://app/media/\(mediaHash)/x"),
        ]
        for task in refused {
            let answered = try await run(task)
            XCTAssertNil(answered.response, task.request.url!.absoluteString)
            XCTAssertNotNil(answered.error, task.request.url!.absoluteString)
        }
        // Positive control: the same handler serves the listed paths.
        let page = try await run(FakeSchemeTask("spiral-viz://app/index.html"))
        XCTAssertEqual(page.response?.statusCode, 200)
    }

    func testMediaStreamsInChunks() async throws {
        let task = try await run(FakeSchemeTask("spiral-viz://app/media/\(mediaHash)"))
        XCTAssertEqual(task.response?.statusCode, 200)
        XCTAssertEqual(task.response?.value(forHTTPHeaderField: "Content-Length"), String(media.count))
        XCTAssertEqual(task.response?.value(forHTTPHeaderField: "Content-Type"), "image/png")
        XCTAssertEqual(task.body, media)
        XCTAssertEqual(task.chunks, 5)
        XCTAssertTrue(task.finished)
    }

    func testMediaRangesAreServedAndCapped() async throws {
        let part = try await run(FakeSchemeTask("spiral-viz://app/media/\(mediaHash)", headers: ["Range": "bytes=10-19"]))
        XCTAssertEqual(part.response?.statusCode, 206)
        XCTAssertEqual(part.response?.value(forHTTPHeaderField: "Content-Range"), "bytes 10-19/\(media.count)")
        XCTAssertEqual(part.body, media.subdata(in: 10..<20))

        let open = try await run(FakeSchemeTask("spiral-viz://app/media/\(mediaHash)", headers: ["Range": "bytes=0-"]))
        XCTAssertEqual(open.body.count, 4 << 20)

        let bad = try await run(FakeSchemeTask("spiral-viz://app/media/\(mediaHash)", headers: ["Range": "bytes=9-1"]))
        XCTAssertEqual(bad.response?.statusCode, 416)
        XCTAssertTrue(bad.body.isEmpty)
    }

    func testAStoppedStreamIsNotTouchedAgain() async throws {
        let task = FakeSchemeTask("spiral-viz://app/media/\(mediaHash)")
        handler.webView(webView, start: task)
        handler.webView(webView, stop: task)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(task.response)
        XCTAssertFalse(task.done)
    }

    func testByteRanges() {
        let range = VizSchemeHandler.byteRange
        XCTAssertTrue(range("bytes=0-9", 100)! == (0, 9))
        XCTAssertTrue(range("bytes=90-", 100)! == (90, 99))
        XCTAssertTrue(range("bytes=50-500", 100)! == (50, 99))
        // Suffix ranges: the last n bytes, at most the whole file.
        XCTAssertTrue(range("bytes=-10", 100)! == (90, 99))
        XCTAssertTrue(range("bytes=-500", 100)! == (0, 99))
        XCTAssertNil(range("bytes=-0", 100))
        // Backwards, past the end, several, or not bytes.
        XCTAssertNil(range("bytes=9-1", 100))
        XCTAssertNil(range("bytes=100-", 100))
        XCTAssertNil(range("bytes=100-200", 100))
        XCTAssertNil(range("bytes=0-1,5-6", 100))
        XCTAssertNil(range("items=0-1", 100))
        XCTAssertNil(range("bytes=a-b", 100))
        XCTAssertNil(range("bytes=1-2-3", 100))
        XCTAssertNil(range("bytes=-", 100))
    }
}
