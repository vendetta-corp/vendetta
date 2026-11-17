//! The landing page's questions. Answers follow the product README.
import { TESTFLIGHT_URL, docs } from "../lib/site";

const testflight = TESTFLIGHT_URL
  ? `Yes, on <a class="link" href="${TESTFLIGHT_URL}">TestFlight</a>.`
  : "Yes, on TestFlight. TestFlight link coming.";

export const faq = [
  {
    q: "Do I need tmux?",
    a: `No. Agents in any terminal are listed and can be messaged, stopped, and scheduled, and Claude Code, omp, and OpenCode take prompts natively. tmux adds pane navigation, live terminal previews, and managed agents, and Codex, Gemini, and Aider need it for remote prompts. <a class="link" href="${docs("using/chooser")}">Without a host</a>`,
  },
  {
    q: "What leaves my machine?",
    a: "Nothing, until you turn something on. Telegram and Discord see what those chats show, a transcription provider gets your voice notes, and ntfy and push get alert text. The apps connect to your own machine.",
  },
  {
    q: "Can I approve a tool call from my phone?",
    a: "For Claude Code, yes, in the iPhone or web app: the chat shows a card with the command or edit and why Claude asks, with Allow once and Deny. Other providers, and a subagent's dialog, you approve at the terminal, which the chooser can reach over SSH.",
  },
  {
    q: "Is there an iPhone app?",
    a: `${testflight} The web client works on any phone.`,
  },
  {
    q: "What happens if I message an agent while it's working?",
    a: "It gets your message as a normal prompt, the same as typing it. Vendetta doesn't interrupt the turn, and a refused message is never replayed later.",
  },
  {
    q: "Does a Master have to run?",
    a: "No. It is optional, and nothing else depends on it.",
  },
  {
    q: "An agent shows as unknown. Why?",
    a: `Its integration isn't loaded. Install it, and restart the agent or trust its hooks. <a class="link" href="${docs("start/install")}">Provider integrations</a>`,
  },
];
