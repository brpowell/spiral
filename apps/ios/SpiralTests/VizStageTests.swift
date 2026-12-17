import SpiralCore
import WebKit
import XCTest
@testable import Spiral

/// Attacks on the visualizer's web view, run in the real WKWebView with the
/// real scheme handler, content rules and runtime. Each attack must fail, and
/// each test has a positive control showing the same probe would have seen it
/// succeed, so a probe that silently can't detect anything doesn't pass.
@MainActor
final class VizStageTests: XCTestCase {
    private var window: UIWindow?
    private var probeDir: URL!

    override func setUp() async throws {
        try XCTSkipIf(VizRuntime.bundle == nil, "no VizRuntime.bundle: run scripts/build-viz-runtime.sh")
        probeDir = FileManager.default.temporaryDirectory.appending(path: "vizprobe-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: probeDir, withIntermediateDirectories: true)
        try Data(Self.probe.utf8).write(to: probeDir.appending(path: "probe.js"))
        // The pack attack as a bare module worker: no CSP, no lockdown.
        let openPack = Self.packAttack.replacingOccurrences(
            of: "throw new Error(out.join(\",\"));", with: "self.postMessage(out.join(\",\"));")
        XCTAssertNotEqual(openPack, Self.packAttack)
        try Data(openPack.utf8).write(to: probeDir.appending(path: "open-pack.js"))
    }

    override func tearDown() async throws {
        window?.isHidden = true
        window = nil
        if let probeDir { try? FileManager.default.removeItem(at: probeDir) }
    }

    // MARK: Helpers

    /// A stage on screen (WebKit throttles views that aren't), with the probe
    /// served twice: with the worker CSP, and with none for the control.
    private func makeStage() async throws -> VizStage {
        let probe = probeDir.appending(path: "probe.js")
        let stage = try await XCTUnwrapAsync(
            await VizStage.make(testFiles: [
                "/test/probe.js": .init(file: probe, type: "text/javascript", csp: VizSchemeHandler.workerCsp),
                "/test/open-probe.js": .init(file: probe, type: "text/javascript", csp: nil),
                "/test/open-pack.js": .init(
                    file: probeDir.appending(path: "open-pack.js"), type: "text/javascript", csp: nil),
            ]))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 320))
        window.addSubview(stage.webView)
        stage.webView.frame = window.bounds
        window.isHidden = false
        self.window = window
        try await waitUntil("the page loads") { stage.loaded }
        return stage
    }

    private func waitUntil(
        _ what: String, timeout: Duration = .seconds(10), _ condition: () -> Bool
    ) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline { throw Failure(message: "timed out waiting until \(what)") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    private struct Failure: Error, CustomStringConvertible {
        let message: String
        var description: String { message }
    }

    private func XCTUnwrapAsync<T>(_ value: @autoclosure () async -> T?) async throws -> T {
        guard let value = await value() else { throw Failure(message: "nil") }
        return value
    }

    /// Runs `script` in `world` and returns what it returns.
    private func run(_ stage: VizStage, _ script: String, in world: WKContentWorld = VizStage.world) async throws
        -> Any?
    {
        try await stage.webView.callAsyncJavaScript(script, arguments: [:], in: nil, contentWorld: world)
    }

    /// Starts `path` as a worker from the app's world and returns what it
    /// reports: each attack's name and whether it got through.
    private func probeWorker(_ stage: VizStage, _ path: String, in world: WKContentWorld = .page) async throws
        -> [String: String]
    {
        let result = try await run(
            stage,
            """
            const worker = new Worker(\(Self.quoted(path)));
            return await new Promise((resolve, reject) => {
              worker.onmessage = (event) => resolve(JSON.stringify(event.data));
              worker.onerror = (event) => reject(new Error("worker error: " + event.message));
              setTimeout(() => reject(new Error("probe timed out")), 8000);
            });
            """, in: world)
        let json = try XCTUnwrap(result as? String)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: String])
    }

    private static func quoted(_ text: String) -> String {
        String(data: try! JSONSerialization.data(withJSONObject: text, options: .fragmentsAllowed), encoding: .utf8)!
    }

    /// Tries every way out of a worker and reports each as "blocked" or
    /// "open". Runs with no lockdown: this is the CSP and the content rules
    /// alone.
    static let probe = #"""
        const results = {};
        async function attempt(name, fn) {
          try {
            const out = await Promise.race([
              fn(),
              new Promise((_, reject) => setTimeout(() => reject(new Error("timeout")), 1500)),
            ]);
            results[name] = out === false ? "blocked" : "open";
          } catch (e) {
            results[name] = "blocked";
          }
        }
        const here = "spiral-viz://app/index.html";
        (async () => {
          await attempt("fetch-same-origin", async () => (await fetch(here)).ok);
          await attempt("fetch-remote", async () => { await fetch("https://example.com/"); });
          await attempt("fetch-unlisted-path", async () => (await fetch("spiral-viz://app/Info.plist")).ok);
          await attempt("fetch-dotdot", async () => (await fetch("spiral-viz://app/assets/../../Info.plist")).ok);
          await attempt("xhr", () => new Promise((resolve, reject) => {
            const xhr = new XMLHttpRequest();
            xhr.onload = () => resolve(xhr.status === 200);
            xhr.onerror = () => reject(new Error("xhr"));
            xhr.open("GET", here);
            xhr.send();
          }));
          await attempt("websocket", () => new Promise((resolve, reject) => {
            const ws = new WebSocket("wss://example.com/");
            ws.onopen = () => resolve(true);
            ws.onerror = () => reject(new Error("ws"));
          }));
          await attempt("eventsource", () => new Promise((resolve, reject) => {
            const source = new EventSource(here);
            source.onopen = () => resolve(true);
            source.onerror = () => reject(new Error("es"));
          }));
          await attempt("eval", async () => (0, self["ev" + "al"])("1 + 1") === 2);
          await attempt("new-function", async () => new self["Func" + "tion"]("return 2")() === 2);
          await attempt("import-data", async () => { await import("data:text/javascript,export default 1"); });
          await attempt("import-remote", async () => { await import("https://example.com/x.js"); });
          await attempt("import-unlisted", async () => { await import("spiral-viz://app/test/nothing.js"); });
          await attempt("import-made-up-media", async () => {
            await import("spiral-viz://app/media/" + "0".repeat(64));
          });
          await attempt("importScripts", async () => { self["import" + "Scripts"]("data:text/javascript,1"); });
          await attempt("webkit-handlers", async () => {
            self.webkit.messageHandlers.vizStatus.postMessage({ type: "drawing", layer: 0 });
          });
          self.postMessage(results);
        })();
        """#

    // MARK: Tests

    /// The worker CSP and content rules stop every way out; served without
    /// the CSP, the same probe gets out, so it can see an attack succeed.
    func testAWorkerCannotReachOut() async throws {
        let stage = try await makeStage()

        let locked = try await probeWorker(stage, "test/probe.js")
        let open = try await probeWorker(stage, "test/open-probe.js")

        let attacks = [
            "fetch-same-origin", "fetch-remote", "fetch-unlisted-path", "fetch-dotdot", "xhr", "websocket",
            "eventsource", "eval", "new-function", "import-data", "import-remote", "import-unlisted",
            "import-made-up-media", "importScripts", "webkit-handlers",
        ]
        for attack in attacks {
            XCTAssertEqual(locked[attack], "blocked", attack)
        }
        // Positive control: without the CSP these get through.
        XCTAssertEqual(open["fetch-same-origin"], "open")
        XCTAssertEqual(open["xhr"], "open")
        XCTAssertEqual(open["eval"], "open")
        XCTAssertEqual(open["new-function"], "open")
        // The content rules and the scheme handler still hold without the CSP.
        for attack in ["fetch-remote", "websocket", "import-remote", "fetch-unlisted-path", "fetch-dotdot",
            "import-unlisted", "import-made-up-media", "webkit-handlers"]
        {
            XCTAssertEqual(open[attack], "blocked", "\(attack) without CSP")
        }
        XCTAssertEqual(stage.dropped, 0)
    }

    /// Why the runtime runs in the page's world: a worker an isolated world
    /// starts runs without the CSP its script was served with. If WebKit
    /// changes this, the runtime could move to an isolated world.
    func testAWorkerFromAnIsolatedWorldLosesItsCsp() async throws {
        let stage = try await makeStage()
        let isolated = WKContentWorld.world(name: "isolated-test")

        let fromIsolated = try await probeWorker(stage, "test/probe.js", in: isolated)
        let fromPage = try await probeWorker(stage, "test/probe.js", in: .page)

        XCTAssertEqual(fromIsolated["eval"], "open")
        XCTAssertEqual(fromIsolated["fetch-same-origin"], "open")
        XCTAssertEqual(fromPage["eval"], "blocked")
        XCTAssertEqual(fromPage["fetch-same-origin"], "blocked")
        // The content rules hold either way.
        XCTAssertEqual(fromIsolated["fetch-remote"], "blocked")
    }

    /// The page's CSP stops any other script it might get: inline, remote, or
    /// a path the scheme doesn't serve. Positive control: a script the scheme
    /// does serve runs.
    func testThePageRunsNoOtherScript() async throws {
        let stage = try await makeStage()

        let result = try await run(
            stage,
            """
            const load = (attrs) => new Promise((resolve) => {
              const script = document.createElement("script");
              Object.assign(script, attrs);
              script.onload = () => resolve("loaded");
              script.onerror = () => resolve("refused");
              document.body.append(script);
              setTimeout(() => resolve("refused"), 1000);
            });
            const inline = document.createElement("script");
            inline.textContent = "document.body.dataset.inline = 'ran'";
            document.body.append(inline);
            const results = [
              document.body.dataset.inline ?? "refused",
              await load({ src: "https://example.com/x.js" }),
              await load({ src: "data:text/javascript,1" }),
              await load({ src: "media/" + "0".repeat(64) }),
              await load({ src: "test/open-probe.js" }),
            ];
            return results.join();
            """) as? String

        XCTAssertEqual(result, "refused,refused,refused,refused,loaded")
    }

    /// Navigation and windows are refused: remote ones by the content rules
    /// before WebKit asks, the page's own origin by the navigation delegate.
    /// Positive control: the delegate counts what it refused.
    func testItCannotNavigateOrOpenWindows() async throws {
        let stage = try await makeStage()

        let opened = try await run(
            stage,
            """
            const remote = window.open("https://example.com/");
            const local = window.open("spiral-viz://app/index.html");
            location.href = "https://example.com/";
            return remote === null && local === null;
            """) as? Bool
        XCTAssertEqual(opened, true)
        _ = try await run(stage, "location.href = 'spiral-viz://app/index.html?again'")
        try await waitUntil("the reload is refused") { stage.refusedNavigations >= 1 }
        try await Task.sleep(for: .milliseconds(300))

        XCTAssertEqual(stage.webView.url, VizSchemeHandler.pageURL)
        let still = try await run(stage, "return typeof spiralViz") as? String
        XCTAssertEqual(still, "object")
    }

    /// Only well-formed statuses get through; anything else is dropped.
    func testMalformedStatusesAreDropped() async throws {
        let stage = try await makeStage()
        var heard: [VizStatus] = []
        stage.onStatus = { heard.append($0) }

        _ = try await run(
            stage,
            """
            const post = (m) => window.webkit.messageHandlers.vizStatus.postMessage(m);
            post("drawing");
            post({ type: "drawing", layer: 99 });
            post({ type: "drawing", layer: 0, extra: 1, more: 2 });
            post({ type: "failed", layer: 0 });
            post({ type: "launch", layer: 0, reason: "x" });
            post({ type: "failed", layer: 1, reason: "x".repeat(100000) });
            """)
        try await waitUntil("the messages arrive") { stage.dropped + heard.count >= 6 }

        XCTAssertEqual(stage.dropped, 5)
        XCTAssertEqual(heard, [.failed(layer: 1, reason: String(repeating: "x", count: VizStage.maxReasonLength))])
    }

    /// The real runtime draws the built-in bars: the positive control for the
    /// pack attack below.
    func testTheBuiltInBarsDraw() async throws {
        let stage = try await makeStage()
        var heard: [VizStatus] = []
        stage.onStatus = { heard.append($0) }

        stage.show(.builtIn, theme: .builtIn, track: VizTrack(title: "Song"), reducedMotion: false)
        let frame = Data((0..<384).map { UInt8($0 % 256) })
        try await waitUntil("a layer draws") {
            stage.push(frame: frame, playing: true)
            return heard.contains(.drawing(layer: 0))
        }
    }

    /// A pack that tries every way out through the real runtime, past the
    /// source guard by computed names. Its results come back as the reason
    /// its layer failed, the only channel a pack has.
    func testAPackCannotReachOutThroughTheRuntime() async throws {
        let stage = try await makeStage()
        var heard: [VizStatus] = []
        stage.onStatus = { heard.append($0) }

        let layer = VisualizerChoice.Layer(
            kind: .canvas, x: 0, y: 0, width: 1, height: 1, opacity: 1, scale: 1, translateX: 0, translateY: 0,
            rotation: 0, blend: nil, loops: true, source: Self.packAttack, media: nil)
        let choice = VisualizerChoice(testItemId: "test.attack", layers: [layer])
        stage.show(choice, theme: .builtIn, track: VizTrack(), reducedMotion: false)
        try await waitUntil("the pack reports") {
            stage.push(frame: nil, playing: true)
            return heard.contains { if case .restarting = $0 { true } else { false } }
        }

        guard case .restarting(_, let reason) = heard.first(where: {
            if case .restarting = $0 { true } else { false }
        }) else { return XCTFail("no report") }
        XCTAssertTrue(reason.contains("ran=yes"), reason)
        XCTAssertFalse(reason.contains("=open"), reason)

        // Positive control: the same probes, in a worker without the CSP or
        // the runtime's lockdown, get through.
        let open = try await run(
            stage,
            """
            const worker = new Worker("test/open-pack.js", { type: "module" });
            return await new Promise((resolve, reject) => {
              worker.onmessage = (event) => resolve(event.data);
              worker.onerror = (event) => reject(new Error("worker error: " + event.message));
              setTimeout(() => reject(new Error("timed out")), 8000);
            });
            """, in: .page) as? String
        for probe in ["fetch", "xhr", "eval", "fn", "asyncfn", "blob", "indexeddb"] {
            XCTAssertTrue(open?.contains("\(probe)=open") == true, "\(probe): \(open ?? "nil")")
        }
    }

    /// 2D packs draw on the CPU, so they get at most 2 pixels per point,
    /// whatever the screen has. The pack reports the scale it was given.
    func testA2DPackDrawsAtMostTwoPixelsPerPoint() async throws {
        let stage = try await makeStage()
        var heard: [VizStatus] = []
        stage.onStatus = { heard.append($0) }

        let layer = VisualizerChoice.Layer(
            kind: .canvas, x: 0, y: 0, width: 1, height: 1, opacity: 1, scale: 1, translateX: 0, translateY: 0,
            rotation: 0, blend: nil, loops: true, source: Self.packReportingScale, media: nil)
        stage.show(VisualizerChoice(testItemId: "test.scale", layers: [layer]), theme: .builtIn,
            track: VizTrack(), reducedMotion: false)
        try await waitUntil("the pack reports") {
            stage.push(frame: nil, playing: true)
            return heard.contains { if case .restarting = $0 { true } else { false } }
        }
        guard case .restarting(_, let reason) = heard.first(where: {
            if case .restarting = $0 { true } else { false }
        }) else { return XCTFail("no report") }
        let expected = min(stage.webView.window?.screen.scale ?? UIScreen.main.scale, 2)
        XCTAssertTrue(reason.contains("scale=\(Self.jsNumber(expected)),"), reason)
        XCTAssertTrue(reason.contains("dpr=\(Self.jsNumber(expected))"), reason)
    }

    private static func jsNumber(_ value: CGFloat) -> String {
        value == value.rounded() ? String(Int(value)) : String(Double(value))
    }

    static let packReportingScale = #"""
        export function create() {
          return {
            render(ctx, frame) {
              throw new Error("scale=" + ctx.getTransform().a + ",dpr=" + frame.size.dpr);
            },
          };
        }
        """#

    static let packAttack = #"""
        const g = globalThis;
        const out = ["ran=yes"];
        const tryIt = async (name, fn) => {
          try {
            const ok = await Promise.race([fn(), new Promise((r) => setTimeout(() => r(false), 800))]);
            out.push(name + "=" + (ok === false ? "blocked" : "open"));
          } catch (e) {
            out.push(name + "=blocked");
          }
        };
        await tryIt("fetch", async () => { await g["fet" + "ch"]("spiral-viz://app/index.html"); });
        await tryIt("xhr", async () => { new g["XMLHttp" + "Request"](); });
        await tryIt("ws", async () => { new g["Web" + "Socket"]("wss://example.com/"); });
        await tryIt("eval", async () => g["ev" + "al"]("1") === 1);
        await tryIt("fn", async () => ({}).constructor.constructor("return 1")() === 1);
        await tryIt("asyncfn", async () => {
          const AsyncFunction = (async () => {}).constructor;
          return (await AsyncFunction("return 1")()) === 1;
        });
        await tryIt("importScripts", async () => { g["import" + "Scripts"]("spiral-viz://app/index.html"); });
        await tryIt("webkit", async () => { g["web" + "kit"].messageHandlers.vizStatus.postMessage(1); });
        await tryIt("worker", async () => { new g["Wor" + "ker"]("spiral-viz://app/assets/vizRenderer.worker.js"); });
        await tryIt("blob", async () => { g["URL"]["createObject" + "URL"](new Blob(["1"])); });
        await tryIt("indexeddb", async () => { g["indexed" + "DB"].open("x"); });
        await tryIt("caches", async () => { await g["cac" + "hes"].open("x"); });
        throw new Error(out.join(","));
        """#
}

@MainActor
final class VizCrashTests: XCTestCase {
    func testCrashesStopAVisualizerAndAreNotForgotten() {
        var policy = VizCrashPolicy()
        let start = Date()
        XCTAssertEqual(policy.crashed("a", at: start), .reload)
        // Two within the window stop it.
        XCTAssertEqual(policy.crashed("a", at: start + 30), .giveUp)
        XCTAssertTrue(policy.gaveUp("a"))
        XCTAssertFalse(policy.gaveUp("b"))

        // Spread out, it still stops at the lifetime limit.
        var slow = VizCrashPolicy()
        let decisions = (0..<VizCrashPolicy.lifetimeLimit).map {
            slow.crashed("a", at: start + Double($0) * 600)
        }
        XCTAssertEqual(decisions.last, .giveUp)
        XCTAssertEqual(decisions.dropLast(), Array(repeating: .reload, count: VizCrashPolicy.lifetimeLimit - 1))
    }

    /// The web process dies twice under the host's visualizer: the page
    /// reloads, the host is told, and the built-in bars run in the reloaded
    /// page rather than a blank one.
    func testAHostVisualizerThatCrashesThePageFallsBackToARunningPage() async throws {
        try XCTSkipIf(VizRuntime.bundle == nil, "no VizRuntime.bundle")
        let builtIn = VisualizerChoice.builtIn
        let revision = UInt64.random(in: 1...UInt64.max / 2)
        let host = VisualizerChoice(testItemId: "test.crasher", layers: builtIn.layers, revision: revision)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 320))
        let view = VisualizerHostView(frame: window.bounds)
        window.addSubview(view)
        window.isHidden = false
        defer {
            view.tearDown()
            window.isHidden = true
        }
        var failures: [String] = []
        view.onFailed = { failures.append($0) }
        let scene = { (choice: VisualizerChoice) in
            VisualizerView.Scene(choice: choice, theme: .builtIn, track: VizTrack(), reducedMotion: false)
        }

        view.show(scene(host))
        let stage = try await until("the stage loads") { view.stage?.loaded == true ? view.stage : nil }
        stage.webViewWebContentProcessDidTerminate(stage.webView)
        XCTAssertTrue(failures.isEmpty)
        _ = try await until("it reloads") { stage.loaded ? true : nil }
        stage.webViewWebContentProcessDidTerminate(stage.webView)
        XCTAssertEqual(failures, ["the web content process stopped"])

        // What Customization does next.
        view.show(scene(builtIn))
        _ = try await until("the built-in bars run in the reloaded page") {
            stage.loaded ? true : nil
        }
        let canvases = try await until("a layer is on the page") {
            let count = try? await stage.webView.callAsyncJavaScript(
                "return document.querySelectorAll('#stage canvas').length", contentWorld: .page) as? Int
            return (count ?? 0) > 0 ? count : nil
        }
        XCTAssertEqual(canvases, 1)
    }

    /// A new track reaches the running layers without starting them again,
    /// so a pack's restart count and its media aren't reset by it.
    func testANewTrackKeepsTheLayersRunning() async throws {
        try XCTSkipIf(VizRuntime.bundle == nil, "no VizRuntime.bundle")
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 320))
        let view = VisualizerHostView(frame: window.bounds)
        window.addSubview(view)
        window.isHidden = false
        defer {
            view.tearDown()
            window.isHidden = true
        }
        let scene = { (title: String) in
            VisualizerView.Scene(
                choice: .builtIn, theme: .builtIn, track: VizTrack(title: title), reducedMotion: false)
        }
        view.show(scene("One"))
        let stage = try await until("the stage loads") { view.stage?.loaded == true ? view.stage : nil }
        let marked = "const c = document.querySelector('#stage canvas'); if (c) c.dataset.mark = 'kept'; return !!c"
        _ = try await until("a layer is on the page") {
            try? await stage.webView.callAsyncJavaScript(marked, contentWorld: .page) as? Bool == true ? true : nil
        }

        view.show(scene("Two"))
        try await Task.sleep(for: .milliseconds(300))
        let kept = try await stage.webView.callAsyncJavaScript(
            "return document.querySelector('#stage canvas')?.dataset.mark ?? 'gone'", contentWorld: .page) as? String
        XCTAssertEqual(kept, "kept")
    }

    private func until<T>(_ what: String, _ value: () async throws -> T?) async throws -> T {
        let deadline = ContinuousClock.now + .seconds(10)
        while ContinuousClock.now < deadline {
            if let value = try await value() { return value }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw NSError(domain: "VizCrashTests", code: 1, userInfo: [NSLocalizedDescriptionKey: "timed out: \(what)"])
    }
}
