// Which screenshot shows a capability on an app, by the media library's manifest slug,
// and the order the site lists groups and capabilities in: what people reach for first.
import fs from "node:fs";
import path from "node:path";
import { srcset } from "./media";

const shots: Record<string, Partial<Record<string, string>>> = {
  "See every agent by project": { ios: "screen-iphone-still", web: "screen-browser", tui: "tui-projects" },
  "Overview dashboard": { web: "still-overview", tui: "tui-overview" },
  "Find agents that need you": { web: "overview-answer", tui: "tui-needs-you" },
  "Search agents and chats": { web: "search", tui: "tui-search" },
  "Answer an agent's question": { ios: "question-buttons-still", web: "still-question-focus", tui: "tui-chat-question" },
  "Approve or deny a permission request": { ios: "approval-still", web: "still-approval-focus", tui: "tui-chat-approval" },
  "Send a prompt": { ios: "still-ios-chat", web: "still-chat-focus", tui: "still-agent-terminal" },
  "Queue messages for after the turn": { web: "queue" },
  "Working line": { ios: "working-line-still", web: "working-turn-focus", tui: "tui-chat-turn" },
  "Usage and context": { web: "usage", tui: "tui-chat-usage" },
  "See the agent's terminal": { web: "terminal-view-focus", tui: "chooser-preview" },
  "Start a new agent": { ios: "new-agent-still", web: "new-agent-focus", tui: "tui-new-agent" },
  "Resume an exited conversation": { web: "history-focus", tui: "restore" },
  "Switch model and effort of a running agent": { web: "model-effort", tui: "tui-chat-usage" },
  "Start a manager": { ios: "new-manager", web: "new-manager-focus", tui: "tui-new-manager" },
  "See teams under their manager": { web: "team-tree", tui: "tui-team-fold" },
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
  "Read a diff": { web: "change-diff", tui: "tui-diff" },
  "Issues and pull requests": { web: "forges-issues", tui: "tui-issues" },
  "Start an agent on an issue": { web: "forges-item" },
  "Personal tasks": { web: "still-tasks-focus", tui: "tui-tasks" },
  "Create and edit schedules": { web: "still-schedules-focus", tui: "tui-schedule-new" },
  "Run, pause, and check schedules": { web: "schedule-history", tui: "tui-schedules" },
  "Webhooks": { web: "webhook-run" },
  "Alerts": { ios: "alert-timer", web: "alerts-focus" },
  "Desktop HUD": { desktop: "hud" },
  "Agent titles in tmux tabs": { desktop: "tab-labels" },
  "Approve a secret request": { web: "secret-request", tui: "tui-secret-request" },
  "Set up vaults": { web: "secrets-settings", tui: "tui-secrets" },
  "Add a person": { ios: "add-person", web: "add-person-focus" },
  "Share a project": { ios: "share-project-still", web: "share-project-focus" },
  "Manage a person": { web: "person-focus", tui: "tui-people" },
  "Sandbox projects": { web: "sandbox-project" },
  "Simple and Advanced": { ios: "simple-mode", web: "settings-focus" },
  "Settings": { ios: "advanced-mode", web: "settings-focus" },
  "Keyboard navigation": { web: "shortcuts-focus", tui: "chooser-jump" },
  "Profiles and compact mode": { tui: "chooser-compact" },
  "Pick where it runs": { web: "pick-place-focus", tui: "tui-new-agent" },
  "Tool calls": { web: "working-turn-focus", tui: "tui-chat-turn" },
  "Thinking": { web: "working-turn-focus" },
  "Subagents": { web: "working-turn-focus" },
  "Replies as they stream": { web: "working-turn-focus", tui: "tui-chat-turn" },
  "Progress plan (todos)": { web: "plan-focus" },
  "Usage limits and expired logins": { web: "limits-focus" },
  "Agent detail column": { web: "limits-focus" },
  "Multi-step questions": { web: "question-steps-focus" },
  "Give a custom answer": { web: "custom-answer-focus", tui: "tui-chat-question" },
  "Answer Claude's own terminal prompts": { web: "terminal-prompt-focus" },
  "Messages wait behind an open question": { web: "waiting-message-focus" },
  "Stop an agent": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Delete an agent": { web: "chat-menu-focus", tui: "tui-close" },
  "Rename an agent": { web: "chat-menu-focus", tui: "tui-rename" },
  "Mute an agent": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Keep a conversation": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Ephemeral chats": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Interrupt a turn": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Restart on a newer harness build": { web: "chat-menu-focus", tui: "tui-chat-menu" },
  "Slash commands": { web: "slash-focus" },
  "Mention agents, tasks, and attachments": { web: "mention-focus" },
  "Reply with a quote": { web: "quote-focus" },
  "Find words in a chat": { web: "find-focus", tui: "tui-chat-find" },
  "Chat picture": { web: "chat-picture-focus", tui: "tui-chat-menu" },
  "Add or remove managers": { web: "managers-focus", tui: "tui-chat-menu" },
  "Team model and effort": { web: "team-model-focus", tui: "tui-new-manager" },
  "Timers": { web: "alerts-focus" },
  "Delivery status": { web: "voice-note-focus" },
  "Command mode": { web: "command-mode-focus" },
  "Talk to the Master": { web: "master-focus", tui: "tui-chats" },
  "Media from agents": { web: "agent-photo-focus" },
  "Media viewer": { web: "media-viewer-focus" },
  "Filter the overview": { web: "overview-filter-focus", tui: "tui-overview-filter" },
  "Browse the marketplace": { web: "apps-focus", tui: "tui-apps" },
  "App sources and review": { web: "apps-focus", tui: "tui-apps" },
  "Make your own app": { web: "apps-focus" },
  "List an agent's changes": { web: "changes-focus", tui: "tui-changes" },
  "Task calendar": { web: "calendar-focus", tui: "tui-calendar" },
  "Activity history": { web: "history-focus", tui: "tui-history-attention" },
  "Layouts": { web: "projects-layout-focus", tui: "tui-tree" },
  "Drafts": { web: "drafts-focus" },
  "Edit a project's name, colour, default place": { web: "project-settings-focus", tui: "tui-edit-project" },
  "Jump to a chat by name": { web: "jump-focus", tui: "tui-switcher" },
  "Shortcut help": { web: "shortcuts-focus", tui: "chooser-help" },
  "Rebind shortcuts": { web: "rebind-focus" },
  "Connections (GitHub)": { web: "settings-focus" },
  "Appearance": { web: "appearance-focus" },
  "Push notifications": { web: "notifications-focus" },
  "Pair devices": { web: "pair-focus" },
  "Sharing list": { web: "person-sharing-focus", tui: "tui-people" },
  "Connect a person's device": { web: "connect-device-focus" },
  "Notes between people in a shared chat": { web: "shared-chat-focus" },
  "VM hosts": { web: "hosts-focus" },
  "Captions and text tracks": { web: "captions-focus" },
  "Send videos": { web: "video-chat-focus" },
  "Background work": { web: "background-focus" },
  "Startup progress": { web: "startup-focus" },
  "Stale status": { web: "stale-focus" },
  "Collapse in-between responses": { web: "collapse-focus", tui: "tui-chat-turn" },
  "Auto-delete stopped conversations": { web: "auto-delete-focus" },
  "Claude Code, Codex, omp, OpenCode, Antigravity CLI": { web: "providers-focus" },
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
  "Grants and audit": { web: "grants-focus", tui: "tui-secrets" },
  "Publish on your tailnet": { web: "tailnet-focus" },
  "Claude and git logins without copies": { web: "logins-focus" },
  "Fleet of workers": { web: "fleet-focus" },
  "Work in a project shared with you": { web: "shared-with-you-focus" },
  "Sandboxes on SSH hosts": { web: "ssh-sandbox-focus" },
  "VM sandboxes": { web: "vm-sandbox-focus" },
  "Projects by repository and checkout": { tui: "tui-checkouts" },
};

