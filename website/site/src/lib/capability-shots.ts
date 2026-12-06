// Which screenshot shows a capability on an app, by the media library's manifest slug,
// and the order the site lists groups and capabilities in: what people reach for first.
import fs from "node:fs";
import path from "node:path";
import { srcset } from "./media";

const shots: Record<string, Partial<Record<string, string>>> = {
  "See every agent by project": { ios: "screen-iphone-still", web: "screen-browser", tui: "still-chooser" },
  "Overview dashboard": { web: "still-overview", tui: "screen-terminal" },
  "Find agents that need you": { web: "overview-answer", tui: "chooser-question" },
  "Search agents and chats": { web: "search" },
  "Answer an agent's question": { ios: "question-buttons-still", web: "still-question-focus", tui: "agent-question" },
  "Approve or deny a permission request": { ios: "approval-still", web: "still-approval-focus" },
  "Send a prompt": { ios: "still-ios-chat", web: "still-chat-focus", tui: "still-agent-terminal" },
  "Queue messages for after the turn": { web: "queue" },
  "Working line": { ios: "working-line-still", web: "working-turn-focus" },
  "Usage and context": { web: "usage" },
  "See the agent's terminal": { web: "terminal-view-focus", tui: "chooser-preview" },
  "Start a new agent": { ios: "new-agent-still", web: "new-agent-focus" },
  "Resume an exited conversation": { web: "history-focus", tui: "restore" },
  "Switch model and effort of a running agent": { web: "model-effort" },
  "Start a manager": { ios: "new-manager", web: "new-manager-focus" },
  "See teams under their manager": { web: "team-tree" },
  "Voice notes": { ios: "voice-note-still", web: "voice-note-focus" },
  "Listen to a reply": { ios: "listen-still", web: "listen-focus" },
  "Voice mode": { ios: "voice-mode", web: "voice-mode-focus" },
  "Edit narration cues": { ios: "cue-sheet-still", web: "marks-video-focus" },
  "Mark up an agent's photo": { ios: "marks-photo-ios", web: "marks-photo" },
  "Mark frames and segments of a video": { ios: "marks-video-still", web: "marks-video-focus" },
  "Mark audio": { web: "marks-audio" },
  "Interactive pages in a chat": { web: "page-chat-focus" },
  "Plugin pages and menu items": { web: "plugin-page" },
  "Comment on code": { web: "change-diff-full" },
  "Read a diff": { web: "change-diff" },
  "Issues and pull requests": { web: "forges-issues" },
  "Start an agent on an issue": { web: "forges-item" },
  "Personal tasks": { web: "still-tasks-focus" },
  "Create and edit schedules": { web: "still-schedules-focus" },
  "Run, pause, and check schedules": { web: "schedule-history" },
  "Webhooks": { web: "webhook-run" },
  "Alerts": { ios: "alert-timer", web: "alerts-focus" },
  "Desktop HUD": { desktop: "hud" },
  "Agent titles in tmux tabs": { desktop: "tab-labels" },
  "Approve a secret request": { web: "secret-request" },
  "Set up vaults": { web: "secrets-settings" },
  "Add a person": { ios: "add-person", web: "add-person-focus" },
  "Share a project": { ios: "share-project-still", web: "share-project-focus" },
  "Manage a person": { web: "person-focus" },
  "Sandbox projects": { web: "sandbox-project" },
  "Simple and Advanced": { ios: "simple-mode", web: "settings-focus" },
  "Settings": { ios: "advanced-mode", web: "settings-focus" },
  "Keyboard navigation": { web: "shortcuts-focus", tui: "chooser-jump" },
  "Profiles and compact mode": { tui: "chooser-compact" },
  "Pick where it runs": { web: "pick-place-focus" },
  "Tool calls": { web: "working-turn-focus" },
  "Thinking": { web: "working-turn-focus" },
  "Subagents": { web: "working-turn-focus" },
  "Replies as they stream": { web: "working-turn-focus" },
  "Progress plan (todos)": { web: "plan-focus" },
  "Usage limits and expired logins": { web: "limits-focus" },
  "Agent detail column": { web: "limits-focus" },
  "Multi-step questions": { web: "question-steps-focus" },
  "Give a custom answer": { web: "custom-answer-focus" },
  "Answer Claude's own terminal prompts": { web: "terminal-prompt-focus" },
  "Messages wait behind an open question": { web: "waiting-message-focus" },
  "Stop an agent": { web: "chat-menu-focus" },
  "Delete an agent": { web: "chat-menu-focus" },
  "Rename an agent": { web: "chat-menu-focus" },
  "Mute an agent": { web: "chat-menu-focus" },
  "Keep a conversation": { web: "chat-menu-focus" },
  "Ephemeral chats": { web: "chat-menu-focus" },
  "Interrupt a turn": { web: "chat-menu-focus" },
  "Restart on a newer harness build": { web: "chat-menu-focus" },
  "Slash commands": { web: "slash-focus" },
  "Mention agents, tasks, and attachments": { web: "mention-focus" },
  "Reply with a quote": { web: "quote-focus" },
  "Find words in a chat": { web: "find-focus" },
  "Chat picture": { web: "chat-picture-focus" },
  "Add or remove managers": { web: "managers-focus" },
  "Team model and effort": { web: "team-model-focus" },
  "Timers": { web: "alerts-focus" },
  "Delivery status": { web: "voice-note-focus" },
  "Command mode": { web: "command-mode-focus" },
  "Talk to the Master": { web: "master-focus" },
  "Media from agents": { web: "agent-photo-focus" },
  "Media viewer": { web: "media-viewer-focus" },
  "Filter the overview": { web: "overview-filter-focus" },
  "Browse the marketplace": { web: "apps-focus" },
  "App sources and review": { web: "apps-focus" },
  "Make your own app": { web: "apps-focus" },
  "List an agent's changes": { web: "changes-focus" },
  "Task calendar": { web: "calendar-focus" },
  "Activity history": { web: "history-focus", tui: "restore" },
  "Layouts": { web: "projects-layout-focus" },
  "Drafts": { web: "drafts-focus" },
  "Edit a project's name, colour, default place": { web: "project-settings-focus" },
  "Jump to a chat by name": { web: "jump-focus", tui: "chooser-jump" },
  "Shortcut help": { web: "shortcuts-focus", tui: "chooser-help" },
  "Rebind shortcuts": { web: "rebind-focus" },
  "Connections (GitHub)": { web: "settings-focus" },
  "Appearance": { web: "appearance-focus" },
  "Push notifications": { web: "notifications-focus" },
  "Pair devices": { web: "pair-focus" },
  "Sharing list": { web: "person-sharing-focus" },
  "Connect a person's device": { web: "connect-device-focus" },
  "Notes between people in a shared chat": { web: "shared-chat-focus" },
  "VM hosts": { web: "hosts-focus" },
  "Captions and text tracks": { web: "captions-focus" },
  "Send videos": { web: "video-chat-focus" },
  "Background work": { web: "background-focus" },
  "Startup progress": { web: "startup-focus" },
  "Stale status": { web: "stale-focus" },
  "Collapse in-between responses": { web: "collapse-focus" },
  "Auto-delete stopped conversations": { web: "auto-delete-focus" },
  "Claude Code, Codex, omp, OpenCode, Gemini CLI": { web: "providers-focus" },
  "Manager relays for muted members": { web: "manager-relay-focus" },
  "Pin chats": { web: "pin-chat-focus" },
  "Mark chats read": { web: "pin-chat-focus" },
  "Cards that can no longer be answered": { web: "unanswerable-focus" },
  "Answer approvals by voice": { web: "command-approval-focus" },
  "Send now or take back a waiting message": { web: "waiting-message-focus" },
  "Rich-text composer": { web: "format-focus" },
  "Links between chats": { web: "chat-link-focus" },
  "Banners for other chats": { web: "banner-focus" },
  "Quiet notes": { web: "quiet-note-focus" },
  "Voice calls": { web: "voice-call-focus" },
  "Send photos and files": { web: "attach-focus" },
  "Edit a photo before sending": { web: "photo-editor-focus" },
  "Choose transcription and narration": { web: "listening-focus" },
  "Pin pages": { web: "pin-page-focus" },
  "Home Screen pins": { web: "home-pins-focus" },
  "Give an app to an agent": { web: "give-app-focus" },
  "Comments follow the code": { web: "comments-follow-focus" },
  "Project file": { web: "project-file-focus" },
  "Follow-ups agents schedule for themselves": { web: "follow-up-focus" },
  "Choose a schedule's target": { web: "schedule-target-focus" },
  "Restart the worker notice": { web: "restart-notice-focus" },
  "Resources page": { web: "resources-focus" },
  "Agent scopes": { web: "scopes-focus" },
  "MCP gateway": { web: "mcp-gateway-focus" },
  "Install plugins": { web: "plugins-focus" },
  "Your own plugins": { web: "plugin-page" },
  "Grants and audit": { web: "grants-focus" },
  "Publish on your tailnet": { web: "tailnet-focus" },
  "Claude and git logins without copies": { web: "logins-focus" },
  "Fleet of workers": { web: "fleet-focus" },
  "Work in a project shared with you": { web: "shared-with-you-focus" },
  "Sandboxes on SSH hosts": { web: "ssh-sandbox-focus" },
  "VM sandboxes": { web: "vm-sandbox-focus" },
};

