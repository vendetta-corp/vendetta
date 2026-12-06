//! The five use case pages. Headlines, subs, and beat labels are from plan/copy.md;
//! beat sentences follow the played runs in plan/use-cases.md.
import { INSTALL_COMMANDS, TESTFLIGHT_URL } from "../lib/site";

export interface Beat { title: string; text: string; slug?: string }
export interface UseCase {
  id: string;
  label: string;
  title: string;
  description: string;
  h1: string;
  sub: string;
  film: string;
  beats: Beat[];
  note?: string;
  needs: [string, string][];
  guide: { slug: string; label: string };
  close: { title: string; text?: string; code: string; lang: "sh" | "text"; file?: string };
  after?: { href: string; label: string };
}

const phone = TESTFLIGHT_URL
  ? `The <a class="link" href="${TESTFLIGHT_URL}">iPhone app on TestFlight</a>, or any browser`
  : "The iPhone app on TestFlight, or any browser";

// The guide's file, word for word (docs guides/leads-and-teams).
const companyFile = `[agents.chief]
name = "Chief of staff"
manager = true
brief = """
You run Northwind's recurring work through three leads. Collect their reports,
tell me what needs a decision, and keep the rest moving.
"""

[agents.eng]
name = "Engineering lead"
manager = "chief"
brief = "You lead engineering for the booking tool. Your team is the backend agent."

[agents.backend]
name = "Backend"
manager = "eng"
brief = "You own the booking API in api/."

[agents.growth]
name = "Growth lead"
manager = "chief"
brief = "You own pricing and the landing page."

[agents.support]
name = "Support lead"
manager = "chief"
brief = "You triage the support inbox."

[schedules.monday]
cron = "0 8 * * 1"
timezone = "Europe/Berlin"
agent = "chief"
prompt = "Collect last week's work from each lead and report."`;

