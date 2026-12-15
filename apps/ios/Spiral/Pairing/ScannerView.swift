import AVFoundation
import SwiftUI

/// Why the scanner can't scan.
enum ScannerProblem: Equatable {
    /// The person turned camera access off for Spiral.
    case accessDenied
    case noCamera
}

/// A full-screen QR scanner. Calls `onCode` once with the first code it reads.
/// Without a way to scan it says why, in its own words, unless `onProblem` is
/// given, which takes that over.
struct ScannerView: UIViewControllerRepresentable {
    /// While paused it reads nothing, and takes the first code after.
    var paused = false
    var onProblem: ((ScannerProblem) -> Void)?
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> ScannerController {
        let controller = ScannerController()
        controller.onCode = onCode
        controller.onProblem = onProblem
        controller.paused = paused
        return controller
    }

    func updateUIViewController(_ controller: ScannerController, context: Context) {
        controller.paused = paused
    }
}

final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Void)?
    var onProblem: ((ScannerProblem) -> Void)?
    var paused = false
    private let session = AVCaptureSession()
    private let message = UILabel()
    private var done = false
    private var preview: AVCaptureVideoPreviewLayer?
    /// Keeps the preview upright as the device turns, which the preview
    /// doesn't do by itself (an iPad in landscape shows it on its side).
    private var rotation: AVCaptureDevice.RotationCoordinator?
    private var rotationObservation: NSKeyValueObservation?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        message.textColor = .white
        message.numberOfLines = 0
        message.textAlignment = .center
        message.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(message)
        NSLayoutConstraint.activate([
            message.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            message.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            message.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
        ])
        AVCaptureDevice.requestAccess(for: .video) { granted in
            DispatchQueue.main.async {
                granted ? self.configure() : self.report(.accessDenied)
            }
        }
    }

    private func configure() {
        guard let camera = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: camera),
              session.canAddInput(input)
        else {
            report(.noCamera)
            return
        }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]

        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        preview.frame = view.bounds
        view.layer.insertSublayer(preview, at: 0)
        self.preview = preview
        keepUpright(camera, preview)
        // `startRunning` blocks, so off the main thread. The session is thread-safe.
        let session = SendableCaptureSession(session)
        DispatchQueue.global(qos: .userInitiated).async { session.value.startRunning() }
    }

    private func keepUpright(_ camera: AVCaptureDevice, _ preview: AVCaptureVideoPreviewLayer) {
        let coordinator = AVCaptureDevice.RotationCoordinator(device: camera, previewLayer: preview)
        rotation = coordinator
        rotationObservation = coordinator.observe(
            \.videoRotationAngleForHorizonLevelPreview, options: [.initial, .new]
        ) { [weak self] coordinator, _ in
            let angle = coordinator.videoRotationAngleForHorizonLevelPreview
            Task { @MainActor in self?.rotatePreview(to: angle) }
        }
    }

    private func rotatePreview(to angle: CGFloat) {
        guard let connection = preview?.connection, connection.isVideoRotationAngleSupported(angle) else { return }
        connection.videoRotationAngle = angle
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        let session = SendableCaptureSession(session)
        DispatchQueue.global(qos: .userInitiated).async { session.value.stopRunning() }
    }

    private func report(_ problem: ScannerProblem) {
        if let onProblem {
            onProblem(problem)
            return
        }
        message.text = switch problem {
        case .accessDenied: String(localized: "Camera access is off. Turn it on for Spiral in Settings.")
        case .noCamera: String(localized: "There\u{2019}s no camera on this device.")
        }
    }

    /// AVFoundation calls this on the queue `configure` gave it, the main one.
    nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput objects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard let code = objects.compactMap({ $0 as? AVMetadataMachineReadableCodeObject }).first?.stringValue
        else { return }
        MainActor.assumeIsolated { found(code) }
    }

    private func found(_ code: String) {
        guard !done, !paused else { return }
        done = true
        onCode?(code)
    }
}

/// `AVCaptureSession` is documented as thread-safe (Apple starts and stops it
/// off the main thread in its own samples) but isn't marked `Sendable`.
private struct SendableCaptureSession: @unchecked Sendable {
    let value: AVCaptureSession
    init(_ value: AVCaptureSession) { self.value = value }
}