/** Groups, most used first; within each, the capabilities named here lead, in this order. */
export const priority: [string, string[]][] = [
  ["Questions and chat", ["Answer an agent's question", "Approve or deny a permission request", "Send a prompt", "Give a custom answer", "Answer approvals by voice", "Queue messages for after the turn", "Interrupt a turn", "Answer Claude's own terminal prompts", "Multi-step questions", "Reply with a quote", "Slash commands", "Mention agents, tasks, and attachments", "Find words in a chat"]],
  ["Agents and what they do", ["See every agent by project", "Claude Code, Codex, omp, OpenCode, Gemini CLI", "Find agents that need you", "Overview dashboard", "Working line", "Replies as they stream", "See the agent's terminal", "Progress plan (todos)", "Subagents", "Usage and context", "Search agents and chats", "Tool calls", "Thinking"]],
  ["Running agents and teams", ["Start a new agent", "Talk to the Master", "Start a manager", "See teams under their manager", "Resume an exited conversation", "Stop an agent", "Pick where it runs", "Switch model and effort of a running agent", "Manager relays for muted members", "Command mode"]],
  ["Pages and apps", ["Interactive pages in a chat", "Browse the marketplace", "Make your own app", "Give an app to an agent", "Pin pages", "Home Screen pins", "App sources and review"]],
  ["Code changes and issues", ["Read a diff", "Comment on code", "List an agent's changes", "Issues and pull requests", "Start an agent on an issue", "Comments follow the code"]],
  ["Voice, photos, and video", ["Voice notes", "Voice mode", "Voice calls", "Listen to a reply", "Send photos and files", "Mark up an agent's photo", "Dictation", "Mark frames and segments of a video", "Media from agents", "Edit a photo before sending"]],
  ["Schedules and alerts", ["Alerts", "Push notifications", "Create and edit schedules", "Personal tasks", "Run, pause, and check schedules", "Webhooks", "Timers", "Desktop HUD", "Status Live Activity", "Agent Live Activities", "Follow-ups agents schedule for themselves"]],
  ["Passwords and sharing", ["Approve a secret request", "Share a project", "MCP gateway", "Claude and git logins without copies", "Add a person", "Use secrets in commands", "Fill a browser page", "Grants and audit", "Set up vaults", "Sharing list"]],
  ["Machines, plugins, and keys", ["Sandbox projects", "Fleet of workers", "VM sandboxes", "VM hosts", "Sandboxes on SSH hosts", "Install plugins", "Your own plugins", "Plugin pages and menu items", "Keyboard navigation", "Pair devices", "Settings", "Simple and Advanced", "Resources page"]],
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
    // A shot not captured yet leaves the capability without one rather than breaking the page.
    const m = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : undefined;
    const dark = m && srcset(m.kind === "still" ? m.src : m.poster);
    if (!dark) console.warn(`capability shots: ${m ? "no sized copies of" : "no manifest"} ${slug}`);
    if (!dark) return undefined;
    cache.set(slug, { slug, alt: m.alt, frame: m.frame, dark, light: m.srcLight ? srcset(m.srcLight) : undefined });
  }
  return cache.get(slug);
}
