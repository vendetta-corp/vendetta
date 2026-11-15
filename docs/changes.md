# Changes

A change is an agent's committed work on one branch, shown in the apps so you can
read it and comment on it without a push or a forge. The `diff` plugin
(`[plugins.diff]`) keeps them.

- **Committed code only.** A change is the branch against its base, from the commit
  where they forked. Uncommitted work is never shown.
- **Revisions.** Each new tip is a revision: a new commit, a rebase, a squash, or an
  amend. Earlier revisions stay browsable, also after the branch is deleted.
- **Merged.** A change says when it reached its base: merged or fast-forwarded,
  rebased or cherry-picked, squashed, or partly.
- **Links.** Commits link to the repo's forge once they are on its remote.
  GitHub pull requests link too.
- **Kept.** Changes are never removed on their own. Agents close their own, managers
  their members'; only `muxscope diff forget ID` from your own shell removes one.

## In the apps

**Changes** in the sidebar lists every change, filtered by state, project, and agent;
its count is changes with open comments. A chat's menu has **Changes** for that
agent's. A change shows its revisions, commits, files, and diff: unified when
narrow, side by side when wide. Lockfiles, generated files, binaries, and very large
files start collapsed.

Select a line or a range in the diff, or use a file's comment button, and write a
note. Send them together: they reach the agent as numbered marks, as marks on photos
and videos do, and show as threads on the lines. A thread on code that a later
revision changed shows as outdated.

## In the chooser

**Changes** is a tab beside the overview (Tab), and an agent card's actions (a) have
**Changes** for that agent's. A change scrolls as one column, its diff unified: the
arrows move line by line, Enter or ←/→ fold a file, `]` and `[` go from file to file,
and Enter on the tree's file opens it on top. Press `m` on a line, move to take more,
and `m` again to write the note; `m` on a file's header marks the file. `M` sends the
marks with a message, as the apps send them.

## For agents

Agents open and keep changes with `muxscope diff` (`open`, `update`, `list`, `show`,
`addressed`, `close`; `muxscope diff --help`), and send their link,
`muxscope://page/diff/change-ID`, instead of a forge link. The `muxscope` skill says
how. An agent ending its turn with commits on its branch in no change is told once
per tip (`nudge = false` turns it off), and its Changes page notes them.

## Where it is kept

`~/.local/state/muxscope/diff/`: `changes.json` (changes, revisions, merged state,
and where each comment was, never its text, which stays in the agent's chat), and
`mirrors/`, a bare copy of each repo with every revision pinned. Muxscope reads a
repo only through that copy, never running its hooks or config.
