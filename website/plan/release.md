# Releasing on GitHub

What has to be true before the repository is public and the site says "Install".

## Decided (2026-11-17)

| Topic | Decision | Work it creates |
| --- | --- | --- |
| Domain | vendetta.sh | Register, point at Cloudflare Pages, mail address for security and licence contact |
| Install | From source. The audience is the technical person who administers it. | None beyond keeping `install.sh` and the docs right on a clean machine |
| iPhone app | Public TestFlight link at launch | Apple Developer account in the publishing name, beta review, a TestFlight description and screenshots, the push (APNs) setup a stranger's build needs |
| Approvals | Agents Vendetta starts ask for approval by default | A change in the product: the launch arguments' default for each provider, the config key and example config, `docs/agents.md`, the README's Safety section, tests. Containers ask too: Claude inside a machine no longer runs with `bypassPermissions`, so `docs/machines.md`, the machine's launch settings, and its tests change with it. Check that an approval raised inside a container reaches the apps as a host agent's does. |

## Open

| Topic | Why it matters | Recommendation |
| --- | --- | --- |
| Reaching the host from outside | Pairing assumes a tailnet. | Keep Tailscale as the documented path, written as a short tutorial, and document one alternative (any HTTPS reverse proxy). |
| TestFlight builds and a self-hosted server | A TestFlight user's app must reach their own machine and receive pushes. Pushes are sent with the publisher's APNs key. | Decide how a stranger's server sends a push to the TestFlight build: a small relay at vendetta.sh that forwards pushes, or no push for self-hosters until the hosted service. This is the first piece of the service. |
| People using the host's provider login | A provider may not allow sharing a subscription. | Read the terms before launch. Public guides lead with each person's own account. |
| Contributions and the commercial licence | Selling a commercial licence later needs the right to relicense contributions. | Choose a contributor licence agreement or decline outside code for now. |
| The name | "Vendetta" is a common word, used by other software. | Check trademarks in the classes that matter and secure the GitHub organisation before films are rendered with the wordmark. |

## Repository

- A GitHub organisation or account to publish under, and the repository name.
- Forgejo stays the working repository and pushes to GitHub, or GitHub becomes primary.
  Pick one place for issues. Recommendation: GitHub for issues and pull requests, since
  that's where visitors are.
- History: the tree was rewritten on 2026-11-16. Before publishing, scan the whole
  history for secrets and for the owner's hostnames, tailnet name, email, and other
  people's names. Today the tree still names the owner's git host and tailnet in about
  25 files (docs, CI, iOS bundle identifiers and entitlements, the machine image).
  Each is either replaced with a placeholder or kept on purpose (bundle identifiers).
- `docs/dev/plans/` and `docs/superpowers/` reviewed for anything private.
- Files to add: `CONTRIBUTING.md`, `SECURITY.md` (private reporting address, what
  counts), `CODE_OF_CONDUCT.md`, `CHANGELOG.md`, issue templates (bug with
  `vendetta doctor`-style output `[NEED: is there such a command]`, feature, question),
  a pull request template, `FUNDING.yml` if wanted.
- Description, topics, social preview, and website link from [copy.md](copy.md).
- Discussions on, or a link to wherever questions go. One place.

## CI on GitHub

- Linux: fmt, clippy, tests, the web client's checks, on every pull request.
- macOS: build check. The iOS and macOS app workflows stay on the owner's runner.
- Release workflow on a tag: the machine image to a public registry, release notes
  from the changelog.
- The site's build is triggered by a product release tag, so docs and screenshots
  follow the release.

## Versioning

- One version for the binaries, the web client, and the protocol; the iOS app keeps its
  build number.
- First public release: decide between 1.0 and 0.x. The repository's own rule is no
  compatibility guarantees. 0.x says that honestly; 1.0 reads as a promise. I'd ship 0.9
  and call it a public beta in the README only, not on the site's hero.
- Upgrading is `git pull` and `bash install.sh`, as documented.

## First run

The first ten minutes are the launch. Before going public, a clean-machine test by
someone else, watched:

- `install.sh` from a fresh clone on Ubuntu LTS, Fedora, Arch, and macOS, with and
  without tmux, with one provider installed.
- `vendetta` with no arguments says what to do next.
- Pairing a phone browser without a tailnet prepared in advance.
- An agent started, a question answered from the phone.
- Uninstall leaves the providers' settings as they were.

Every stumble becomes a fix or a troubleshooting entry.

## Launch

Order:

- Private: repository hygiene, the approval default, TestFlight, docs, site on a preview URL, films.
- Quiet: repository public, site live, no announcement. Three to five invited
  developers install from the public instructions. Fix what they hit.
- Announce: the developer forum post, the short post with the hero film, the thread.
  The owner is present to answer for the first day.
- After: a changelog entry each release, one use case film or guide re-shared per week,
  the page-only use cases turned into short posts.

Places, developer story first: the large developer forum's "show" section, the
subreddits for the providers and for self-hosting, the providers' community chats where
sharing tools is welcome, the awesome-lists for each provider and for tmux and terminal
tools, a short video cut for social feeds. Product directories come after the first
round of fixes.

What to measure, without tracking people: stars, clones, TestFlight installs, waitlist addresses, issues opened in the first week, and how many first-run
testers reached a paired phone.