/** Groups, most used first; within each, the capabilities named here lead, in this order. */
export const priority: [string, string[]][] = [
  ["Questions and chat", ["Answer an agent's question", "Approve or deny a permission request", "Send a prompt", "Give a custom answer", "Answer approvals by voice", "Queue messages for after the turn", "Interrupt a turn", "Answer Claude's own terminal prompts", "Multi-step questions", "Reply with a quote", "Slash commands", "Mention agents, tasks, and attachments", "Find words in a chat"]],
  ["Agents and what they do", ["See every agent by project", "Claude Code, Codex, omp, OpenCode, Antigravity CLI", "Find agents that need you", "Overview dashboard", "Working line", "Replies as they stream", "See the agent's terminal", "Progress plan (todos)", "Subagents", "Usage and context", "Search agents and chats", "Tool calls", "Thinking"]],
  ["Running agents and teams", ["Start a new agent", "Talk to the Master", "Start a manager", "See teams under their manager", "Resume an exited conversation", "Stop an agent", "Pick where it runs", "Switch model and effort of a running agent", "Manager relays for muted members", "Command mode"]],
  ["Pages and apps", ["Interactive pages in a chat", "Browse the marketplace", "Make your own app", "Give an app to an agent", "Pin pages", "Home Screen pins", "App sources and review"]],
  ["Code changes and issues", ["Read a diff", "Comment on code", "List an agent's changes", "Issues and pull requests", "Start an agent on an issue", "Comments follow the code"]],
  ["Voice, photos, and video", ["Voice notes", "Voice mode", "Voice calls", "Listen to a reply", "Send photos and files", "Mark up an agent's photo", "Dictation", "Mark frames and segments of a video", "Media from agents", "Edit a photo before sending"]],
  ["Schedules and alerts", ["Alerts", "Push notifications", "Create and edit schedules", "Personal tasks", "Run, pause, and check schedules", "Webhooks", "Timers", "Desktop HUD", "Status Live Activity", "Agent Live Activities", "Follow-ups agents schedule for themselves"]],
  ["Passwords and sharing", ["Approve a secret request", "Share a project", "MCP gateway", "Claude and git logins without copies", "Add a person", "Use secrets in commands", "Fill a browser page", "Grants and audit", "Set up vaults", "Sharing list"]],
  ["Machines, plugins, and keys", ["Sandbox projects", "Fleet of workers", "VM sandboxes", "VM hosts", "Sandboxes on SSH hosts", "Install plugins", "Your own plugins", "Plugin pages and menu items", "Keyboard navigation", "Pair devices", "Settings", "Simple and Advanced", "Resources page"]],
];

