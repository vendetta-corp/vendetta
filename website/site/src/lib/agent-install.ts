//! The prompt the install page offers to paste into an agent: it installs Vendetta, then
//! sets up the owner's config by asking them, from the docs, never from guesses.
import { DOCS_URL, INSTALL_SCRIPT } from "./site";

export const AGENT_INSTALL_PROMPT = `Install Vendetta on this computer and set it up for me. Vendetta lets me watch and answer my coding agents from my phone. Docs: ${DOCS_URL}

Before installing:
- Check this is Linux on x86_64 or arm64, or macOS on Apple silicon, and that Claude Code, Codex, omp, OpenCode, or Gemini CLI is installed. Tell me if not.
- Show me the plugins (${DOCS_URL}/running/plugins/) and ask which I want. The usual ones are app, telegram, tui, overview, speech, and dictation, plus tmux and kitty when I use them.

Install:
- Run: ${INSTALL_SCRIPT} -s -- --plugins LIST --yes
  with LIST the plugins I picked, comma-separated. It starts the worker, and on Linux runs it at each login.
- Make sure ~/.local/bin is on my PATH, and check with: vendetta notify status

Set it up, asking me before each change:
- Edit ~/.config/vendetta/config.toml. Its comments and ${DOCS_URL}/running/configuration/ say what each key does. Run vendetta config check after each edit; the worker applies a saved config by itself.
- To reach it from my phone or browser, follow ${DOCS_URL}/start/connect/: publish the app's port privately (for example with Tailscale), set [plugins.app] public_url, then run vendetta app pair and show me the code.
- If I use tmux, ask which key should open the chooser and set it under [plugins.terminal-tmux.keys].
- For Telegram or Discord, follow ${DOCS_URL}/guides/telegram-discord/. Never ask me to paste a token into this chat: point the config at my password manager or an environment variable, or let me write it myself.
- Run vendetta notify test to send me a test alert.

Finish by telling me what you set up, what I still have to do (such as pairing my phone), and which running agents I should restart so they load Vendetta, you included.`;
