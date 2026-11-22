# Plugin UI: diffs

Elements for code and diffs, marks on page nodes, and pages a plugin builds on
request. The rest of the layer is [Plugin UI](plugin-ui.md); the first user is
`plugins/diff` ([plan](plans/diff-plugin.md), [user docs](../changes.md)).

## Links

- `on: {url: "https://…"}` opens that web page outside the app (https only, at most
  2,000 characters), such as a commit or pull request on a git host.
- A `button` with `back: true` goes back to the page this one was opened from, such as
  a commit's to Commits; an app with its own back button leaves it out.
- `vendetta://page/PLUGIN/PAGE`, in a chat message's Markdown, is a link the apps open
  as that plugin's `{page: PAGE}`.

## Elements

| Kind | Fields |
|---|---|
| `segmented` | `label`, `options: [{label, short?, count?, selected?, on?}]`: a segmented control whose options open other views, such as pages (`on: {page}`); the `selected` one is this page's and has no `on`; `short` is the label where room is short, such as a phone |
| `picker` | `label`, `options: [{label, spans?, selected?, on?}]`: one choice among many of the same view, such as a change's revisions, drawn as the platform's menu or sheet of whole rows, the `selected` one's label shown closed; the others open their pages in this one's place |
| `file_tree` | `entries: [{path, status, add, del, node}]` (`status` as `diff_file`'s, or `staged`, `unstaged`, `untracked`), `parts?` (keys of further `file_tree` nodes whose `entries` continue the list, drawn only through this one, so no node passes 16 KiB): folders folded to their common path, counts per file; a click scrolls to `node` |
| `diff_file` | `path`, `old_path?`, `status` (`added`, `modified`, `deleted`, `renamed`, `binary`), `add`, `del`, `collapsed?`, `reason?` (`lockfile`, `generated`, `large`, `binary`: why it starts collapsed), `lazy?`, `children` (its `diff_hunk` and `thread` nodes), `actions?: [{label, on}]`, `on?` (opens what is not inline, such as a page of its own), `mark?` |
| `diff_hunk` | `header?`, `old_start`, `new_start`, `lines: [[op, text]]` (`op` `" "`, `"+"`, `"-"`; numbers counted from the starts), `mark?` |
| `thread` | `anchor {node, line?}` (a `diff_hunk` and a line index, or a `diff_file`), `number?`, `state` (`open`, `addressed`, `outdated`), `kicker?`, `items: [{who: "owner"\|"agent", text, time?}]` |

- **Diffs.** `diff_file` draws a sticky header (path, `old_path →` when renamed, `+add −del`,
  a reason badge); collapsed it shows only that, and a click expands it on the device.
  `diff_hunk`s draw unified when narrow and side by side when wide, plain text, no
  highlighting. A hunk over 16 KiB comes as consecutive `diff_hunk` nodes, the later
  without `header`. A `thread` draws under its anchor line, or under its file's header;
  `outdated` dimmed, its `kicker` saying where it was ("on r2").
- **Hunks on request.** A `lazy` `diff_file` has no hunks on the page yet: expanding it calls
  its first action (`ui_action` with `item: 0`), and its hunks arrive by patch, as nodes
  added to its `children`, while the file shows it is loading. Only those nodes travel.
  The apps draw a hunk's lines once it nears the screen, so a long diff scrolls without
  drawing what is far away.
- **Marks on page nodes.** A node with `mark {item, labels?}` can be marked by the owner, as
  photos and videos are: a line or range of a node's `lines` (`labels` words each line,
  such as `new 42` or `old 17`), or the node itself without a line. Drafts stay on the
  device until sent, as an ordinary `send` to the page's `chat`: the root node names
  the conversation as `chat_key`, and messaging adds `chat`, its topic, on the way with `page_marks` ([the app protocol](../app-protocol.md#page-marks)).
  Messaging checks each against the page and writes the agent's block from the node
  alone (`item`, the labels, the lines' text): it never reads what the page is about.

The web draws a `picker` as a button with the chosen label that opens a list of rows
under it, a choice replacing the page in the browser's history; `short` labels up to
640 px wide; and `back` buttons, as it has no back of its own to the page before. The
chooser draws a `picker` as a line Enter opens into rows, a choice replacing the page
so Esc goes back past it; `short` labels when the full ones do not fit; and no `back`
buttons, since Esc goes back.

The chooser draws them as the apps do, unified, and sends its marks as the
agent's prompt; the kit words that block (`vendetta_kit::page_marks`) for
messaging and the chooser alike, and `vendetta_kit::diffs` reads hunks, trees, and
drafts.

## A chat's changes

`plugins/diff` names a conversation's changes `agent-HASH` and a manager's team's
`team-HASH`, the same hash of its key; the chat menu's `chat_changes` answers with
`agent-HASH`. The web's inspector (`web/src/ui/InspectorChanges.tsx`) calls it without
following, holds both pages, and lists their `row`s that open a `change-` page: the
title, the toned state span, and the mono `+N −M` span. Keep those in the rows.

## Pages on request

A plugin's `ui_set_contributions` may name `on_demand` page id prefixes (`["change-",
"file-"]`). Opening a page it has not published whose id starts with one asks the
plugin for it (`ui_wanted {plugin, page}`); the open waits up to 8 s for it, else it is
gone. The plugin keeps at most 32 such pages, besides its 8 others, and removes the
least recently wanted itself; the worker refuses more.

`fresh` names prefixes among those whose pages are built again each time one is read
whole (opened, not patched): the worker asks the plugin as above and waits up to 8 s for
it to publish the page again, changed or not, then serves what it has. A view of
something that is not watched, such as a work tree's uncommitted changes, is `fresh`.

## iOS

A page without lanes draws as a document (`DiffViews.swift`, the kit's `DiffUI.swift`):
one lazy stack down to each line, each file a section whose header stays at the top, the
system's segmented control, hunks unified under 700 points and side by side from there.
A line's number marks it, a second in its hunk makes a range; return or Add mark keeps
the note, and the drafts sit in a tray over the page's foot until sent. Tests:
`ios/scripts/isim-diff.sh`.
