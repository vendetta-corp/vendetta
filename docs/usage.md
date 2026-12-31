# Usage

The **Usage** screen lays out one card per subscription for every provider quota Vendetta reads from
running sessions and local caches, with no extra sign-in or credentials. Turn it on with
`[plugins.usage]` in `config.toml`; the worker supervises `vendetta-usage`, and every app
(**web**, **iPhone**, and the chooser's plugin tabs) shows the same page.

## What each card shows

Each card is headed by the subscription's icon, name, and plan (for example
`Claude · Max 20x`), says the email of its account where it is known, adds a small line listing which harnesses use it when it
adds more than the title says (such as `Claude Code, omp`, or `omp` under `OpenAI`), and then
lists its quota windows as meters showing percentage used and when each window resets. When
multiple harnesses share one login, their readings merge into its single card and keep
the freshest reading for each window. Two subscriptions that read the same are numbered
(`Claude 2 · Max 20x`). Claude's email comes from the account it names in `.claude.json`,
Antigravity's from its login file (not where a keyring holds the login); Codex, `omp`, and other
people's logins show none:

- **Claude.** One card per subscription, wherever it is signed in: the coordinator's login, this
  computer's, and `omp`'s Anthropic/Claude provider share a card when they are one account. It
  shows the plan tier (`Max 20x`, `Max 5x`, `Pro`), 5-hour and weekly
  meters, and model sub-windows (`Weekly · Opus`, `Weekly · Sonnet`) when present. The limits come
  with every answer Claude gives, headless agents and sandboxes included. A login nobody uses
  here and with no known limit has no card; other people's limits stay theirs.
- **Antigravity.** One card per Google login, whichever of your linked computers has it, also
  while no agent runs there, with model-tier meters from `harness-agy`
  (`Gemini Models`, `Claude and GPT models`, and other reported pools) and any `omp` Google
  Antigravity usage, showing 5-hour and weekly usage and reset times. Computers on one login
  share a card with the higher reading, told by their emails or by their windows resetting at the
  same moment; two logins make two cards. A computer that is away or runs an
  older Vendetta adds no card, and the app of a single computer shows that computer's alone.
- **Codex / ChatGPT.** One card for the ChatGPT login with plan label and 5-hour and weekly
  meters, merging Codex and `omp` (`openai-codex`) readings.
- **Other `omp` logins.** Only an `omp` provider on a login no other harness uses (for example
  an OpenAI API key or Z.ai) gets its own card, named by that login, from
  `$XDG_STATE_HOME/vendetta/omp-limits.json`, automatically dropping expired windows.

Desktop lays the cards out in a responsive grid; on a phone they stack into a single column.
A reading older than two minutes says when it was read (`as of 14:05`), and one of unknown age says
so. A window past its reset is dropped. A card without limits says they come with the next answer.
A meter turns its warning colour when a window approaches or hits its limit; cards stay
otherwise uniform. **Usage** in the apps' navigation shows a figure only when a subscription is
at 80% or more of a limit, with its name (`Claude 85%`; the web app's rail shows a dot, and the
name and figure in its tooltip). The Antigravity of other computers doesn't count there.

## Refresh

The header shows an **As of** timestamp and updates automatically as agents, proxy holders,
people, sandboxes, coordinator links, or harnesses change (with a 60-second backstop while live
sessions run). Select **Refresh** in the header to trigger an immediate re-read.
Other computers are asked for their Antigravity limits when you open the page or select
**Refresh**, and each minute while the page stays open.

## Privacy and credentials

`vendetta-usage` never asks for passwords or API keys, and never stores credentials, prompts,
or session text. The Usage page names each account's email: yours alone to see. Local `~/.claude.json`
reads extract only the plan label, the email, cached window utilization, and a hash of the account that
tells whether two logins are one subscription, and `omp-limits.json`
contains only anonymous window percentages and reset timestamps. Your computers tell each other
Antigravity's window names, percentages, and reset times, and each login's email; sandboxes,
hosts Vendetta made, and other people's computers are told none.
