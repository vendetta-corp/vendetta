import VendettaKit
import SwiftUI
import UIKit
import UserNotifications

@main
struct VendettaApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @Environment(\.scenePhase) private var phase
    @State private var computers: Computers
    @State private var playback = AudioPlayback()
    @AppStorage(Appearance.key) private var appearance = Appearance.system
    @AppStorage(RowSize.key) private var rowSize = RowSize.regular

    init() {
        Quiet.flattenBars()
        #if DEBUG
            // A simulator pairs with a worker on the same host over plain ws://.
            PairingLink.loopbackPlainText = true
        #endif
        let computers = Self.testComputers() ?? Computers(factory: URLSessionSocketFactory(), keychain: KeychainStore())
        _computers = State(initialValue: computers)
        AppDelegate.computers = computers
        if !Self.testing, !Self.hostsUnitTests {
            // Before the answer handler can connect: a launch with no active window is away,
            // until the scene's first active phase says otherwise.
            if UIApplication.shared.applicationState != .active { computers.model.launchedInBackground() }
            computers.installLiveAnswers()
        }
    }

    /// The in-process mock server's model under `-UITestScenario`; debug builds only.
    static func testComputers() -> Computers? {
        #if DEBUG
            UITestScenario.current?.makeComputers()
        #else
            nil
        #endif
    }

    /// Whether this launch runs against the mock server.
    static var testing: Bool {
        #if DEBUG
            UITestScenario.current != nil
        #else
            false
        #endif
    }

    /// Whether this launch hosts VendettaTests, which never ask the system for a permission.
    static var hostsUnitTests: Bool {
        ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
    }

    /// The app, or under `-UITestScenario liveactivity` the Live Activity views.
    @ViewBuilder private var root: some View {
        #if DEBUG
            if let gallery = LiveActivityGallery.current {
                gallery
            } else {
                // MUX_TYPE_SIZE=accessibility1 (a DynamicTypeSize case) draws at that text size in isim.
                RootView(computer: computers.model.chosen).transformEnvironment(\.dynamicTypeSize) { size in
                    let named = ProcessInfo.processInfo.environment["MUX_TYPE_SIZE"]
                    if let match = DynamicTypeSize.allCases.first(where: { "\($0)" == named }) { size = match }
                }
                // MUX_WIDTH=320 draws as wide as a small phone.
                .frame(maxWidth: ProcessInfo.processInfo.environment["MUX_WIDTH"].flatMap(Double.init).map { CGFloat($0) })
            }
        #else
            RootView(computer: computers.model.chosen)
        #endif
    }

    var body: some Scene {
        WindowGroup {
            root
                // Another computer's screens start afresh, with its own chats.
                .id(ObjectIdentifier(computers.model))
                .environment(computers.model)
                .environment(playback)
                .preferredColorScheme(appearance.scheme)
                .environment(\.rowSize, rowSize)
                .onAppear {
                    computers.unlock()
                    computers.model.start()
                }
                .onOpenURL { url in
                    computers.unlock()
                    // A pairing link always pairs, as when the server refused this device's token.
                    if let link = PairingLink(url.absoluteString) {
                        computers.model.pair(link, deviceName: UIDevice.current.name)
                    }
                }
        }
        .onChange(of: phase, initial: true) { _, phase in
            computers.unlock()
            computers.model.sceneChanged(phase)
            if Self.isForeground(phase), !Self.testing, !Self.hostsUnitTests {
                Task { await AppDelegate.requestNotificationsOnce() }
            }
        }
    }

    static func isForeground(_ phase: ScenePhase) -> Bool {
        switch phase {
        case .active: true
        case .inactive, .background: false
        @unknown default: false
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    @MainActor static var computers: Computers?
    /// The computer's the app shows.
    @MainActor static var model: AppModel? {
        computers?.unlock()
        return computers?.model
    }

    func applicationProtectedDataDidBecomeAvailable(_ application: UIApplication) { Self.computers?.unlock() }

    func application(
        _ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        let open = UNNotificationAction(identifier: "OPEN", title: "Answer", options: [.foreground])
        center.setNotificationCategories([
            UNNotificationCategory(identifier: "QUESTION", actions: [open], intentIdentifiers: [])
        ])
        // Hosting the unit tests, it never asks: the prompt outlives them and comes up over
        // the UI tests' first launch, whose background assertion then times out.
        // Nor on a launch with no window, a lock screen answer's: the scene asks once it is active.
        if !VendettaApp.testing, !VendettaApp.hostsUnitTests, application.applicationState != .background {
            Task { @MainActor in await Self.requestNotificationsOnce() }
        }
        return true
    }

    @MainActor private static var requested = false

    /// Once per run: asked at launch with a window, or at the first active one after a launch for a lock screen answer.
    @MainActor
    static func requestNotificationsOnce() async {
        guard !requested else { return }
        requested = true
        await requestNotifications()
    }

    @MainActor
    static func requestNotifications() async {
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])) ?? false
        if granted { UIApplication.shared.registerForRemoteNotifications() }
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        #if DEBUG
            let sandbox = true
        #else
            let sandbox = false
        #endif
        Task { @MainActor in Self.model?.registerPush(token: token, sandbox: sandbox) }
    }

    /// A clear push: its badge is already shown; the notices it names go.
    func application(
        _ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
        let clears = DeliveredNotices.parse(userInfo["clear"])
        guard !clears.isEmpty else { return .noData }
        let worker = userInfo["worker"] as? String
        DeliveredNotices.remove(clears) { $0 == worker }
        return .newData
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let content = notification.request.content
        let target = PushTarget(content.userInfo)
        // An agent's alert plays its own bundled sound, even from a muted chat.
        let alert = ((content.userInfo["aps"] as? [String: Any])?["sound"] as? String)?.hasPrefix("alert-") == true
        let title = content.title
        let body = content.body
        return await MainActor.run {
            Self.model?.presentPush(
                topic: target.topic, fleetKey: target.fleetKey, message: target.message, sender: target.sender, title: title, body: body, alert: alert) ?? [.banner, .list, .sound]
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        await MainActor.run { Self.model?.openPush(info) }
    }
}
