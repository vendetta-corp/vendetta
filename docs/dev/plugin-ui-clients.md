# Plugin UI: iOS and the chooser

How the native clients draw [plugin pages](plugin-ui.md); the web follows iOS.

iOS draws the same nodes natively (`PluginPageViews.swift`, `PluginUIModel.swift`, the
kit's `ui_apply`/`ui_visible` in VendettaKit's `PluginUI.swift`): the header in the
navigation bar (title, subtitle, search, trailing buttons; on a phone the search drawer
and a Filter button with the bar in a sheet); `lanes` as columns from 900 points, else
pages a swipe apart under tabs with counts, cards moving with matched geometry; `agent`
as its card; `nav` in the home screen's floating menu (`FloatingMenu` in `Quiet.swift`) with its badge, the menu's button showing the badges' total while closed, an entry's
`status` in its badge's place (`DockStatus`: the figure in mono in its tone, a dot of the tone for `ask` and `alarm`)
and its badge left out of the total, and wide, the `home` page as the
detail when nothing is open; `plugin_page` pushes that plugin's page as its `nav` entry does; `chat_menu` in a chat's row and header menus. On a phone, a
page without lanes leads with the header's subtitle and puts the header's buttons in the
bar. `provider` is Connections' row (`ProviderViews.swift`), `toggle_row` a row with its
switch (a spinner while `busy`, `confirm_off` asked before off), and `ask` a confirmation
dialog. Settings → Connections opens every `connections` page while it shows; New project
lists each `new_project` source; People draws each `inline` `people` contribution's page
in the person's card, opened while People shows, and links each other per person. iOS
draws no `usage` yet. A page without lanes draws as a document (`plugin-ui-diffs.md`), a
`stack` row of buttons wrapping where it has no room. Figures (`PluginFigureViews.swift`, read by the
kit's `UiMeter`, `UiSparkline`, `UiTable` in `PluginFigures.swift`): a `meter` is its title and mono
figure over a 4-point bar (the track a rule, the fill its tone, else ink), its caption under it; `compact`
76 points wide over a 3-point bar. A `sparkline` is a 40-point line, 1.5 points, with a fill at a tenth of
its colour, gaps where points are `null`; `bars` a 28-point bar per point on its track, at most 24 points
each. A `table` lines its columns up by each one's widest cell as drawn, never narrower after, so a
changing figure moves nothing: labels in small muted sans, start cells sans, end cells footnote mono,
hairlines between rows, the first column taking what is left and cutting its words, `narrow: false`
columns hidden in a compact size class, a `muted` row grey, `empty` under a rule. A section with a
`subtitle`, `tone`, or `trailing` has a title line of its own (`UiSectionHead`): a chevron when it opens,
a 7-point dot of its tone (a blank one where a sibling section has a dot, so titles line up), the title in
ink, the subtitle beside it, its gauges at the end; in a compact size class the subtitle and gauges go
under the title; with nothing to open, no chevron. A document's `notices` list is a line per notice, its
kicker in its tone after a rule of that tone. The mock serves the resources plugin with
`MUX_RESOURCES` (`MockResources.swift`, from `MockResourcesFixture.swift`, which
`ios/scripts/resources-fixture.py` writes from `tests/fixtures/resources-*.json`); `ios/scripts/isim-resources.sh` drives it. A `row`'s `icon` is a symbol on a quiet tile before its words
and its `text` a line under the title, two at most; its words carry `ui-row-open-KEY` beside
the row's own identifier, since isim gives a page's first control the page's. A `grid` measures
its room: tiles once two columns fit (`min_width`), else a ruled list; a grid whose tiles have
`media` is a gallery of cards, two across under 500 points and as many 210-point cards as fit
above, each card's `page_preview` on top (`PagePreviewView`, faded at its foot) and its words in
one flat column beneath (no icon and smaller words on a phone); previews open and draw two at a
time from the top (`PreviewTurns`), the rest still until their turn, since a grid makes every
cell at once. A picture taken at the cut-off before its page had the state it asked
for shows but is not kept (`PreviewPictures`), and is drawn again when the card next appears;
after three such pictures a session the card keeps its icon. A grid or section with nothing left after filtering draws nothing; `collapsed: true`
is a title with a chevron, opened on this device (a document keeps such a section one block). A
`page_preview` alone is the app on a rounded frame; a `media` stack (`UiMediaStack`) puts it
260 points wide beside the rest from 600 points of room, else centred above it. An `ask` with
`fields` is a sheet (`UiAskSheet`) of text fields, `TextEditor`s (`kind: "multiline"`), and switches (`kind: "toggle"`, sent as
`"true"`/`"false"`), its choices, and Cancel; without fields it is a confirmation dialog, and
a row action's `ask` is asked before it runs. `{copy}` sets `UIPasteboard` and toasts
"Copied"; `new_agent.draft` fills New agent's first message; `forward` opens `ForwardSheet`, the
live agents searchable, and the chat picked opens with the draft after its own
(`AppModel.forward`, `UiOn.forwarded`). `page_view` (read by the kit's `ui_page_view`,
VendettaKit's `PageView`) opens `AppPageScreen` (`AppPageView.swift`, `PageViewModel.swift`)
over everything: the page with its chat beside it when wide, on an iPhone the chat folded
under it (`ChatPeek`) opening as a sheet with Open Chat; `open`'s chat first, else the
route's `topic`; a preview without a chat, sending and saving refused. Its Save as App, and
the in-chat `PageViewer`'s, show for a page with a chat that no held page opens with
`page_view`, reading the `apps` nav page while they show (`readsAppsPage`). Every shown page
follows its state (`PageBridge.startWatching`, `vendetta.state.onchange`), again after a
reconnect (`rewatchPages`). `vendetta://view/PAGE[/TOPIC]` and `vendetta://preview/PAGE`
open the same screen. A row's `actions` (VendettaKit's `UiNodeAction`) are
a trailing `⋯` menu and the same menu on a long press (`UiRow`); without an icon each takes
one for its `on`. The web draws them as a trailing ⋯ button on the row, also opened by right-click.

The chooser (`apps/tui/src/plugin_page.rs`, `pages_ui.rs`) reads pages from the worker
(`ui_page`, patched on each `ui` event) and calls `ui_call`; its `agent` element is the
overview's entry, matched to the chooser's handles by process. It draws `lanes` as
columns from 100 columns, else one under tabs, and a page without lanes as one
scrolling column; Advanced mode's `nav` entries as tabs, then Settings, the chooser's own
page listing the `settings` contributions; `chat_menu` in an agent card's actions, with its
`conversation_key`. `chat` and `terminal` open the agent bound to the topic (asking the
plugins that serve `bound_topics`) in its pane; `settings` opens Settings, and `url` says
where to go. `copy` writes OSC 52 (plain, and wrapped
for tmux's passthrough) and says "Copied"; `new_agent`'s `draft` is the launch dialog's
First message, focused; `forward` lists the live agents to pick from (typing narrows),
then opens the Message prompt with `draft`, sent with `send_message` on Enter. A focused
row's `actions` are its actions menu (`a`, Menu, Shift+F10, right-click), titled by the row,
the hint bar naming the key. A `toggle` facet draws as a two-way switch in the bar,
`t` (`switch`) flipping the page's first; an `agent`'s `team` draws as a disclosure line
in the card (the kit's `Visible.trees` counts), Space opening the tree beneath it,
members indented a level each, a node once per lane; the lane's cards then include the
open trees' for the arrows. Open trees are kept per page as `page_trees:PLUGIN/PAGE`,
beside the filter. State `team_working` is the team glyph in the running colour, here and
in the tree, history, and project counts (`Shown` in `apps/tui/src/ui.rs`). A page without lanes draws a `grid` as a list, a row's `text` as up to two lines
beneath it (a row with an `icon` leads with its title, others with their first part),
a `collapsed` section as its title that Enter or Space opens, and an `ask`'s `fields` as
text inputs in its dialog, a `toggle` field as a switch Space flips (the keys that move
between fields pass over it), a `multiline` one as its first six lines that Enter opens in the owner's editor, sent as `context.fields` (a switch's `"true"` or `"false"`); it skips `page_preview`, a row's
`media`, and icons, and a `media` stack is its other children in a column. `page_view`
opens the page's web link (the worker's `app_address`, else its file in the pages folder)
with the system's opener when there is a display, the line saying so or giving the link;
`{chat: {}}` without a topic, and `o` (`open_chat`), open the agent of the node's
`chat_key` conversation. Figures (`plugin_page/figures.rs`): a `meter` is its title and figure over a bar
of eighth blocks on a track, `compact` a fixed 18 columns so a row of them lines up; a grid
of figures stands side by side, as many columns as `min_width` allows; a `line` sparkline is
three rows rising in eighths, its top in the line's colour over a fainter fill, `null` a blank
column, `bars` one bar per point a column apart; a `table` aligns its columns, end-aligned
ones flush right, drops `narrow: false` columns below 100 columns, and dims `muted` rows. A
section with a `subtitle`, `tone`, or `trailing` is a heading: a tone dot, the subtitle and
compact meters on the title line (under it below 100 columns or when they do not fit), its
children indented beneath; with no child it takes no focus. A `nav` entry's `status` follows
its tab's label in its tone, a dot before `ask` and `alarm`, in the badge's place;
`plugin_page` opens that plugin's page, Esc coming back. It skips `usage`, `connections`, `new_project`, `people`, and animation.

## The web

The web draws the figures in `web/src/ui/plugin/Figures.tsx`, read by `web/src/kit/figures.ts`,
styled in `web/src/styles/figures.css`, at iOS's sizes: a `meter` as a 4 px bar under its title and
mono figure (`compact` 76 px wide over a 3 px bar), a `sparkline` as a 40 px SVG line with a fill at a
tenth of its colour and a break at each `null`, `bars` 28 px tall and at most 24 px each, a `table` as an
HTML table with `narrow: false` columns left out on a phone. A page without lanes draws its `notices`
as a line each, the kicker in its tone after a rule of that tone. A `section` with a `subtitle`, `tone`, or `trailing` has a title line of
its own (`SectionLine` in `PluginPage.tsx`): chevron, tone dot, title, subtitle, and trailing
meters at the end, the subtitle and meters under the title on a phone; the whole line opens a
`collapsed` one, kept open per page on the device (`ui:PLUGIN:PAGE:open`). Sibling lines keep
the chevron's and dot's places so their titles line up. A `nav` entry's `status` takes the
count's place in the sidebar and the phone's dock. The mock's `resources` plugin
(`web/mock/resources.ts`) serves the fixtures, on with `MOCK_RESOURCES=1` (or `measuring`,
`single`) or `/resources?on=1&variant=…&move=0`.
