import SwiftUI

/// Pairing with a computer, and the paired host: its status, connection check,
/// library and Forget host.
struct PairingView: View {
    @ObservedObject var model: PairingModel
    /// The paired host's library, once there is one.
    var session: LibrarySession?
    /// For the developer section's Show Welcome Again.
    var welcome: WelcomeFlow?
    @State private var pasted = ""
    @State private var scanning = false

    var body: some View {
        NavigationStack {
            Form {
                Section("Status") {
                    status
                    if let saved = model.saved {
                        LabeledContent("Host", value: saved.hostName)
                        LabeledContent("Addresses", value: saved.addresses.hosts.joined(separator: ", ")
                            + " : \(saved.addresses.port)")
                        LabeledContent("Device id", value: saved.deviceId)
                    } else {
                        Text("Not paired").foregroundStyle(.secondary)
                    }
                }

                if let session {
                    LibraryStatusSection(session: session)
                    DownloadsSection(downloads: session.downloadsModel)
                }

                Section("Code") {
                    TextField("Device name", text: $model.deviceName)
                        .accessibilityIdentifier("deviceName")
                    Button("Scan a code") { scanning = true }
                        .disabled(model.isBusy)
                    // Uses the code without showing it: it holds the pairing secret.
                    PasteButton(payloadType: String.self) { strings in
                        if let code = strings.first { Task { @MainActor in use(code) } }
                    }
                    .disabled(model.isBusy)
                    .accessibilityIdentifier("pasteCode")
                    TextField("Or paste spiral://…", text: $pasted, axis: .vertical)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.system(.footnote, design: .monospaced))
                        .accessibilityIdentifier("codeField")
                    Button("Use pasted code") {
                        use(pasted)
                        pasted = ""
                    }
                        .disabled(model.isBusy || pasted.isEmpty)
                        .accessibilityIdentifier("useCode")
                }

                if model.saved != nil {
                    Section {
                        Button("Check connection") { Task { await model.checkConnection() } }
                            .disabled(model.isBusy)
                        Button("Forget host", role: .destructive) { Task { await model.forget() } }
                            .disabled(model.isBusy)
                    }
                }

                #if DEBUG
                if let welcome {
                    Section {
                        Button("Show Welcome Again") {
                            withAnimation(.smooth(duration: 0.5)) { welcome.reset() }
                        }
                        .accessibilityIdentifier("showWelcome")
                    } header: {
                        Text(verbatim: "Developer")
                    } footer: {
                        Text(verbatim: "Plays the first-run welcome from the start. Keeps the pairing. Launch with -SpiralShowWelcome to show it on launch.")
                    }
                }
                #endif

                Section("Log") {
                    ForEach(Array(model.log.enumerated().reversed()), id: \.offset) { _, line in
                        Text(line)
                            .font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                    }
                }
            }
            .themedPage()
            .navigationTitle(model.saved == nil ? "Spiral" : "Computer")
        }
        .sheet(isPresented: $scanning) {
            ScannerView { code in
                scanning = false
                use(code)
            }
            .ignoresSafeArea()
        }
        .onAppear { model.startBrowsing() }
    }

    @ViewBuilder private var status: some View {
        switch model.phase {
        case .idle:
            if let saved = model.saved {
                Text("Paired with \(saved.hostName).")
            } else {
                Text("Scan the code from Settings › Devices on your computer.")
            }
        case .busy(let text):
            HStack { ProgressView(); Text(text) }
        case .waitingForConfirm(let text, let code):
            VStack(alignment: .leading, spacing: 8) {
                HStack { ProgressView(); Text(text).bold() }
                Text(code.map(String.init).joined(separator: " "))
                    .font(.system(size: 34, weight: .semibold, design: .monospaced))
                    .frame(maxWidth: .infinity)
                    .accessibilityLabel("Code: \(code.map(String.init).joined(separator: " "))")
                    .accessibilityIdentifier("checkCode")
            }
        case .succeeded(let text):
            Label(text, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
        case .failed(let text):
            Label(text, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red)
        }
    }

    private func use(_ code: String) {
        Task { await model.handle(code: code) }
    }
}
