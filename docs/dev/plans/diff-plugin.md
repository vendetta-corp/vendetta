# Diff plugin

Agents publish their committed work as **changes**; the owner reads and comments on
them in the apps, as they mark videos. `plugins/diff` (`vendetta-diff`) builds the
pages; core and the kit gain only generic pieces any plugin can use. Web first, iOS
after on the same kit elements.

## Decisions

- **A change** is a titled, owned view of one branch of one repo against a base:
  `{id, title, repo, branch, base, owner (conversation key), revisions, state}`. The
  owning conversation opens and updates it through `vendetta diff`; nothing is
  inferred from agent activity alone.
- **Commits come from the branch range**, `merge-base(base, branch)..branch`, read on
  every ref move. `--range A..B` freezes a change to explicit commits for work done
  on the base branch itself; it never moves.
- **Revisions keep identity across rewrites.** Each tip the plugin sees becomes a
  revision `{n, tip, merge_base, base_tip, commits, seen_ms}`. A rebase, squash, or
  amend is just the next revision: same change, new commits, old revisions still
  browsable. The page shows the latest revision and "Compare with rN" (the range-diff
  of the two, as `git range-diff` gives it).
- **Committed code only.** The plugin watches refs, never a working tree, and never
  runs `status`.
- **The plugin reads repos through its own mirror.** Every repo it serves is fetched
  into one bare mirror per repo in its state (`<state>/plugins/diff/mirrors/HASH.git`),
  the way `vendetta sandbox fetch` reads a clone: `git fetch file://REPO`, upload-pack
  only, nothing run in the repo's own config or hooks. Each revision's tip is pinned
  as `refs/changes/ID/rN` in the mirror, so a change outlives its branch, a force
  push, and `git gc` in the repo. Diffs, merged state, and range-diffs all run in the
  mirror, under the plugin's own config.
- **Sandboxes and people need nothing extra.** A sandbox's clone is fetched from the
  host the same way (`<state>/sandboxes/NAME/NAME`); a person's worker runs their own
  copy of the plugin over their own clones. Nothing runs git inside a sandbox.
- **Comments live in the transcript.** The owner's comments reach the agent as a
  `Vendetta marks:` block in a chat message, the way video marks do, and are read
  back from the transcript to draw threads. The plugin stores only anchors and
  state (change, revision, path, side, line, mark number, message id, `open`,
  `outdated`, `addressed`), never comment text, per the rule that Vendetta persists
  no messages.
- **Kept forever.** Change records and pinned revisions are never pruned automatically;
  hourly, a mirror drops loose objects nothing reaches and packs the rest.
  The latest revision records its newest 100 commits, earlier ones only their
  count; the rest read from the mirror, and count as their change's.
  Deleting a conversation (auto-delete included) keeps its changes, listed under
  the agent's title as it was; the text of its comments goes with its transcript,
  their anchors stay. Agents close their own changes, managers their members';
  only the owner's shell can `vendetta diff forget ID`, which removes one and its pins.
- **No highlighting** in the first version; each app may add its own later, by the
  file's extension.

Owner, 2026-11-14: Forgejo gets commit links only, no provider; turn-end commits
outside a change get a notice and one quiet prompt per tip; the nav badge counts
changes with open comments; deletion and comment storage as above.

## Data model

`<state>/plugins/diff/changes.json`, written atomically:

```json
{"changes": {"c-7f3a": {
  "title": "Login retry", "repo": {"path": "/home/u/projects/vendetta",
  "sandbox": null, "remote": "https://git.example/u/vendetta.git"},
  "branch": "login-retry", "base": "main", "range": null,
  "owner": "conv-…", "project": "vendetta", "created_ms": 0, "closed_ms": null,
  "state": "open",
  "revisions": [{"n": 1, "tip": "…", "merge_base": "…", "base_tip": "…",
    "commits": [{"sha": "…", "patch_id": "…", "subject": "…", "time_ms": 0}],
    "seen_ms": 0}],
  "merged": null,
  "pr": {"url": "…", "number": 12, "state": "open", "checked_ms": 0},
  "comments": [{"mark": 1, "message": "…", "rev": 1, "commit": "…", "path": "src/a.rs",
    "side": "new", "line": 42, "state": "open"}]}}}
```

