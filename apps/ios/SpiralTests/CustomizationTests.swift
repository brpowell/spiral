import CryptoKit
import SpiralCore
import SwiftUI
import XCTest
@testable import Spiral

/// A host that answers `GET /v1/customization` with what the test sets, and
/// keeps the status reports it is sent.
private actor FakeCustomizationHost: CustomizationHost {
    var body: Data?
    var etag: String?
    var failure: TransportError?
    private(set) var asked: [String?] = []
    /// Each status report's JSON.
    private(set) var reports: [Data] = []

    func answer(_ slots: [[String: Any]], revision: Int, etag: String? = nil) {
        body = try! JSONSerialization.data(withJSONObject: ["revision": revision, "slots": slots])
        self.etag = etag
        failure = nil
    }

    func fail(_ error: TransportError) {
        failure = error
    }

    func customization(ifNoneMatch etag: String?) async throws(TransportError) -> (body: Data, etag: String?)? {
        asked.append(etag)
        if let failure { throw failure }
        if let etag, etag == self.etag { return nil }
        return body.map { ($0, self.etag) }
    }

    func reportCustomization(_ body: Data) async throws(TransportError) {
        reports.append(body)
    }

    /// Files by hash, as `GET /v1/files/{sha256}` serves them.
    var files: [String: Data] = [:]
    private(set) var fetched: [String] = []

    func serve(_ data: Data) -> String {
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        files[hash] = data
        return hash
    }

    func replace(_ hash: String, with data: Data) {
        files[hash] = data
    }

    func customizationFile(sha256: String) async throws(TransportError) -> Data {
        fetched.append(sha256)
        guard let data = files[sha256] else { throw .status(404, "") }
        return data
    }
}

private func theme(_ tokens: [String: String], font: String = "inter") -> [String: Any] {
    [
        "slot": "appearance", "kind": "theme@1",
        "item": ["id": "acme.theme.paper", "version": "1.0.0", "name": "Paper"],
        "payload": ["tokens": tokens, "font": font],
    ]
}

private func visualizer(_ children: [[String: Any]], files: [(String, Data, String)], host: FakeCustomizationHost)
    async -> [String: Any]
{
    var listed: [[String: Any]] = []
    for (path, data, type) in files {
        let hash = await host.serve(data)
        listed.append(["path": path, "sha256": hash, "size": data.count, "type": type])
    }
    return [
        "slot": "visualizer", "kind": "visualizer@1",
        "item": ["id": "acme.viz.wave", "version": "1.0.0", "name": "Wave"],
        "payload": ["children": children], "files": listed,
    ]
}

private let waveScript = Data("export default { draw() {} }".utf8)

private let paper = [
    "color-bg": "#f7f3ea", "color-text-primary": "#2a2620",
    "color-accent": "#b8501e", "color-danger": "#b3261e",
]

/// The reports `host` was sent, read as JSON.
private func reports(_ host: FakeCustomizationHost) async -> [[String: Any]] {
    await host.reports.map { try! JSONSerialization.jsonObject(with: $0) as! [String: Any] }
}

