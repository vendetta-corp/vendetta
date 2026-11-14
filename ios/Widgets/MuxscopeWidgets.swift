import ActivityKit
import LiveActivity
import SwiftUI
import WidgetKit

/// Muxscope's Live Activities: the status of the owner's agents and an
/// agent's own, both `MuxscopeActivity`, started and updated by the server's
/// pushes. The views are LiveActivity's, which the app draws too.
@main
struct MuxscopeWidgets: WidgetBundle {
    var body: some Widget {
        MuxscopeLiveActivity()
    }
}

struct MuxscopeLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: MuxscopeActivity.self) { context in
            let presentation = LivePresentation(kind: context.attributes.kind, content: context.state)
            LiveLockScreenView(kind: context.attributes.kind, content: context.state)
                // The system's own material, legible over any wallpaper.
                .activityBackgroundTint(nil)
                .activitySystemActionForegroundColor(LiveTone.color(presentation.tone))
                .widgetURL(context.state.link)
        } dynamicIsland: { context in
            let kind = context.attributes.kind
            let content = context.state
            let presentation = LivePresentation(kind: kind, content: content)
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { LiveExpandedLeading(kind: kind, content: content) }
                DynamicIslandExpandedRegion(.trailing) { LiveExpandedTrailing(kind: kind, content: content) }
                DynamicIslandExpandedRegion(.center) { LiveExpandedCenter(kind: kind, content: content) }
                DynamicIslandExpandedRegion(.bottom) { LiveExpandedBottom(kind: kind, content: content) }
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