/**
 * The short list the section opens on: groups of its own, each capability shown on the app
 * named, and for one whose engine you pick, what it can run on.
 */
export const main: [string, string, [string, string, string?][]][] = [
  ["Answer from anywhere", "Questions, approvals, and finished replies reach your phone, browser, or terminal.", [
    ["Answer an agent's question", "ios"], ["Approve or deny a permission request", "web"],
    ["Voice notes", "ios", "Transcribed by a program of yours such as whisper.cpp, by ElevenLabs, or with your ChatGPT login"],
    ["Listen to a reply", "ios", "Read aloud by a local voice such as Piper, or by ElevenLabs"],
    ["Voice mode", "ios", "Your transcription and reading voice, or a real-time call through ElevenLabs"],
    ["Alerts", "ios", "Also to Telegram, Discord, ntfy, or desktop notifications"],
  ]],
  ["Every agent at a glance", "All your agents by project, and what each one is doing now.", [
    ["See every agent by project", "tui", "Claude Code, Codex, omp, OpenCode, and Antigravity CLI, each through its own plugin"],
    ["Find agents that need you", "web"], ["Working line", "ios"],
    ["See the agent's terminal", "web", "Agents run in tmux or Kitty"],
  ]],
  ["Run a team", "Start agents, put managers over them, and schedule work for later.", [
    ["Start a new agent", "web"], ["See teams under their manager", "web"], ["Talk to the Master", "web"], ["Create and edit schedules", "web"],
  ]],
  ["Review their work", "Diffs and issues, and marks on the photos and videos agents send.", [
    ["Comment on code", "web"], ["Issues and pull requests", "web", "GitHub, GitLab, or Forgejo"],
    ["Mark up an agent's photo", "ios"], ["Mark frames and segments of a video", "ios"],
  ]],
  ["Pages, apps, and plugins", "Pages agents make for you, apps from a marketplace, and plugins that add their own pages.", [
    ["Interactive pages in a chat", "web"], ["Browse the marketplace", "web"], ["Install plugins", "web"], ["Your own plugins", "web"],
  ]],
  ["Secrets, people, machines", "Approve each use of a password, share projects, run agents in sandboxes.", [
    ["Approve a secret request", "web", "Proton Pass, or another password manager through a plugin"],
    ["Share a project", "ios"],
    ["Sandbox projects", "web", "Docker, Podman, or a VM"],
    ["Fleet of workers", "web"],
  ]],
];

export const ordered =<G extends { name: string; capabilities: { name: string }[] }>(groups: G[]): G[] =>
  priority
    .map(([name, lead]) => {
      const g = groups.find((x) => x.name === name);
      if (!g) throw new Error(`capability order: no group "${name}"`);
      const rank = (n: string) => (lead.includes(n) ? lead.indexOf(n) : lead.length);
      return { ...g, capabilities: [...g.capabilities].sort((a, b) => rank(a.name) - rank(b.name)) };
    })
    .concat(groups.filter((g) => !priority.some(([n]) => n === g.name)));

export interface Shot { slug: string; alt: string; frame: string; surface?: string; dark?: string; light?: string }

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
    cache.set(slug, { slug, alt: m.alt, frame: m.frame, surface: m.surface, dark, light: m.srcLight ? srcset(m.srcLight) : undefined });
  }
  return cache.get(slug);
}
