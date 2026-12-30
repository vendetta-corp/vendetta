# Chooser: secrets and page controls

Agents' [secret](plans/secrets.md) requests answered in the chooser (`apps/tui/src/secrets_ui.rs`, `pages_ui.rs`), and plugin pages' switches and asks (`plugin_page/controls.rs`). Read [Chooser](chooser.md) first.

## Behavior to preserve

The owner's rules.

- A request shows on its agent's overview card (matched by conversation key) in place of what the agent does, outranking the card's question or approval while open; selected, it shows field, place, time left, the quoted reason, command, and answers.
- Keys match an approval's: 1 the default scope (This session), 2 Deny, then other scopes (3 Once, 4 Project), Always last and confirmed first, then a save's Other vault…. Never put an allow on 2.
- A card whose request came, went, or changed takes no number key for a second, so a press meant for the old one never answers the new.
- An ask (`secret ask`) opens with its allow key a bullets-only field (typing, paste; Enter sends, Esc drops). The text is zeroed when dropped and never drawn, logged, or kept. A confirmation names what it confirms and lists up to six lines of what it applies; its allow key opens all of it to read, whose end confirms, but for a command, which it allows.
- Every open request is also on the Secret requests page (the notice tab "N secret requests", last), so one without a card still shows. Its cards only answer.
- When `secret_requests` is refused or fails, cards clear; never answer from a stale list. Only those of an `unanswered` worker stay, until they expire.
- The chooser has no Settings tab: a `settings` route says its settings are in config.toml.
- A `toggle_row` flips on Enter (a locked one says why), shows `…` until answered, and asks first per its `ask` or `confirm_off`. An ask whose first choice is destructive opens with nothing selected, and closes when its node changes.
- A `multiline` ask field shows six lines and counts the rest; Enter opens `$VISUAL`/`$EDITOR` (else `vi`) as Alt+Shift+E does. Over 16,384 characters, or a failed editor, leaves it unchanged. An unknown field kind offers no choice.

## Validation

The chooser's ([Chooser](chooser.md#validation)).
