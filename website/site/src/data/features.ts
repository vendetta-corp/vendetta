//! Every feature in plan/features.md, grouped by where you are when you use it.
//! /features and /tour are built from this file.

export interface Feature { title: string; text: string; slug?: string; docs: string }
export interface Group { id: string; title: string; intro: string; features: Feature[] }

export const groups: Group[] = [
  {
    id: "desk",
    title: "At your desk",
    intro: "The chooser and the overview live in your terminal. The HUD and dictation sit over your windows.",
    features: [
      { title: "The chooser", slug: "chooser-jump", docs: "using/chooser", text: "<code>vendetta tui</code>, or a key you bind in the config, lists your projects with how many agents wait, work, and are ready. Every row has a jump hint, and one more key takes you to that agent." },
      { title: "A preview you can type into", slug: "chooser-preview", docs: "using/chooser", text: "The selected agent's terminal shows live beside the list. Type into it without leaving the chooser." },
      { title: "Compact mode over SSH", slug: "chooser-compact", docs: "using/chooser", text: "Below 100 columns the chooser drops to a compact layout, down to 20×6. It works over SSH from a phone." },
      { title: "The overview", slug: "overview-answer", docs: "using/overview", text: "Every agent in lanes: needs you, working, ready, ended today. Answer a question or an approval on its card." },
      { title: "Search, filters, and bulk actions", slug: "search", docs: "using/search-keyboard", text: "Search across names, paths, providers, and states, or filter to the agents that need you. Select several agents and act on them together." },
      { title: "Restore", slug: "restore", docs: "using/chooser", text: "Ended conversations stay listed for a week. Enter, or a message in the chat or topic, restores the exact one." },
      { title: "Changes", slug: "change-diff", docs: "using/changes", text: "Committed work shows as a change with its revisions and merged state, as a unified or side-by-side diff. Mark a line, a range, or a file, and the comment follows the code as it moves." },
      { title: "Agent states in tmux tabs", slug: "tab-labels", docs: "using/hud", text: "Each project gets an Agents tab, and tab labels carry each agent's state in the tmux status bar. They show over SSH too." },
      { title: "Desktop HUD", slug: "hud", docs: "using/hud", text: "Cards over your windows for agents, to-dos, and alerts. They never take the keyboard." },
      { title: "Your own HUD section", slug: "hud-section", docs: "using/hud-sections", text: "Any program can add a section to the HUD by printing JSON." },
      { title: "Dictation", slug: "dictation", docs: "using/voice", text: "Press a key and talk, and the words go to the agent in the focused window, or are pasted where there is none. A second key sends to the Master. On macOS dictation always pastes." },
      { title: "Layouts and keys", docs: "using/chooser", text: "Arrange the chooser's panels, or keep every project in one tree. Every key can be rebound." },
    ],
  },
  {
    id: "away",
    title: "Away from it",
    intro: "Every agent is a chat on the iPhone and in a browser. Telegram and Discord carry the same conversations.",
    features: [
      { title: "Questions as cards", slug: "question-buttons", docs: "using/apps", text: "Single or multi-select with a recommended option, steps with a review page, your own answer, or a note. The answer goes to that exact process." },
      { title: "Approvals", slug: "approval", docs: "using/apps", text: "Claude Code's permission dialog arrives with the command, the reason, and its own buttons. Only you answer it." },
      { title: "One conversation on every screen", slug: "one-conversation", docs: "using/apps", text: "The terminal, the browser, and the phone show the same agent, and a prompt from one appears in the others. Delivery marks say Waiting, Read, or Not delivered." },
      { title: "Voice notes", slug: "voice-note", docs: "using/voice", text: "Hold the mic and release to send, slide left to cancel, or slide up to lock and keep talking. The transcript shows under the waveform, and a note that fails is kept with Retry." },
      { title: "Listen", slug: "listen", docs: "using/voice", text: "Any reply read aloud, skipping code, tables, and thinking. A player bar pauses, jumps 15 seconds, and speeds up to 2×." },
      { title: "Voice mode", slug: "voice-mode", docs: "using/voice-mode", text: "A hands-free conversation. It sends when you pause, reads the reply, and listens again. Talk to Master starts it with the Master." },
      { title: "The working line and the plan", slug: "working-line", docs: "using/progress", text: "Above the composer: elapsed time, the tool call running now, and the step it's on. It opens to the agent's own todo list, live." },
      { title: "Lock screen", slug: "live-activity", docs: "using/progress", text: "A Live Activity counts the agents that need you and shows the question that has waited longest. An agent can run its own, with a title, a progress figure, and a countdown." },
      { title: "Usage", slug: "usage", docs: "using/progress", text: "Weekly and 5-hour limits with their reset times, in the web client on a wide screen and on the iPhone's lock screen. Each chat shows its model and how full its context is." },
      { title: "Marks on photos", slug: "marks-photo", docs: "using/marks", text: "Draw boxes and highlight strokes on an agent's image, each with a typed or spoken note. The agent gets numbered marks and a picture showing where each one is." },
      { title: "Marks on video", slug: "marks-video", docs: "using/marks", text: "Mark a single frame or an In and Out segment, with a box on it if needed. A filmstrip to scrub, frame steps, and speeds from 0.25× to 2×." },
      { title: "Narration and on-screen text", slug: "cue-sheet", docs: "using/marks", text: "When a video has text tracks, the cue list shows a frame at each cue. Change a cue to your exact wording, remove it, add one after it, or leave a note." },
      { title: "Marks on audio", slug: "marks-audio", docs: "using/marks", text: "Mark a time or a segment on a waveform, so a note names the sample it is about." },
      { title: "Pages in the chat", slug: "page-pinned", docs: "guides/checklist-page", text: "An agent answers with an interactive page, such as a checklist, a comparison, or a form. It can send your choices back, and you can pin up to ten per chat. What you tick is saved for you, on each of your devices." },
      { title: "Queue", slug: "queue", docs: "using/apps", text: "Up to 50 messages held for after the agent's turn. Reorder, edit, or remove them." },
      { title: "New agent from the phone", slug: "new-agent", docs: "using/apps", text: "Start one with a first message that can carry photos, files, video, or a voice note. Pick the project, provider, model, and effort, or make it ephemeral." },
      { title: "Alerts and timers", slug: "alert-timer", docs: "using/apps", text: "An agent on your computer can sound an alert or start a countdown on your devices. You hear it even with notifications muted. Agents in containers can't send alerts, timers, or Live Activities." },
      { title: "Share sheet", slug: "share-sheet", docs: "using/apps", text: "From Photos or any app on iPhone, send files, a link, or text to the Master, a recent chat, or a new one." },
      { title: "Telegram and Discord", slug: "telegram", docs: "using/messaging", text: "A topic or channel per conversation, with progress edited into one message and questions as buttons. Voice notes are transcribed, and photos arrive as prompts." },
      { title: "Notifications", docs: "using/notifications", text: "iPhone push with an Answer action, web push, desktop notifications, and ntfy. Reading on one device clears the others." },
    ],
  },
  {
    id: "people",
    title: "With other people, and other agents",
    intro: "Agents can lead agents, and the people you add get a Vendetta of their own on your computer.",
    features: [
      { title: "The Master", docs: "using/master", text: "One trusted agent that lists, reads, prompts, answers, starts, resumes, and renames the others, and manages schedules. It has no shell and never answers an approval." },
      { title: "Managers and teams", slug: "new-manager", docs: "guides/leads-and-teams", text: "A manager is a Master for one project: select agents and start one over them. Teams nest, members start muted, and their manager relays what matters." },
      { title: "The team tree", slug: "team-tree", docs: "using/overview", text: "The overview draws each project as a frame, with a line from every agent to the ones it started." },
      { title: "People", slug: "add-person", docs: "running/people", text: "A second person gets their own Vendetta on your computer, in containers, with their own chats and Master. You set limits on memory, CPUs, and machines for each." },
      { title: "Share a project", slug: "share-project", docs: "guides/share-with-a-friend", text: "Share a whole project and you both prompt, answer, and start agents in it. Every message says who sent it, and notes between people never reach the agent." },
      { title: "End a share", slug: "end-share", docs: "guides/share-with-a-friend", text: "Stopping and deleting stay with the person who shared. They can end the share at any time." },
      { title: "Simple and Advanced", slug: "simple-advanced", docs: "using/simple-advanced", text: "Every device starts in Simple: chats by project, newest first, with three states. One switch at the top of Settings turns on Advanced." },
      { title: "Containers", slug: "container-project", docs: "running/machines", text: "A project's agents in a Docker or Podman container on a private clone. Your logins are served through a proxy and never copied in." },
    ],
  },
  {
    id: "schedule",
    title: "On a schedule",
    intro: "Prompts that run without you, each with a record of what happened.",
    features: [
      { title: "Schedules", slug: "schedule-history", docs: "using/scheduling", text: "Cron, once, or on demand, to a new agent, the same agent, or one exact conversation. History keeps 1,000 runs, and a failed run stops until you look. In a container project every run starts a new agent." },
      { title: "Webhooks", slug: "webhook-run", docs: "using/webhooks", text: "A URL that runs a schedule when a service calls it. Requests are signed, from GitHub, Forgejo, or any HMAC sender." },
      { title: "Project file", docs: "running/project-file", text: "<code>vendetta.toml</code> declares a project's always-running agents, teams, and schedules. Nothing runs until you trust it." },
      { title: "Tasks", slug: "still-tasks-focus", docs: "using/tasks", text: "Tasks from any plugin that serves them, such as an Obsidian vault. A list and a week calendar, with snooze and priority, in the terminal, the apps, and the HUD." },
      { title: "Housekeeping", docs: "using/agents", text: "Auto-delete for stopped conversations, with a dry run. An idle timeout pauses agents, and a message resumes them." },
    ],
  },
];

