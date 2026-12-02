import SwiftUI

struct ContentView: View {
    @StateObject private var model = PairingModel()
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

                Section("Code") {
                    TextField("Device name", text: $model.deviceName)
                        .accessibilityIdentifier("deviceName")
                    Button("Scan a code") { scanning = true }
                        .disabled(model.isBusy)
                    TextField("Or paste spiral://…", text: $pasted, axis: .vertical)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.system(.footnote, design: .monospaced))
                        .accessibilityIdentifier("codeField")
                    Button("Use pasted code") { use(pasted) }
                        .disabled(model.isBusy || pasted.isEmpty)
                        .accessibilityIdentifier("useCode")
                }

                if model.saved != nil {
                    Section {
                        Button("Check connection") { Task { await model.checkConnection() } }
                            .disabled(model.isBusy)
                        Button("Forget host", role: .destructive) { model.forget() }
                            .disabled(model.isBusy)
                    }
                }

                Section("Log") {
                    ForEach(Array(model.log.enumerated().reversed()), id: \.offset) { _, line in
                        Text(line)
                            .font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                    }
                }
            }
            .navigationTitle("Spiral Pair")
        }
        .sheet(isPresented: $scanning) {
            ScannerView { code in
                scanning = false
                use(code)
            }
            .ignoresSafeArea()
        }
        .onOpenURL { url in use(url.absoluteString) }
        .onAppear { model.startBrowsing() }
    }

    @ViewBuilder private var status: some View {
        switch model.phase {
        case .idle:
            Text("Scan the code from Settings › Devices on your computer.")
        case .busy(let text):
            HStack { ProgressView(); Text(text) }
        case .waitingForConfirm(let text):
            HStack { ProgressView(); Text(text).bold() }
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

@main
struct SpiralPairApp: App {
    var body: some Scene {
        WindowGroup { ContentView() }
    }
}
