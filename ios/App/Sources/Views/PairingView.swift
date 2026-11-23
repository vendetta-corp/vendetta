import AVFoundation
import VendettaKit
import SwiftUI
import VisionKit

struct PairingView: View {
    @Environment(AppModel.self) private var model
    @State private var scanning = false
    @State private var server = ""
    @State private var code = ""
    @State private var connecting = false
    /// The server field, under "Another server…": open on its own when this
    /// device has paired with none, since a code alone names no server.
    @State private var otherServer = false

    private var showServer: Bool { otherServer || model.server == nil }

    /// A pasted link carries its server; a bare code takes the typed one, or this device's last.
    private var entered: PairingLink? {
        PairingLink.entered(code: code, server: showServer ? server : "", last: model.server)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(spacing: 12) {
                        Image(systemName: "rectangle.connected.to.line.below")
                            .font(.system(size: 48, weight: .light))
                            .foregroundStyle(Quiet.ink2)
                            .symbolEffect(.pulse, isActive: connecting)
                        Text("Pair with Vendetta")
                            .font(Quiet.Fonts.title)
                            .foregroundStyle(Quiet.ink)
                        // Most who pair were given a code; the command is for whoever set Vendetta up.
                        Text("Ask whoever set up Vendetta for you for a pairing link or code.")
                            .font(Quiet.Fonts.rowSecondary)
                            .foregroundStyle(Quiet.muted)
                            .multilineTextAlignment(.center)
                        DisclosureGroup("Set it up yourself") {
                            Text("On the computer running Vendetta, run `vendetta app pair`, then scan the code.")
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
                    TextField("Pairing code or link", text: $code)
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                        .accessibilityIdentifier("code")
                    DisclosureGroup(isExpanded: Binding(get: { showServer }, set: { otherServer = $0 })) {
                        TextField("Server, e.g. vendetta.tailnet.ts.net", text: $server)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .textContentType(.URL)
                            .accessibilityIdentifier("server")
                    } label: {
                        // On the label alone: on the group it would name the field inside too.
                        Text(model.server.map { "Another server… (now \($0.host() ?? ""))" } ?? "Server")
                            .foregroundStyle(Quiet.muted)
                            .accessibilityIdentifier("another-server")
                    }
                    Button("Pair") { pair(entered) }
                        .disabled(entered == nil || connecting)
                        .accessibilityIdentifier("pair")
                }
                if let error = model.pairingError {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Quiet.alarm)
                    }
                }
            }
            .navigationTitle("Vendetta")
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
            model.pairingError = "That isn't a Vendetta pairing code."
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
