import AppKit
import WebKit

// Loads a local page in WKWebView and prints the result of a JS expression
// (default: the spec text `page.js` writes). See `build-page.mjs`.
let args = CommandLine.arguments
let url = URL(fileURLWithPath: args[1])
let expr = args.count > 2 ? args[2] : "document.getElementById('out').textContent"

class Loader: NSObject, WKNavigationDelegate {
    let view = WKWebView(frame: .init(x: 0, y: 0, width: 800, height: 600))
    func start() {
        view.navigationDelegate = self
        view.loadFileURL(url, allowingReadAccessTo: url.deletingLastPathComponent())
    }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        webView.evaluateJavaScript(expr) { value, error in
            if let error { FileHandle.standardError.write("\(error)\n".data(using: .utf8)!); exit(1) }
            print(value as? String ?? "\(value ?? "nil")")
            exit(0)
        }
    }
}
let app = NSApplication.shared
let loader = Loader()
loader.start()
app.run()
