import AVFoundation
import MuxscopeKit
import SwiftUI
import VisionKit

struct PairingView: View {
    @Environment(AppModel.self) private var model
    @State private var scanning = false
    @State private var server = ""
    @State private var code = ""
    @State private var connecting = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(spacing: 12) {
                        Image(systemName: "rectangle.connected.to.line.below")
                            .font(.system(size: 48, weight: .light))
                            .foregroundStyle(Quiet.ink2)
                            .symbolEffect(.pulse, isActive: connecting)
                        Text("Pair with Muxscope")
                            .font(Quiet.Fonts.title)
                            .foregroundStyle(Quiet.ink)
                        // Most who pair were given a code; the command is for whoever set Muxscope up.
                        Text("Ask whoever set up Muxscope for you for a pairing link or code.")
                            .font(Quiet.Fonts.rowSecondary)
                            .foregroundStyle(Quiet.muted)
                            .multilineTextAlignment(.center)
                        DisclosureGroup("Set it up yourself") {
                            Text("On the computer running Muxscope, run `muxscope-messaging app pair`, then scan the code.")
                                .font(Quiet.Fonts.meta)
                                .foregroundStyle(Quiet.muted)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .font(Quiet.Fonts.rowSecondary)
                        .accessibilityIdentifier("pair-yourself")
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                    .listRowBackground(Color.clear)
                }
                Section {
                    Button {
                        scanning = true
                    } label: {
                        Label("Scan pairing code", systemImage: "qrcode.viewfinder")
                    }
                    .disabled(!DataScannerViewController.isSupported)
                    .accessibilityIdentifier("scan")
                }
                Section("Or enter it") {
                    TextField("Server, e.g. arch.tailnet.ts.net:8743", text: $server)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .textContentType(.URL)
                        .accessibilityIdentifier("server")
                    TextField("Pairing code", text: $code)
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                        .accessibilityIdentifier("code")
                    Button("Pair") { pair(PairingLink(server: server, code: code)) }
                        .disabled(PairingLink(server: server, code: code) == nil || connecting)
                        .accessibilityIdentifier("pair")
                }
                if let error = model.pairingError {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Quiet.alarm)
                    }
                }
            }
            .navigationTitle("Muxscope")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $scanning) {
                ScannerSheet { text in
                    scanning = false
                    pair(PairingLink(text))
                }
                .ignoresSafeArea()
            }
            .onChange(of: model.pairingError) { _, error in
                if error != nil {
                    connecting = false
                    Haptics.error()
                }
            }
        }
    }

    private func pair(_ link: PairingLink?) {
        guard let link else {
            model.pairingError = "That isn't a Muxscope pairing code."
            return
        }
        connecting = true
        model.pair(link, deviceName: UIDevice.current.name)
    }
}

struct ScannerSheet: UIViewControllerRepresentable {
    var found: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])], qualityLevel: .balanced,
            isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ controller: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let found: (String) -> Void
        var done = false

        init(found: @escaping (String) -> Void) { self.found = found }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for item in items {
                if case .barcode(let code) = item, let value = code.payloadStringValue,
                    PairingLink(value) != nil, !done
                {
                    done = true
                    scanner.stopScanning()
                    Haptics.success()
                    found(value)
                }
            }
        }
    }
}
