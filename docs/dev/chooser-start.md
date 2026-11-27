# Chooser start and jump dialog

How the chooser (`apps/tui`) shows when it opens, where it starts, and Ctrl+K, the jump
dialog (`apps/tui/src/ui/switcher.rs`, ranked by `crates/kit/src/switcher.rs`). The rest
of the chooser: [chooser.md](chooser.md).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here.

- The Master is the agent the worker lists `master: true`, never a project's name. It
  has its own header, first in every sort (key `master`), then Chats, then the configured
  order. Its header's Enter, rename, and delete act on the Master's panes, never the Chats
  session, and deleting Chats spares the Master. The new-agent dialog started from Chats,
  or with nothing selected, sends neither project nor folder, so the worker starts a chat.
  Chats across surfaces: [chats.md](chats.md).
- The chooser shows at once (owner, 2026-11-22: under 150 ms): it draws before any
  reply, from what the last chooser saw on the same tmux server
  (`chooser-snapshot.json` beside `chooser.json`, saved after it navigates), then
  the panes and the worker's agents as they arrive, read side by side, and the
  history after them; schedules on their own. The tree says nothing is there only
  once the panes are read. Fonts are remembered and checked again beside the first
  reads. The overview asks for its home page as soon as the contributions name it.
- The chooser opened from an agent's pane selects that agent's row, unfolding its
  project. Ctrl+K, the jump dialog (`apps/tui/src/ui/switcher.rs`), ranks as the
  web's does, through the kit's `switcher` (owner, 2026-11-23): agents from the
  history and every project; with nothing typed, the ones visited on this device
  last first (`switcher_visits` in `chooser.json`: the agent opened from, and the
  one navigated to; a project only when it is chosen itself or a pane without an
  agent), the one shown now second, then by activity; with a query, by name and
  when used (owner, 2026-11-25): names holding it first, the last used of them first.

## Validation

`python3 tests/tmux_jump.py`: the snapshot drawn before the worker's first read
(`VENDETTA_TEST_CHOOSER_READ_MS` holds it back), the agent opened from selected, Ctrl+K's
entries and order, and jumping to an agent and to a project. The kit's ranking has unit
tests in `crates/kit/src/switcher.rs`.