- `state`: `open`, `merged`, `closed` (the agent or owner closed it unmerged).
- `merged`: `{how, at_ms, base_commit}`, `how` one of `ancestor`, `rebased`, `squashed`,
  `pr`; `partial: N` when some commits landed.
- `project` is the conversation's project, so the apps colour and filter it.
- Subjects are commit metadata, not messages; commit bodies are read from the mirror
  when drawn, never stored.

## Merged state

Checked on every ref move of the base and each minute for open changes, in the mirror:

| How it landed | Detection |
|---|---|
| merge or fast-forward | the tip is an ancestor of the base (`merge-base --is-ancestor`) |
| rebase, cherry-pick | every commit's `patch-id --stable` appears in `merge_base..base` (`git cherry`); some → `partial`; never for a revision past its 100 recorded commits |
| squash | `git merge-tree --write-tree base tip` yields the base's own tree: merging adds nothing (its objects go to a scratch store, dropped after) |
| PR merged on the host | the PR lookup below says merged, whatever the refs say |

A deleted branch with none of these is `open` with "branch gone" until the agent or
owner closes it; its revisions stay browsable from the pins. A merged change is read again only when
its branch moves: one whose branch or base is gone reads nothing and logs nothing.
A page the worker refuses is logged once and never ends the plugin; so is a lasting
error reading an open change.

## Watching

Per repo, inotify on the common dir's `refs/heads/`, `packed-refs`, and
`worktrees/*/HEAD` (worktrees share the common dir's refs), settled 300 ms, plus a
60 s recheck; a sandbox clone the same on its folder. On a move: fetch into the
mirror, add a revision when an owned branch's tip changed, recheck merged state,
republish affected pages. Repos are watched only while some change in them is open,
plus each live agent's repo for the enforcement check.

## Links

- **Commit links** from the change's remote (`origin`, or the sandbox's `origin` as set
  by the git login): `https://HOST/OWNER/REPO/commit/SHA` for GitHub and Forgejo/Gitea
  alike, shown only once the commit is on the remote (`refs/remotes/origin/*` in the
  repo contains it, read at fetch).
- **PR links:** GitHub only, through the github plugin's token, by a new provider
  action `pulls {repo, branch}` (the plugin calls it as any caller would). Checked when
  the branch first reaches the remote, then every 10 min while open. Forgejo and other
  hosts get commit links only.
- `vendetta://page/diff/change:ID` opens a change in the apps; agents send it instead
  of a Forgejo link. The skill says so.

## Generic additions (core, kit, messaging)

None of these name diffs.

- **Plugin commands with a vouched caller.** `vendetta diff …` is a plugin command
  (plugin-commands brief). The command calls a new worker method
  `plugin_call {plugin, action, args}`, any caller, which reaches the plugin as
  provider calls do and adds `caller: {conversation_key, process_key, cwd, project,
  sandbox?, managers}` from `SO_PEERCRED` and the process tree, or `null` for the
  owner's own shell. A sandbox agent's call comes over the sandbox's link, pinned to
  that sandbox's conversations.
- **On-demand pages.** A plugin declares page prefixes it builds on request
  (`ui_set_contributions {…, on_demand: ["change:", "file:", "agent:", "team:"]}`).
  `ui_page` for an unpublished id with such a prefix emits `ui_wanted {plugin, page}`;
  the plugin publishes it or removes nothing, and the open fails after 10 s as
  `ui_page_unknown`. On-demand pages count separately (at most 32 per plugin); the
  plugin drops the least recently opened. The per-page bounds stay.
- **Page links.** `vendetta://page/PLUGIN/PAGE` is a reference the apps open as
  `{page}`; a new `on` kind `{url: "https://…"}` opens an https link outside the app.
