# Releasing on GitHub

What has to be true before the repository is public and the site says "Install".

## Blockers

These decide whether the launch works. Each needs an owner decision or real work.

| Blocker | Why it matters | Recommendation |
| --- | --- | --- |
| Install needs a Rust toolchain, Bun, wasm tools, and system libraries | Most visitors leave at the first build error. | Release binaries for Linux x86_64 and aarch64 and macOS arm64, with the web client prebuilt, and an `install.sh` served from the site that downloads, verifies a checksum, and runs the same integration steps. Building from source stays documented. |
| No iPhone build anyone can install | Every film shows a phone. Friends and family can't build an IPA. | TestFlight public link at launch, App Store after. Until then the site says so and the web client on a phone is the path shown for invited people. Needs an Apple Developer account in the publishing name and app review time. |
| Reaching the host from outside | Pairing assumes a tailnet. | Keep Tailscale as the documented path, write it as a five-minute tutorial, and document one alternative (any HTTPS reverse proxy). The future hosted relay is the service; don't build it for launch. |
| Agents Vendetta starts run with approvals off | Correct for the owner, surprising for a stranger, and the first thing a critical reader will quote. | Decide: keep the default and say it on the install page and at first run, or make first run ask. I'd make first run ask once and remember. |
| People using the host's provider login | A provider may not allow sharing a subscription. | Read the terms before launch. Public guides lead with each person's own account. |
| Contributions and the commercial licence | Selling a commercial licence later needs the right to relicense contributions. | Choose a contributor licence agreement or decline outside code for now. Decide before the first pull request arrives. |
| The name | "Vendetta" is a common word, used by other software. | Check trademarks in the classes that matter and secure the domain and the GitHub organisation before any film is rendered with the wordmark. |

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
- Release workflow on a tag: binaries, checksums, the machine image to a public
  registry, release notes from the changelog.
- The site's build is triggered by a product release tag, so docs and screenshots
  follow the release.

## Versioning

- One version for the binaries, the web client, and the protocol; the iOS app keeps its
  build number.
- First public release: decide between 1.0 and 0.x. The repository's own rule is no
  compatibility guarantees. 0.x says that honestly; 1.0 reads as a promise. I'd ship 0.9
  and call it a public beta in the README only, not on the site's hero.
- An upgrade path that works: `vendetta upgrade` or rerun the installer `[NEED: decide]`.

## First run

The first ten minutes are the launch. Before going public, a clean-machine test by
someone else, watched:

- Installer on Ubuntu LTS, Fedora, Arch, and macOS, with and without tmux, with one
  provider installed.
- `vendetta` with no arguments says what to do next.
- Pairing a phone browser without a tailnet prepared in advance.
- An agent started, a question answered from the phone.
- Uninstall leaves the providers' settings as they were.

Every stumble becomes a fix or a troubleshooting entry.

## Launch

Order:

- Private: repository hygiene, binaries, installer, docs, site on a preview URL, films.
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

What to measure, without tracking people: stars, installer downloads from the release
assets, waitlist addresses, issues opened in the first week, and how many first-run
testers reached a paired phone.