@MainActor
final class CustomizationTests: XCTestCase {
    private var folder: URL!

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appending(path: "customization-\(UUID().uuidString)")
    }

    override func tearDown() async throws {
        Customization.deleteAll(folder: folder)
    }

    func testItShowsSprigDarkBeforeTheHostAnswers() {
        let customization = Customization(host: FakeCustomizationHost(), folder: folder)
        XCTAssertEqual(customization.theme, .builtIn)
        XCTAssertEqual(Theme.builtIn.colorScheme, .dark)
        XCTAssertEqual(Theme.builtIn.typeface, .variable("Rubik-Light", weights: 300...900))
    }

    func testTheHostsThemeShowsAndIsReported() async {
        let host = FakeCustomizationHost()
        await host.answer([theme(paper)], revision: 3)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        XCTAssertTrue(customization.theme.fromHost)
        XCTAssertEqual(customization.theme.name, "Paper")
        XCTAssertEqual(customization.theme.colorScheme, .light)
        XCTAssertEqual(customization.theme.typeface, .variable("Inter-Regular", weights: 100...900))
        let reports = await reports(host)
        XCTAssertEqual(reports.count, 1)
        XCTAssertEqual(reports.first?["revision"] as? Int, 3)
        let slot = (reports.first?["slots"] as? [[String: Any]])?.first
        XCTAssertEqual(slot?["state"] as? String, "shown")
        XCTAssertEqual(slot?["item"] as? String, "acme.theme.paper")
    }

    func testABrokenThemeFallsBackAndSaysWhy() async {
        let host = FakeCustomizationHost()
        var broken = paper
        broken["color-accent"] = "tomato"
        await host.answer([theme(broken)], revision: 4)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        XCTAssertEqual(customization.theme, .builtIn)
        let slot = (await reports(host).first?["slots"] as? [[String: Any]])?.first
        XCTAssertEqual(slot?["state"] as? String, "fallback")
        XCTAssertTrue((slot?["detail"] as? String)?.contains("color-accent") == true)
    }

    func testAFontThisPhoneLacksIsReplacedWithRubik() async {
        let host = FakeCustomizationHost()
        await host.answer([theme(paper, font: "comic-sans")], revision: 5)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        XCTAssertTrue(customization.theme.fromHost)
        XCTAssertEqual(customization.theme.colorScheme, .light)
        XCTAssertEqual(customization.theme.typeface, Theme.builtIn.typeface)
        let slot = (await reports(host).first?["slots"] as? [[String: Any]])?.first
        XCTAssertEqual(slot?["state"] as? String, "shown")
        XCTAssertTrue((slot?["detail"] as? String)?.contains("comic-sans") == true)
    }

    func testTheThemeLastsARelaunchWithoutTheHost() async {
        let host = FakeCustomizationHost()
        await host.answer([theme(paper)], revision: 1)
        await Customization(host: host, folder: folder).refresh()

        let offline = FakeCustomizationHost()
        await offline.fail(.unreachable("no answer"))
        let relaunched = Customization(host: offline, folder: folder)
        XCTAssertEqual(relaunched.theme.name, "Paper")
        await relaunched.refresh()
        XCTAssertEqual(relaunched.theme.name, "Paper")
    }

    func testAnUnchangedAnswerIsNotFetchedOrReportedAgain() async {
        let host = FakeCustomizationHost()
        await host.answer([theme(paper)], revision: 2, etag: "\"r2\"")
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()
        await customization.refresh()

        let asked = await host.asked
        XCTAssertEqual(asked, [nil, "\"r2\""])
        let reports = await reports(host)
        XCTAssertEqual(reports.count, 1)
        XCTAssertEqual(customization.theme.name, "Paper")
    }

    func testEveryThemeFontHasAFace() {
        for id in Typeface.fontIds {
            let font = Typeface(fontId: id).uiFont(size: 17, weight: 400)
            XCTAssertEqual(font.pointSize, 17, id)
        }
        // Only system-ui means San Francisco: every other id has its own face.
        for id in Typeface.fontIds where id != "system-ui" {
            XCTAssertNotEqual(Typeface(fontId: id), .system(.default), id)
        }
        XCTAssertEqual(Typeface(fontId: "georgia"), .family("Georgia"))
        XCTAssertEqual(Typeface(fontId: "something-new"), .system(.default))
    }

    func testTheHostsVisualizerIsFetchedAndShown() async throws {
        let host = FakeCustomizationHost()
        let slot = await visualizer(
            [["kind": "canvas", "entry": "wave.js", "opacity": 0.5, "blend": "screen"]],
            files: [("wave.js", waveScript, "text/javascript")], host: host)
        await host.answer([theme(paper), slot], revision: 7)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        let fetched = await host.fetched
        XCTAssertEqual(fetched.count, 1)
        XCTAssertTrue(customization.visualizer.fromHost)
        XCTAssertEqual(customization.visualizer.name, "Wave")
        let layer = try XCTUnwrap(customization.visualizer.layers.first)
        XCTAssertEqual(layer.source, String(data: waveScript, encoding: .utf8))
        XCTAssertEqual(layer.opacity, 0.5)
        XCTAssertEqual(layer.blend, "screen")
        let slots = (await reports(host).last?["slots"] as? [[String: Any]]) ?? []
        let reported = slots.first { $0["slot"] as? String == "visualizer" }
        XCTAssertEqual(reported?["state"] as? String, "shown")

        // A relaunch shows it from the cache, without asking for the file again.
        let relaunched = Customization(host: host, folder: folder)
        XCTAssertEqual(relaunched.visualizer.name, "Wave")
        await relaunched.refresh()
        let fetchedAgain = await host.fetched
        XCTAssertEqual(fetchedAgain.count, 1)
    }

    func testAFileThatDoesntMatchItsHashIsNotShown() async {
        let host = FakeCustomizationHost()
        let slot = await visualizer(
            [["kind": "canvas", "entry": "wave.js"]], files: [("wave.js", waveScript, "text/javascript")],
            host: host)
        // The host serves other bytes under that hash.
        let hash = ((slot["files"] as? [[String: Any]])?.first?["sha256"] as? String)!
        await host.replace(hash, with: Data("export default { draw() { evil() } }".utf8))
        await host.answer([slot], revision: 8)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        XCTAssertFalse(customization.visualizer.fromHost)
        XCTAssertEqual(customization.visualizer, .builtIn)
    }

    func testABrokenVisualizerFallsBackAndSaysWhy() async {
        let host = FakeCustomizationHost()
        let slot = await visualizer(
            [["kind": "canvas", "entry": "wave.js", "blend": "url(javascript:alert(1))"]],
            files: [("wave.js", waveScript, "text/javascript")], host: host)
        await host.answer([slot], revision: 9)
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()

        XCTAssertEqual(customization.visualizer, .builtIn)
        let reported = (await reports(host).last?["slots"] as? [[String: Any]])?.first
        XCTAssertEqual(reported?["state"] as? String, "fallback")
        XCTAssertTrue((reported?["detail"] as? String)?.contains("blend") == true)
    }

    func testAVisualizerThatKeepsFailingIsReplacedUntilTheHostSendsAnother() async {
        let host = FakeCustomizationHost()
        let slot = await visualizer(
            [["kind": "canvas", "entry": "wave.js"]], files: [("wave.js", waveScript, "text/javascript")],
            host: host)
        await host.answer([slot], revision: 10, etag: "\"r10\"")
        let customization = Customization(host: host, folder: folder)
        await customization.refresh()
        XCTAssertTrue(customization.visualizer.fromHost)

        customization.visualizerFailed(reason: "timed out")
        XCTAssertEqual(customization.visualizer, .builtIn)
        await customization.refresh()
        XCTAssertEqual(customization.visualizer, .builtIn)
        // Give the report its turn.
        for _ in 0..<50 where await host.reports.count < 2 { try? await Task.sleep(for: .milliseconds(10)) }
        let reported = (await reports(host).last?["slots"] as? [[String: Any]])?.first
        XCTAssertEqual(reported?["state"] as? String, "failed")
        XCTAssertTrue((reported?["detail"] as? String)?.contains("timed out") == true)

        await host.answer([slot], revision: 11, etag: "\"r11\"")
        await customization.refresh()
        XCTAssertTrue(customization.visualizer.fromHost)
    }

    func testTheHelloSaysWhatThisAppRenders() throws {
        let body = try JSONEncoder().encode(DeviceHello(deviceName: "Phone", freeBytes: nil))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        let capabilities = try XCTUnwrap(json["capabilities"] as? [String: Any])
        XCTAssertEqual(capabilities["kinds"] as? NSDictionary, ["theme": [1], "visualizer": [1]])
        XCTAssertEqual(Set(capabilities["fonts"] as? [String] ?? []), Set(Typeface.fontIds))
    }
}