export const usecases: UseCase[] = [
  {
    id: "developers",
    label: "For developers",
    title: "Vendetta for developers: run agents in every project and answer them from the train",
    description: "Vendetta lists every coding agent across your projects by what it needs. The ones that wait for you reach your phone.",
    h1: "Run agents in every project and answer them from the train",
    sub: "Vendetta lists every agent across your projects by what it needs. The ones that wait for you reach your phone.",
    film: "film-developers",
    beats: [
      { title: "Open the chooser", slug: "chooser-jump", text: `<code>vendetta tui</code>, or a key you bind to it such as <span class="key">Alt</span> <span class="key">s</span>, shows every project with how many agents wait, work, and are ready.` },
      { title: "See who's waiting", slug: "overview-answer", text: "The overview puts the agents that need you in the first lane." },
      { title: "Answer on your phone", slug: "question-buttons", text: "The question is a card with buttons. Your answer goes to that exact process." },
      { title: "Approve the command", slug: "approval", text: "Read what Claude wants to run and why, then Allow once or Deny." },
      { title: "Read the diff", slug: "change-diff", text: "Committed work shows as a change. Mark a line and the agent gets your comment." },
      { title: "Restore yesterday's conversation", slug: "restore", text: "Ended conversations stay listed. Enter brings back the exact one." },
      { title: "Schedule the nightly check", slug: "schedule-history", text: "A schedule sends the prompt every night and records each run. A failed run stops until you look." },
    ],
    needs: [
      ["A computer that stays on", "Linux or macOS"],
      ["The agents you already use", "Claude Code, Codex, omp, OpenCode, Gemini CLI. Codex and Gemini CLI take prompts from the phone when they run in tmux or Kitty."],
      ["A phone", phone],
    ],
    guide: { slug: "guides/several-agents", label: "Run several agents and answer them from your phone" },
    close: { title: "Install it and open the chooser", code: INSTALL_COMMANDS, lang: "sh" },
  },
  {
    id: "founders",
    label: "For founders",
    title: "Vendetta for founders: give recurring work to a team of agents",
    description: "Declare a lead agent for each part of the business in one file. Each lead runs its own agents and reports up.",
    h1: "Give the company's recurring work to a team of agents",
    sub: "Declare a lead for each part of the business in one file. Each lead runs its own agents and reports up. You read one message on Monday and answer what only you can.",
    film: "film-founders",
    beats: [
      { title: "Write the file", text: "<code>vendetta.toml</code> in the project names a lead for each part of the business with its brief, and the schedule that asks for a report. Push it to the default branch." },
      { title: "Trust it", text: "Nothing in the file runs until you trust the project. Only you can, from the app or the chooser." },
      { title: "Watch the team start", slug: "team-tree", text: "The overview draws the chief, the leads under it, and each lead's agents, with a line from every agent to the ones it started." },
      { title: "Get Monday's report", text: "At 08:00 on Monday the chief collects last week's work from each lead and sends you one message, with links into each lead's reply." },
      { title: "Choose on a page", slug: "page-pinned", text: "A lead can answer with a page that compares options. Pick one on the page and your choice goes back to it." },
      { title: "Ask the Master by voice", slug: "voice-mode", text: "Start voice mode with the Master and ask what engineering is blocked on. It reads the answer aloud." },
      { title: "Approve what's yours to approve", slug: "approval", text: "Approvals never go to a lead or to the Master. They wait for you." },
    ],
    note: "These are the coding agents you already know, given briefs. They are good at work that lives in files and repositories: code, docs, site copy, reports, support drafts.",
    needs: [
      ["A computer that stays on", "Linux or macOS"],
      ["The agents you already use", "omp, Codex, or Claude Code, with your own logins. Vendetta brings no agent of its own."],
      ["A phone", phone],
    ],
    guide: { slug: "guides/leads-and-teams", label: "Run a company's recurring work with leads and teams" },
    close: {
      title: "The whole structure is one file",
      text: "A chief, three leads, a member under engineering, and the Monday schedule.",
      code: companyFile,
      lang: "text",
      file: "vendetta.toml",
    },
  },
  {
    id: "friends",
    label: "For friends",
    title: "Vendetta for friends: build something together, each from your own phone",
    description: "One of you runs Vendetta. The others get an invite, their own chats, and the shared project.",
    h1: "Build something together, each from your own phone",
    sub: "One of you runs Vendetta. The others get an invite, their own chats, and the shared project. Everyone prompts the same agents, and every message says who sent it.",
    film: "film-friends",
    beats: [
      { title: "Add your friends", slug: "add-person", text: "Add each friend under Sharing. Each gets a Vendetta of their own on your computer, and a pairing code." },
      { title: "Share the project", slug: "share-project", text: "Share the project with them. They can prompt its agents, answer their questions, and start new ones." },
      { title: "Send them the code", text: "Each friend opens your link in the iPhone app or a browser and enters the code. A code works once." },
      { title: "Work in the same chat", text: "Every message says who sent it, and the agent answers that person." },
      { title: "Keep stop and delete to yourself", slug: "end-share", text: "Only you can stop or delete the project's agents, and you can end the share whenever you like." },
    ],
    note: "A shared project's agents run in a sandbox on your computer, and sandboxes run Claude Code only.",
    needs: [
      ["One computer that stays on", "Yours. Linux, with rootless Podman for the sandboxes."],
      ["A way for your friends to reach it", "Each friend installs Tailscale on their phone and signs in. Invite them to your tailnet, or share the machine with them."],
      ["A Claude account", "Yours runs the shared project's agents, so your friends' prompts count against your plan. Their own projects can use their own account."],
    ],
    guide: { slug: "guides/share-with-a-friend", label: "Share a project with a friend" },
    close: {
      title: "Adding a person is one command, or one screen in the app",
      code: 'vendetta people add tom --display-name "Tom"\nvendetta people add rui --display-name "Rui"',
      lang: "sh",
    },
  },
  {
    id: "families",
    label: "For families",
    title: "Vendetta for families: a grocery list an agent keeps",
    description: "Say what you've run out of. An agent on your computer keeps the list, in a chat you share with the people you live with.",
    h1: "A grocery list an agent keeps, on both your phones",
    sub: "Say what you've run out of. The agent keeps the list.",
    film: "film-families",
    beats: [
      { title: "Add them in Settings", slug: "add-person", text: "Add the person you live with under Sharing. Their app opens in Simple mode: their chats, by project, and nothing about models or providers." },
      { title: "Share the list", slug: "share-project", text: "Make a project for the groceries, share it, and give its agent the skill for pages. It shows in their app as a chat." },
      { title: "Say what you need", slug: "voice-note", text: "A voice note is enough: \"we're out of olive oil and I need lemons for Saturday\". The agent updates the list." },
      { title: "Tick it at the shop", slug: "page-pinned", text: "The list is a checklist page, pinned in the chat. Tick things as they go in the basket. Your ticks stay on your own phone, so tell the agent what you bought and it updates the list for both of you." },
      { title: "Get asked on Friday", text: "Every Friday at 17:00 a schedule starts an agent in the shared project. It reads the list and asks you both if you need anything for the weekend." },
    ],
    note: "A shared project's agents run in a sandbox on your computer, and sandboxes run Claude Code only.",
    needs: [
      ["Who installs what", "You install Vendetta. They install Tailscale and accept your invite, then open a link and enter a code."],
      ["A computer that stays on", "Yours. Linux, with rootless Podman for the sandboxes."],
      ["Their phone", `${phone}.`],
    ],
    guide: { slug: "guides/family-list", label: "Add a family member and share a list" },
    close: { title: "You add them. They never see a terminal.", code: 'vendetta people add ani --display-name "Ani"', lang: "sh" },
    after: { href: "/invited", label: "What the person you invite reads" },
  },
  {
    id: "video",
    label: "For video work",
    title: "Edit a video with an agent and review every cut from your phone",
    description: "The agent renders. You scrub, mark the frames that are wrong, and rewrite the narration line by line. It sends the next cut.",
    h1: "Edit a video with an agent, and review every cut from your phone",
    sub: "The agent renders. You scrub, mark the frames that are wrong, and rewrite the narration line by line. It sends the next cut.",
    film: "film-video",
    beats: [
      { title: "Ask for the cut", slug: "voice-note", text: "Say what you want, such as a 40-second cut from your screen recordings. The agent gets your words as a prompt." },
      { title: "Watch it in the chat", slug: "working-line", text: "While it renders, the working line shows the step it's on. The cut arrives in the chat and plays there." },
      { title: "Mark a frame", slug: "marks-video", text: "Scrub to the frame, draw a box on what's wrong, and type or say the note." },
      { title: "Mark a stretch", slug: "marks-audio", text: "Set an In and an Out to name a stretch: \"cut this in half\". A sound takes a mark on its waveform the same way." },
      { title: "Change a narration line", slug: "cue-sheet", text: "Open the narration, pick a cue, and change it to your exact words. The agent re-voices and re-renders." },
      { title: "Get the next cut", text: "The agent gets every mark numbered, up to 20 in one reply, fixes them, and sends the next cut." },
    ],
    note: "Run the agent in a project on your computer, outside a sandbox. A sandboxed agent's video and audio arrive as links.",
    needs: [
      ["A computer that stays on", "Linux or macOS, with whatever the agent renders with, such as ffmpeg, installed"],
      ["An agent you already use", "It does the editing and rendering. Vendetta carries the cuts and your marks."],
      ["A phone", phone],
    ],
    guide: { slug: "guides/review-video", label: "Review an agent's video from your phone" },
    close: { title: "Install it and send the first clip", code: INSTALL_COMMANDS, lang: "sh" },
  },
];

