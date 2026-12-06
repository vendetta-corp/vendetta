//! The prompt the install page and the README offer to paste into an agent: it installs
//! Vendetta, then sets up the owner's config by asking them, from the docs. Its text is
//! website/shared/agent-install-prompt.txt; scripts/sync-shared.mjs checks the README has it.
import prompt from "../../../shared/agent-install-prompt.txt?raw";

export const AGENT_INSTALL_PROMPT = prompt.trimEnd();
