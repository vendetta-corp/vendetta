# Chooser: secrets and Settings

What the chooser (`vendetta tui`) shows of [Secrets](plans/secrets.md): agents' requests,
answered from the owner's terminal, and the `settings` slot's pages. Read
[Chooser](chooser.md) first.

## Files

- `apps/tui/src/secrets_ui.rs`: `secret_requests` as cards: each asking conversation's
  oldest request, its answers, and `secret_decide`.
- `apps/tui/src/pages_ui.rs`: the reads (on the `secrets` event, each 10 s, and on resync),
  the keys and their hold, the Always confirmation, a save's vault picker, and the
  chooser's own pages: Settings and Secret requests.
- `apps/tui/src/plugin_page.rs` (`ask_lines`): the request on an agent card;
  `plugin_page/controls.rs`: a settings page's `toggle_row` and the `ask` dialog.

## Behavior to preserve

These are the owner's rules.

- A request shows on its agent's overview card, matched by conversation key, in place of
  what the agent does; selected, its field and place, time left, the agent's reason
  (quoted) and command, and the answers. A request outranks the card's question or
  approval while it is open.
- The keys match an approval's: 1 the request's default scope (This session), 2 Deny,
  then its other scopes (3 Once, 4 Project), Always last and asked first, then a save's
  Other vault…. Never put an allow on 2.
- A card whose request came, went, or gave way to another takes no number key for a
  second, so a press meant for what was there never answers what just came.
- An ask (`secret ask`) answers with its allow key: it opens a field that shows only
  bullets, takes typing and paste, sends on Enter and drops the text on Esc; the text is
  zeroed when dropped and never drawn, logged, or kept. A confirmation (`secret confirm`,
  `owner confirm`) names what it confirms, lists what it applies, up to six lines, and its
  allow key confirms.
- Every open request is also on the Secret requests page, behind a notice tab
  ("N secret requests") and a Settings row, so one whose agent has no card still shows.
  Its cards answer only; their agent's pane and actions are the overview's.
- When `secret_requests` is refused or fails, the cards clear; they never answer from a
  stale list.
- Settings is the last plugin tab, which the `settings` route opens: a row per `settings`
  contribution, by `order`; one from a plugin other than `vendetta` says "from PLUGIN".
- A `toggle_row` switch flips on Enter (a locked one says why), shows `…` until its call
  answers, and asks first as its `ask` or `confirm_off` says. An ask whose first choice
  is destructive opens with nothing selected, so Enter alone does nothing, and closes when
  its node changes. Its `source` shows after its status ("From coordinator", "Set here";
  nothing for `default` or an unknown value); Override here and Reset to shared are row
  actions like any (`a`, and `[label]` on the row).
- An ask's `multiline` field shows its first six lines and counts the rest. Enter on it
  opens `$VISUAL` or `$EDITOR` (else `vi`) on its text, as Alt+Shift+E does a message
  (`chat/editor.rs`: a 0600 file in the runtime folder, removed once read): an editor
  suits text of many lines better than a box in a modal. Tab and the arrows move on, Ctrl+U
  clears it; text over 16,384 characters, or an editor that fails, leaves it as it was.
  An ask with a field kind the chooser does not know offers no choice.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo test -p vendetta-tui` (the card, its keys and hold, the requests page, and the
Settings tab with a page shaped as the worker's Secrets page), and the chooser's own
checks ([Chooser](chooser.md#validation)).