/** The smaller things, as plan/features.md lists them. */
export const rest: [string, string][] = [
  ["Chat", "Rich-text composer with shortcuts and a full-screen editor. Drafts that survive a relaunch. Reply with a quote. A photo editor with pen, shapes, arrow, text, crop, and rotate. <code>@Photo 2</code> to name an attachment. Slash-command suggestions from the agent's own commands, skills, and MCP prompts. Links between chats that open at the exact reply. Interrupt, mute, keep, and ephemeral chats. A picture per chat. Search in a chat and across chats."],
  ["Media", "Videos play in place and full screen. A viewer pages through every photo and video in a chat. Picture in Picture and a captions menu. Uploads up to 256 MB with progress and resume. Camera, drag and drop, and paste."],
  ["Lists", "Tree or projects layout. Pinned projects and chats. History with resume. Mark all as read. Twelve project colours, the same on every surface."],
  ["Look", "Light, dark, or system. An app colour, or match the project colours."],
  ["Web", "A key for everything: jump mode, jump to a chat, step through chats, answer and approve on the overview. Every shortcut can be rebound, and <span class=\"key\">?</span> lists them."],
  ["iPad", "Split view, with the list beside the chat."],
  ["Teams", "An agent can have several managers. A team has its own model and effort, and reminders for members not acted on."],
  ["People", "Per-person switches for your Claude, git, services, and Master. Skills and MCP servers shared one by one. Their own GitHub. Managed from the app, with each step shown."],
  ["Terminals", "tmux, or Kitty, as the terminal host. Desktop-wide shortcuts on Hyprland and macOS. A HUD panel in Kitty. Agents outside tmux are listed too."],
  ["Connections", "GitHub sign-in, with your repositories as a source for new projects. Tailscale names for your endpoint and each person's."],
  ["Transcription", "Yours to choose: a local command such as Whisper, or a provider."],
  ["For agents", "A skill tells each agent what reaches you: images, video, audio, and subtitle tracks in a reply, questions as buttons, pages, alerts, timers, and Live Activities, follow-ups it schedules for itself, links to chats and changes, and <code>vendetta agent</code> to start and drive other agents."],
  ["Checks", "<code>vendetta config check</code> reads your configuration and says what is wrong with it."],
];

