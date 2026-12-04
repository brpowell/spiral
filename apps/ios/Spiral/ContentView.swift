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
                        Button("Forget host", role: .destructive) { Task { await model.forget() } }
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
            .navigationTitle("Spiral")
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
            Text("Scan the code from Settings › Devices on your computer.")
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

@main
struct SpiralApp: App {
    var body: some Scene {
        WindowGroup { ContentView() }
    }
}
