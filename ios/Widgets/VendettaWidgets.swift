import ActivityKit
import LiveActivity
import SwiftUI
import WidgetKit

/// Vendetta's Live Activities: the status of the owner's agents and an
/// agent's own, both `VendettaActivity`, started and updated by the server's
/// pushes. The views are LiveActivity's, which the app draws too. Beside them,
/// the Home Screen pins widget (HomePinsWidget).
@main
struct VendettaWidgets: WidgetBundle {
    var body: some Widget {
        VendettaLiveActivity()
        HomePinsWidget()
    }
}

struct VendettaLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: VendettaActivity.self) { context in
            let presentation = LivePresentation(kind: context.attributes.kind, content: context.state)
            Group {
                if context.attributes.kind == .command {
                    LiveCommandView(content: context.state) { action, muted in CommandButton(action: action, muted: muted) }
                } else {
                    LiveLockScreenView(kind: context.attributes.kind, content: context.state)
                }
            }
            // The system's own material, legible over any wallpaper.
            .activityBackgroundTint(nil)
            .activitySystemActionForegroundColor(LiveTone.color(presentation.tone))
            .widgetURL(context.attributes.kind == .command ? URL(string: "vendetta://command") : context.state.link)
        } dynamicIsland: { context in
            let kind = context.attributes.kind
            let content = context.state
            let presentation = LivePresentation(kind: kind, content: content)
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { if kind != .command { LiveExpandedLeading(kind: kind, content: content) } }
                DynamicIslandExpandedRegion(.trailing) { if kind != .command { LiveExpandedTrailing(kind: kind, content: content) } }
                DynamicIslandExpandedRegion(.center) { if kind != .command { LiveExpandedCenter(kind: kind, content: content) } }
                DynamicIslandExpandedRegion(.bottom) {
                    if kind == .command {
                        LiveCommandView(content: content, island: true) { action, muted in
                            CommandButton(action: action, muted: muted, island: true)
                        }
                    } else {
                        LiveExpandedBottom(kind: kind, content: content)
                    }
                }
            } compactLeading: {
                LiveCompactLeading(kind: kind, content: content)
            } compactTrailing: {
                LiveCompactTrailing(kind: kind, content: content)
            } minimal: {
                LiveMinimal(kind: kind, content: content)
            }
            .keylineTint(LiveTone.island(presentation.tone))
            .widgetURL(content.link)
        }
    }
}

/// A command mode button: its intent runs in the app, even from the lock screen.
struct CommandButton: View {
    let action: LiveCommand.Action
    let muted: Bool
    var island = false

    var body: some View {
        #if !targetEnvironment(simulator)
            Button(intent: CommandLineIntent(action)) {
                LiveCommandLabel(action, muted: muted, island: island)
            }
            .buttonStyle(.plain)
        #else
            LiveCommandLabel(action, muted: muted, island: island)
        #endif
    }
}
