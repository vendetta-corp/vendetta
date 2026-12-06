// Which screenshot shows a capability on an app, by the media library's manifest slug,
// and the order the site lists groups and capabilities in: what people reach for first.
import fs from "node:fs";
import path from "node:path";
import { srcset } from "./media";

const shots: Record<string, Partial<Record<string, string>>> = {
  "See every agent by project": { ios: "screen-iphone-still", web: "screen-browser-web", tui: "still-chooser" },
  "Overview dashboard": { web: "still-overview-web", tui: "screen-terminal" },
  "Find agents that need you": { web: "overview-answer-web", tui: "chooser-question" },
  "Search agents and chats": { web: "search-web" },
  "Answer an agent's question": { ios: "question-buttons-still", web: "question-buttons-web", tui: "agent-question" },
  "Approve or deny a permission request": { ios: "approval-still", web: "approval-web" },
  "Send a prompt": { ios: "still-ios-chat", web: "still-chat-web", tui: "still-agent-terminal" },
  "Queue messages for after the turn": { web: "queue-web" },
  "Working line": { ios: "working-line-still", web: "working-line-web" },
  "Usage and context": { web: "usage-web" },
  "See the agent's terminal": { tui: "chooser-preview" },
  "Start a new agent": { ios: "new-agent-still", web: "new-agent-web" },
  "Resume an exited conversation": { web: "restore-web", tui: "restore" },
  "Switch model and effort of a running agent": { web: "model-effort-web" },
  "Start a manager": { ios: "new-manager" },
  "See teams under their manager": { web: "team-tree-web" },
  "Voice notes": { ios: "voice-note-still", web: "voice-note-web" },
  "Listen to a reply": { ios: "listen-still", web: "listen-web" },
  "Voice mode": { ios: "voice-mode" },
  "Edit narration cues": { ios: "cue-sheet-still", web: "cue-sheet-web" },
  "Mark up an agent's photo": { ios: "marks-photo-ios" },
  "Mark frames and segments of a video": { ios: "marks-video-still", web: "marks-video-web" },
  "Mark audio": { web: "marks-audio-web" },
  "Interactive pages in a chat": { web: "page-pinned-web" },
  "Plugin pages and menu items": { web: "plugin-page-web" },
  "Read a diff": { web: "change-diff-web" },
  "Issues and pull requests": { web: "forges-issues-web" },
  "Start an agent on an issue": { web: "forges-item-web" },
  "Personal tasks": { web: "still-tasks-web" },
  "Run, pause, and check schedules": { web: "schedule-history-web" },
  "Webhooks": { web: "webhook-run-web" },
  "Alerts": { ios: "alert-timer" },
  "Desktop HUD": { desktop: "hud" },
  "Agent titles in tmux tabs": { desktop: "tab-labels" },
  "Approve a secret request": { web: "secret-request-web" },
  "Set up vaults": { web: "secrets-settings-web" },
  "Add a person": { ios: "add-person" },
  "Share a project": { ios: "share-project-still", web: "share-project-web" },
  "Manage a person": { web: "still-settings-people-web" },
  "Sandbox projects": { web: "sandbox-project-web" },
  "Simple and Advanced": { ios: "simple-mode", web: "simple-advanced-web" },
  "Settings": { ios: "advanced-mode" },
  "Keyboard navigation": { tui: "chooser-jump" },
  "Profiles and compact mode": { tui: "chooser-compact" },
};

/** Groups, most used first; within each, the capabilities named here lead, in this order. */
export const priority: [string, string[]][] = [
  ["Questions and chat", ["Answer an agent's question", "Approve or deny a permission request", "Send a prompt", "Give a custom answer", "Answer approvals by voice", "Queue messages for after the turn", "Interrupt a turn", "Answer Claude's own terminal prompts", "Multi-step questions", "Reply with a quote", "Slash commands", "Mention agents, tasks, and attachments", "Find words in a chat"]],
  ["Agents and what they do", ["See every agent by project", "Find agents that need you", "Overview dashboard", "Working line", "Replies as they stream", "See the agent's terminal", "Progress plan (todos)", "Subagents", "Usage and context", "Search agents and chats", "Tool calls", "Thinking"]],
  ["Running agents and teams", ["Start a new agent", "Talk to the Master", "Start a manager", "See teams under their manager", "Resume an exited conversation", "Stop an agent", "Pick where it runs", "Switch model and effort of a running agent", "Manager relays for muted members", "Command mode"]],
  ["Changes, pages, and apps", ["Read a diff", "Comment on code", "List an agent's changes", "Interactive pages in a chat", "Issues and pull requests", "Start an agent on an issue", "Comments follow the code", "Pin pages", "Browse the marketplace"]],
  ["Voice, photos, and video", ["Voice notes", "Voice mode", "Voice calls", "Listen to a reply", "Send photos and files", "Mark up an agent's photo", "Dictation", "Mark frames and segments of a video", "Media from agents", "Edit a photo before sending"]],
  ["Schedules and alerts", ["Alerts", "Push notifications", "Create and edit schedules", "Personal tasks", "Run, pause, and check schedules", "Webhooks", "Timers", "Desktop HUD", "Status Live Activity", "Agent Live Activities", "Follow-ups agents schedule for themselves"]],
  ["Passwords and sharing", ["Approve a secret request", "Share a project", "Add a person", "Use secrets in commands", "Fill a browser page", "Grants and audit", "Set up vaults", "Sharing list"]],
  ["Machines, plugins, and keys", ["Sandbox projects", "Fleet of workers", "VM hosts", "Plugin pages and menu items", "Keyboard navigation", "Pair devices", "Settings", "Simple and Advanced", "Resources page"]],
];

export const ordered = <G extends { name: string; capabilities: { name: string }[] }>(groups: G[]): G[] =>
  priority
    .map(([name, lead]) => {
      const g = groups.find((x) => x.name === name);
      if (!g) throw new Error(`capability order: no group "${name}"`);
      const rank = (n: string) => (lead.includes(n) ? lead.indexOf(n) : lead.length);
      return { ...g, capabilities: [...g.capabilities].sort((a, b) => rank(a.name) - rank(b.name)) };
    })
    .concat(groups.filter((g) => !priority.some(([n]) => n === g.name)));

export interface Shot { slug: string; alt: string; frame: string; dark?: string; light?: string }

const manifestDir = path.resolve(process.cwd(), "../media/manifest");
const cache = new Map<string, Shot | undefined>();

/** The screenshot for a capability on an app, as WebP srcsets for dark and light, if the library has one. */
export function shot(capability: string, app: string): Shot | undefined {
  const slug = shots[capability]?.[app];
  if (!slug) return undefined;
  if (!cache.has(slug)) {
    const file = path.join(manifestDir, `${slug}.json`);
    if (!fs.existsSync(file)) throw new Error(`capability shots: no manifest ${slug}`);
    const m = JSON.parse(fs.readFileSync(file, "utf8"));
    const dark = srcset(m.kind === "still" ? m.src : m.poster);
    if (!dark) throw new Error(`capability shots: no sized copies of ${slug}`);
    cache.set(slug, { slug, alt: m.alt, frame: m.frame, dark, light: m.srcLight ? srcset(m.srcLight) : undefined });
  }
  return cache.get(slug);
}
