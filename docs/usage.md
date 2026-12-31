# Usage

The **Usage** screen lays out one card per login for every provider quota Vendetta reads from
running sessions and local caches, with no extra sign-in or credentials. Turn it on with
`[plugins.usage]` in `config.toml`; the worker supervises `vendetta-usage`, and every app
(**web**, **iPhone**, and the chooser's plugin tabs) shows the same page.

## What each card shows

Each card pairs the login's icon with the login name and plan in the header (for example
`Claude · Owner · Max 20x`), adds a small line listing which harnesses use that login when it
adds more than the title says (such as `Claude Code, omp`, or `omp` under `OpenAI`), and then
lists its quota windows as meters showing percentage used and when each window resets. When
multiple harnesses share one login, their readings merge into that login's single card and keep
the freshest reading for each window:

- **Claude.** One card per login: the coordinator's shared one, this computer's own, and `omp`'s
  Anthropic/Claude provider, with the plan tier (`Max 20x`, `Max 5x`, `Pro`), 5-hour and weekly
  meters, and model sub-windows (`Weekly · Opus`, `Weekly · Sonnet`) when present. The limits come
  with every answer Claude gives, headless agents and sandboxes included. A login nobody uses
  here and with no known limit has no card; other people's limits stay theirs.
- **Antigravity.** One card per Google login, whichever of your linked computers has it, also
  while no agent runs there, with model-tier meters from `harness-agy`
  (`Gemini Models`, `Claude and GPT models`, and other reported pools) and any `omp` Google
  Antigravity usage, showing 5-hour and weekly usage and reset times. Computers on one login
  share a card with the higher reading, told by their windows resetting at the same moment;
  two logins make two cards, each named by its computers. A computer that is away or runs an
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
otherwise uniform, and the figure at the rail's foot is the highest percentage used across all
windows but the Antigravity of other computers.

## Refresh

The header shows an **As of** timestamp and updates automatically as agents, proxy holders,
people, sandboxes, coordinator links, or harnesses change (with a 60-second backstop while live
sessions run). Select **Refresh** in the header to trigger an immediate re-read.
Other computers are asked for their Antigravity limits when you open the page or select
**Refresh**, and each minute while the page stays open.

## Privacy and credentials

`vendetta-usage` never asks for passwords or API keys, never stores credentials or prompts,
and never copies email addresses or session text onto the Usage page. Local `~/.claude.json`
reads extract only the plan label and cached window utilization, and `omp-limits.json`
contains only anonymous window percentages and reset timestamps. Your computers tell each other
Antigravity's window names, percentages, and reset times and nothing of the login; sandboxes,
hosts Vendetta made, and other people's computers are told none.