/** Smaller use cases: no page or film of their own, one entry each on /use-cases. */
export const more = [
  {
    title: "Answer agents from Telegram or Discord",
    text: "Each conversation gets its own topic or channel. Replies arrive formatted, with progress edited into one message, questions as buttons, and photos and voice notes as prompts. Only the owner you configure can send input.",
    slug: "telegram",
    guide: "guides/telegram-discord",
  },
  {
    title: "A training coach with rest timers",
    text: "An agent that keeps your training plan can start a countdown between sets and show the current set on your lock screen. The timer sounds even with notifications muted.",
    slug: "alert-timer",
    guide: "using/apps",
  },
  {
    title: "A release checklist as a pinned page",
    text: "Ask the agent for the release checklist as a page. Pin it in the chat and tick it as you go. Your ticks are saved on each of your devices.",
    slug: "page-pinned",
    guide: "guides/checklist-page",
  },
  {
    title: "A nightly job with a run history",
    text: "A schedule sends a prompt on a cron line to a new agent or the same one each time. Every run is recorded, and a failed or uncertain run stops the schedule until you check it.",
    slug: "schedule-history",
    guide: "guides/nightly-job",
  },
  {
    title: "Dictate to the agent in the window you're in",
    text: "Press a shortcut and talk. The transcript goes to the agent in the focused window, or is pasted where there is none. On macOS it is always pasted.",
    slug: "dictation",
    guide: "using/voice",
  },
];
