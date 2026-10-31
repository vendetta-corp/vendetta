import SwiftUI
import UIKit

/// While the screen it is in shows on top, only the Back button leaves it:
/// the navigation's swipes back, and a split view's swipe to show its
/// sidebar, are off, and come back as soon as it stops showing on top, so a
/// screen pushed over it still swipes back to it. It acts when its screen has
/// appeared and as it starts to disappear, never during a swipe back to it.
/// A swipe back that starts anyway while the screen is on top is cancelled.
struct NoBackSwipe: UIViewControllerRepresentable {
    func makeUIViewController(context: Context) -> Controller { Controller() }

    func updateUIViewController(_ controller: Controller, context: Context) {}

    final class Controller: UIViewController {
        /// What was turned off, and how it was.
        private var swipes: [(recognizer: UIGestureRecognizer, enabled: Bool)] = []
        private var sidebar: (split: UISplitViewController, gesture: Bool)?

        override func loadView() { view = Guard() }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            guard swipes.isEmpty, sidebar == nil else { return }
            if let navigation = navigationController {
                for recognizer in Guard.swipes(of: navigation) {
                    swipes.append((recognizer, recognizer.isEnabled))
                    recognizer.isEnabled = false
                }
            }
            if let split = splitViewController {
                sidebar = (split, split.presentsWithGesture)
                split.presentsWithGesture = false
            }
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            for swipe in swipes { swipe.recognizer.isEnabled = swipe.enabled }
            swipes = []
            if let sidebar { sidebar.split.presentsWithGesture = sidebar.gesture }
            sidebar = nil
        }
    }

    /// Cancels a swipe back that begins while its screen is the navigation's top one.
    final class Guard: UIView {
        private weak var navigation: UINavigationController?
        /// The screen it is in: the navigation's child that holds it.
        private weak var screen: UIViewController?
        private var watched: [UIGestureRecognizer] = []

        static func swipes(of navigation: UINavigationController) -> [UIGestureRecognizer] {
            var recognizers = [navigation.interactivePopGestureRecognizer]
            if #available(iOS 26.0, *) { recognizers.append(navigation.interactiveContentPopGestureRecognizer) }
            return recognizers.compactMap { $0 }
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            for recognizer in watched { recognizer.removeTarget(self, action: #selector(swiped)) }
            watched = []
            guard window != nil else { return }
            var responder: UIResponder? = self
            var screen: UIViewController?
            while let current = responder, !(current is UINavigationController) {
                if let controller = current as? UIViewController { screen = controller }
                responder = current.next
            }
            guard let navigation = responder as? UINavigationController else { return }
            self.navigation = navigation
            self.screen = screen
            watched = Self.swipes(of: navigation)
            for recognizer in watched { recognizer.addTarget(self, action: #selector(swiped)) }
        }

        @objc private func swiped(_ recognizer: UIGestureRecognizer) {
            guard recognizer.state == .began, let navigation, let screen, navigation.topViewController === screen else { return }
            recognizer.isEnabled = false
            recognizer.isEnabled = true
        }
    }
}
