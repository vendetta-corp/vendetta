# Plugin UI: iOS, the web, and the chooser

How each client draws [plugin pages](plugin-ui.md). iOS is the reference; the web
follows it, at iOS's sizes. The public per-client table is in
`website/docs/src/content/docs/building/plugin-ui.md` ("What each client draws").

## iOS

- Files: `PluginPageViews.swift`, `PluginUIModel.swift`; the kit's model in VendettaKit's
  `PluginUI.swift`; figures `PluginFigureViews.swift` / `PluginFigures.swift`;
  diffs `DiffViews.swift` / `DiffUI.swift`; `nav` in `FloatingMenu`
  and `DockStatus` (`Quiet.swift`); page viewer `AppPageView.swift`, `PageViewModel.swift`.
- isim gives a page's first control the page's identifier, so a row's words also carry
  `ui-row-open-KEY`.
- A `table` sizes columns by the widest cell drawn and never narrows after, so an updating
  figure moves nothing. A section with `subtitle`, `tone`, or `trailing` keeps a blank dot
  where a sibling has one, so titles line up (the web does the same).
- Gallery `grid` (tiles with `media`): previews open and draw two at a time from the top
  (`PreviewTurns`), since a grid makes every cell at once. A picture taken before its page
  reached the state it asked for is shown but not kept (`PreviewPictures`); after three
  such a session the card keeps its icon.
- `ask` with `fields` is `UiAskSheet`; a row action's `ask` is asked before it runs.
- `page_view` opens `AppPageScreen` over everything: chat beside it when wide, folded under
  it (`ChatPeek`) on a phone; a preview has no chat. Save as app shows only for a page
  with a chat that no held page opens with `page_view`, and reads the `apps` nav page
  while shown (`readsAppsPage`). Shown pages follow their state, again after a reconnect
  (`rewatchPages`). `vendetta://view/PAGE[/TOPIC]` and `vendetta://preview/PAGE` open it.
- Resources mock: `MUX_RESOURCES` (`MockResources.swift`), fixture Swift written by
  `ios/scripts/resources-fixture.py` from `tests/fixtures/resources-*.json`.

## The web

- Nodes in `web/src/ui/plugin/page/`; figures in `Figures.tsx` beside it
  (`web/src/kit/figures.ts`, `web/src/styles/figures.css`).
- Row `actions`: a trailing ⋯ button, also on right-click.
- Resources mock: `web/mock/resources.ts`, `MOCK_RESOURCES=1` (or `measuring`, `single`)
  or `/resources?on=1&variant=…&move=0`.

## The chooser

- Files: `apps/tui/src/plugin_page.rs` (and `plugin_page/`), `pages_ui.rs`. It reads pages
  from the worker (`ui_page`, patched on `ui` events) and acts with `ui_call`; its
  `agent` cards are matched to its handles by process.
- Routes: `chat`/`terminal` open the agent bound to the topic (asking plugins serving
  `bound_topics`); `{chat: {}}` and `o` open the node's `chat_key` agent; `copy` is OSC 52,
  plain and wrapped for tmux passthrough; `forward` picks a live agent, then a Message
  prompt with the draft; `page_view` opens the page's web link (`app_address`, else its
  file) with the system opener when there is a display, else prints it; `url` and
  `settings` say where to go.
- Row `actions`: `a`, Menu, Shift+F10, or right-click; the hint bar names the key. A
  `toggle` facet is a switch, `t` flips the page's first.
- `team` trees open with Space; open trees are kept per page as `page_trees:PLUGIN/PAGE`.
  State `team_working` is the team glyph in the running colour everywhere (`Shown` in
  `apps/tui/src/ui.rs`).
- `ask` fields: text inputs; `toggle` a Space switch the field keys skip; `multiline` shows
  six lines and Enter opens the owner's editor.
- Skips `page_preview`, `media`, icons, `usage`, `connections`, `new_project`, `people`, and
  animation. `table` drops `narrow: false` columns below 100 columns.