/** The plugins that ship, from the product's plugin docs. */
export const plugins: [string, string][] = [
  ["messaging", "Telegram, Discord, and the endpoint the iPhone and web apps connect to"],
  ["hud", "Cards over every window: agents, tasks, alerts, and your own sections. Hyprland, or macOS with the Vendetta app"],
  ["hud-kitty", "A panel in the corner of your Kitty terminal on Hyprland"],
  ["host-tmux", "tmux as a terminal host: chooser, panes, launches, shortcuts, and tab labels"],
  ["host-kitty", "Kitty as a terminal host: chooser, panes, launches, shortcuts"],
  ["shortcuts", "Desktop-wide keys on Hyprland and macOS"],
  ["speech", "Speech to text for voice notes and dictation, and the voice the apps read replies in"],
  ["dictation", "Push-to-talk into the focused agent or window"],
  ["ntfy", "Alerts on your phone through an ntfy topic"],
  ["webhooks", "URLs that run a schedule when a service calls them"],
  ["claude-proxy", "Your Claude and git logins for containers and people, through sockets of their own, never a copy"],
  ["github", "Your GitHub account: your repositories for new projects, and git for you and your containers"],
  ["personal-hub", "Tasks from your vault for the chooser, the apps, and the HUD"],
  ["dashboard", "The apps' Overview: lanes of agents by what they need"],
  ["diff", "Changes: each agent's committed work, by revision, with your line comments"],
  ["tailscale", "Your app endpoint, and each person's, on your tailnet"],
];