- **Kit elements** (`crates/kit/src/ui.rs`, `web/src/kit/ui.ts`, web renderer, then iOS):

  | Kind | Fields | Draws |
  |---|---|---|
  | `file_tree` | `entries: [{path, status, add, del, node}]` | folders folded, counts; a click scrolls to `node` |
  | `diff_file` | `path`, `old_path?`, `status` (`added`, `modified`, `deleted`, `renamed`, `binary`), `add`, `del`, `collapsed?` with `reason` (`lockfile`, `generated`, `large`, `binary`), `children` (hunks), `on?` (loads what isn't inline) | a sticky file header; collapsed shows stats only |
  | `diff_hunk` | `header`, `old_start`, `new_start`, `lines: [[op, text]]` (`op` ` `, `+`, `-`), `mark?` | unified on narrow, split on wide; line numbers; no highlighting in v1 |
  | `thread` | `anchor` (a node key and line), `items: [{who: owner\|agent, text, time}]`, `state` (`open`, `addressed`, `outdated`) | under its line; outdated threads dimmed with the revision they were on |

  A hunk over 16 KiB is split into consecutive `diff_hunk` nodes with no header after
  the first.
- **Marks on page nodes.** A node with `mark: {item, line_refs: true}` can be marked:
  the owner selects a line or a range in a `diff_hunk`, or a `diff_file` header, and
  writes a note. Drafts stay on the device. Send goes as an ordinary `send` to the
  owning chat (the page's `chat` field, a topic) with marks
  `{number, page: {plugin, page, node, line?, end_line?}, note}`. Messaging checks the
  node against the page it holds, and writes each into the `Vendetta marks:` block from
  the node alone: its `item` text (the plugin sets it, e.g. `change c-7f3a r3 ·
  src/auth.rs at 3f2a1c9`), the line's side, number, and text. Messaging never parses
  a diff. The send shows in the chat as the owner's message with its marks, like a
  video's. Marks on pages carry no pictures. Same 20-mark and 1,000-character limits.
- **The plugin sees each sent mark** through the existing `history` topic and
  `read_agent_messages`, parses its own `item` back, and records the anchor.

## Pages and slots

| Where | What |
|---|---|
| `nav` `changes` | Changes: all changes, newest activity first; `filter_bar` project, agent, team (managers), state, its project and agent options those of the most recently active changes, as many as the worker's 16 KiB a node holds (the rest found by search); the newest 3000 changes in lists of 500, older ones in `vendetta diff list`; badge = changes with open comments |
| `chat_menu` `changes` | "Changes" → action replying `{page: "agent:KEY"}` |
| `agent:KEY` | that conversation's changes, open first, then closed and merged by date |
| `team:KEY` | a manager's members' changes grouped by member, any depth; linked from the manager's agent page and its chat menu |
| `change:ID` | header (title, branch → base, state badge, Merged how, PR and commit links), revision picker, commits list (`row`, mono sha, subject, age), `file_tree`, files with hunks, threads |
| `change:ID@rN` | the same, frozen at revision N; the target of marks, so a draft survives new commits |
| `file:ID@rN:INDEX` | one file too large to inline |

A comment whose lines changed in a later revision (by mapping its line through the
revision-to-revision diff of that file) is `outdated` on the latest revision's page
and shown in place on its own.

## Size limits

- Page budget 1.5 MiB of the 2 MiB bound; files go inline in path order until it is
  spent, the rest as collapsed `diff_file` with `on` → `file:` page.
- Collapsed by default, stats only: lockfiles (`*.lock`, `package-lock.json`,
  `bun.lockb`, `go.sum`), generated (`linguist-generated` in `.gitattributes`, an
  `@generated` header), files over 1,000 changed lines, binaries (sizes only).
- Lines over 2,000 characters are cut with a marker. A file page over 2 MiB says
  "Too large to show here" with the commit link.
- Changes over 300 files list the first 300 in the tree and "N more files".
- The diff is computed once per revision and cached in memory (LRU, 64 MiB).

## Command

`vendetta diff` (the caller is the conversation; a manager may name a member's):

| Command | Does |
|---|---|
| `open TITLE [--base B] [--branch B] [--range A..B]` | opens a change on the current branch (default base: `origin/HEAD`, else `main`, else `master`); prints its id and link |
| `update [ID] [--title T]` | re-reads now and prints the latest revision |
| `list [--team] [--all]` | this conversation's (or its team's) changes, state, open comments |
| `show [ID]` | commits, merged state, open comments with their anchors |
| `addressed ID MARK…` | marks comments addressed |
| `close ID [--abandoned]` | closes it unmerged |
| `forget ID` | removes it (owner's shell only) |

`ID` defaults to the caller's only open change on the current branch.

## Enforcement

- Skill (`integrations/skills/vendetta`): commit as you work, a branch per feature;
  send the change's `vendetta://page/…` link in your reply instead of a forge link;
  answer comment marks with new commits on the same change and `vendetta diff addressed`.
- When a conversation's turn ends, its repo's current branch, not the base, has commits
  beyond the base in none of that conversation's changes not closed: when one was
  committed during that turn and none of those changes follows the branch, the
  plugin opens one for it, titled as the agent is listed (not its project or folder),
  else by the branch's first commit. Otherwise (a split's later commits, a turn that
  committed nothing) a notice on its `agent:` page and the team page ("3 commits not
  in a change"). Uncommitted work is never checked.
- A turn ended when the agent was seen running and is now idle, or, too quick for two
  reads to see it run, when its idle time (`updated_ms`) moved on and its newest final
  reply changed: a rename moves the time alone. Committed during it: a committer time
  from the state it was last seen in before the turn to the time it went idle, both by
  its own `updated_ms`, 2 s either side, as commit times are whole seconds.
- Each live agent's newest active change not closed is its `change` and
  `change_title` annotation; the manager relay links it on the member's finished turn,
  so managers need no `diff list --team`.

## Phases

Views (owner, 2026-11-15): Branch vs base, Commits and each commit, and Uncommitted,
whose comments move onto the revision holding their line. `tests/diff_bench.py`
measures the plugin on this repo and a synthetic large one.

Built (web first): the worker and kit generics, the plugin, page marks in messaging,
the web renderer, PR links, the turn-end check, the skill and manager text, and
`vendetta diff`. Left: sandbox agents' commands over their link; iOS.

**Worker and kit generics.** `plugin_call` with the caller, on-demand pages and
`ui_wanted`, `{url}` and `vendetta://page/` links, kit `file_tree`, `diff_file`,
`diff_hunk`, `thread` (types, `visible`, `apply`), `docs/protocol.md`,
`docs/app-protocol.md`, `docs/dev/plugin-ui.md`. Depends on plugin commands landing.

**The plugin, read-only.** Mirror and pins, watching, revisions, merged detection,
commit links, the command (`open`, `update`, `list`, `show`, `close`, `forget`), all
pages and slots. Size limits.

**Web renderer.** The four elements, page links, the Changes nav and chat menu; unified
and split views; keyboard: `j`/`k` files, `n`/`p` hunks.

**Comments.** Marks on page nodes (web drafting, messaging block, the plugin's anchor
index), threads, outdated mapping, `addressed`. Skill text for diff marks.

**PRs and enforcement.** The github plugin's `pulls`, the turn-end check, skill and manager rules.

**iOS.** The same elements in the kit's Swift renderer, after its plugin page renderer.

## Tests

- Unit (`cargo test -p vendetta-diff`): range and revision bookkeeping across rebase,
  squash, amend, force push; every merged case including `partial`; lockfile and
  generated detection; budget splitting and the 16 KiB hunk split; line mapping for
  outdated comments; mark `item` parsing round trip.
- Worker: `plugin_call` caller resolution (agent, owner shell, sandbox link pinned),
  on-demand pages (wanted, timeout, LRU), page bounds unchanged.
- Kit: the new kinds through `ui::visible` and `ui::apply`; web `bun run test`.
- Messaging: page marks validated against the held page, a forged node refused, the
  block text, the 20/1,000 limits.
- Integration `tests/diff.py` (owned worker, fixture repos in a temp dir, real
  messaging and diff plugins, a paired device): open a change from an owned agent's
  command, commit and see a new revision event, rebase and see r2 with r1 browsable,
  delete the branch and still open r1, merge each way and see the state, a mark
  reaching the agent's transcript as a block, a sandbox-style clone fetched without
  running its hooks (a fixture `post-checkout` and `core.fsmonitor` that must not run).
- Web e2e: change page renders, collapse, file page, draft and send marks, outdated
  thread.
- Each test gets its `tests/map.toml` entry.
