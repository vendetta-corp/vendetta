//! What changed in Vendetta, newest first, from the product's own history. There are no
//! version numbers yet, so each entry is a day.
export interface Release {
  date: string;
  title: string;
  /** One sentence for the home page. */
  summary?: string;
  changes: string[];
}
export const releases: Release[] = [
  {
    date: "2026-12-09",
    title: "Antigravity CLI, and workflows",
    summary: "Antigravity CLI replaces Gemini CLI, and workflows give your agents instructions by role from a Git repository.",
    changes: [
      "Antigravity CLI (<code>agy</code>) replaces Gemini CLI. <code>vendetta install agy</code> adds its hooks; its agents start, resume, take prompts, and show their permission prompt as a card in tmux.",
      "A workflow is a folder in a Git repository with instructions for the Master, managers, members, and plain agents, and team settings. <code>vendetta workflow install OWNER/REPO/FOLDER</code> or Settings → Workflows reviews and installs one. Team defaults moved to <code>[workflows.default.team]</code>.",
      "The <code>vendetta</code> workflow runs a GitHub project's issues as pull requests, each reviewed by a fresh agent posting as a GitHub App until it approves.",
      "A webhook can list the forge events it runs for (<code>events</code>); others are skipped. A schedule with <code>quiet = true</code> alerts you only when its agent flags the reply.",
      "<b>New Agent in Team</b> in a manager's chat menu, or <code>vendetta agent create --in-team KEY</code>, starts an agent in that team, muted, beneath its manager from the start.",
      "History lists muted agents below the rest, under <b>Muted</b>, and every search ranks them last.",
      "The iPhone app has the web client's search: one search over chats, messages, and exited conversations, from the list's field or <code>Cmd+K</code>.",
      "omp's plan limits show in the apps, and an omp agent at its usage limit says when it resets.",
      "A sandbox update that waited for CI's image runs again once the image is published.",
      "The iPhone chat list and pickers no longer redraw for every streamed token.",
      "A new <code>vendetta-teams</code> skill tells agents how to run and join teams; the command and configuration references are generated from the code.",
    ],
  },
  {
    date: "2026-12-08",
    title: "omp on the shared Claude login",
    summary: "omp agents use the coordinator's Claude login and sandboxes run omp, and a chat can be resumed at any age.",
    changes: [
      "On a host joined to a coordinator, omp's Anthropic models use the coordinator's Claude login through the worker, as Claude Code does, with that login's model list and usage meter. On this worker's own login, omp keeps its own <code>/login</code>.",
      "Sandboxes run omp as well as Claude Code, on the same shared login. A sandbox launch that names no harness takes Claude when the default is one sandboxes don't run.",
      "A conversation stays resumable at any age while its transcript exists.",
      "The web client's search box opens one search popup that also finds messages and exited conversations.",
      "Reading back in a busy chat keeps your place, and an open photo stays open; only a message sent from this device scrolls to the end.",
    ],
  },
  {
    date: "2026-12-06",
    title: "Releases, plugin groups, and the plugins page",
    summary: "Vendetta installs from a signed release with one command, plugins install and uninstall in groups, and vendetta.sh lists every plugin.",
    changes: [
      "<code>curl -fsSL https://vendetta.sh/install.sh | bash</code> installs the latest release on Linux or a Mac, asks which plugins you want, and starts the worker. Linux releases carry the HUD and Hyprland dictation.",
      "<code>vendetta plugin install</code> adds one of Vendetta's own plugins or a group of them, such as <code>sandboxes</code>, and <code>vendetta plugin remove</code> takes one away.",
      "<a href=\"/plugins\">vendetta.sh/plugins</a> lists every plugin with what it needs and how to turn it on.",
      "Enter on an agent in the chooser opens its chat; as a picker (<code>vendetta tui --picker</code>, as the terminal's key runs it) it goes to the agent's pane. <code>[tui] enter</code> and <code>picker_enter</code> choose.",
      "A project's agents are listed beneath it whatever checkout or worktree each runs in, with its folder and branch on the row.",
    ],
  },
  {
    date: "2026-12-05",
    title: "Voice calls",
    summary: "Voice mode on the admin's devices starts a spoken call about one agent's work, heard and spoken through ElevenLabs.",
    changes: [
      "In the iPhone app and the web client, voice mode on the admin's devices starts a voice call about one agent's work. The voice answers from the agent's recent prompts and replies, its plan, its progress, and any open question, sends the agent work only when you ask or agree, and never gives an approval.",
      "A call needs an ElevenLabs API key, a Claude login for the <code>voice-brain</code> plugin, and a path back to your host from the internet: Tailscale Funnel through <code>[plugins.tailscale] public</code>, or your own proxy.",
      "A note the worker writes in a chat, such as the one after a tools reload, is quiet: it sounds nothing, sends no push, and never counts as unread. Telegram and Discord send it silently.",
      "The Overview and <code>vendetta notify status</code> say when an install replaced the binary the worker runs, with Restart the worker.",
      "With exited agents hidden, a chat whose agent exited stays listed and counted until you read its replies, in the apps and the chooser.",
    ],
  },
  {
    date: "2026-12-04",
    title: "Chats in the terminal, and sandboxes in VMs",
    summary: "The chooser shows your agents' chats as the apps do, and a sandbox project or a new host can run in a VM.",
    changes: [
      "<code>vendetta tui</code> has Chats (<code>Ctrl+g</code> or <code>--chats</code>): your agents' chats as the apps show them, with the message box, attachments, @ mentions, drafts, and the queue. In Kitty, photos show inline.",
      "The chooser's preview shows the selected agent's chat or its terminal (<code>Alt+v</code>). <code>[tui.preview] show = \"chat\"</code> shows the chat first.",
      "Chats answer <code>/usage</code>, <code>/cost</code>, <code>/stats</code>, and <code>/context</code> from the agent's records, so Claude's usage panel never opens in its terminal.",
      "Something open in Claude's terminal no longer holds your message: a view that only shows is closed, and a dialog with numbered options becomes a card with those options.",
      "A chat whose history could not be read says so, with Retry.",
      "A sandbox project can run in a full VM or a micro VM (<code>--runtime vm</code> or <code>--runtime microvm</code>). <code>vendetta sandbox runtimes</code> lists which run on this host.",
      "<code>vendetta host create</code> makes a VM on this machine whose worker joins your coordinator. The apps make and manage hosts in Settings → Fleet → Hosts.",
      "Machines are now sandboxes, and boxes are now hosts: <code>vendetta sandbox</code>, <code>[sandboxes]</code>, and <code>[hosts.NAME]</code>.",
    ],
  },
  {
    date: "2026-12-02",
    title: "Restart onto a newer harness, and plugins from Git",
    summary: "An agent restarts onto the harness build a launch starts now and keeps its conversation, plugins install from a Git repository, and a Resources page shows each host's load.",
    changes: [
      "<code>Ctrl+r</code> in the chooser, Restart agent in a chat's menu, or <code>vendetta agent restart KEY</code> resumes an agent's conversation on the harness build a launch starts now. It keeps its chat, team, and project.",
      "An agent on an older build reads update available. <code>[harnesses] restart_stale_when_idle</code> restarts one once it has been idle for 10 minutes.",
      "A Claude agent whose login was refused reads Login expired. When another session has renewed the shared login, the worker restarts it once and sends the refused message again.",
      "<code>vendetta plugin install</code> installs a plugin from a Git repository once you confirm what it asks for. <code>vendetta plugin search</code> looks in the public index.",
      "The <code>resources</code> plugin adds a Resources page to the apps: CPU, memory, disks, network, agents, and sandboxes of this host and every worker linked to your coordinator, with a Hosts row and warnings on the Overview.",
      "A program that reports its own status with OSC 7501 is listed as an agent while it runs, with its state only.",
      "Joined to a coordinator, each target's Claude login comes from this worker or the coordinator: <code>[claude] login</code>, or <code>vendetta share TARGET --claude-login</code>.",
      "A browser tool an agent drives can type a password, username, or TOTP code into a page on the item's site without the agent seeing it. Name the tool in <code>[secrets] fillers</code>.",
    ],
  },
  {
    date: "2026-12-01",
    title: "Home Screen pins and a shared MCP gateway",
    summary: "Pages and apps pin to the Home Screen, each sandbox gets one MCP gateway with the tools you pick for it, and an agent at its usage limit says when the limit resets.",
    changes: [
      "Add to Home Screen pins a page or app. Pins are the same on every device and listed in Settings → Home Screen. On the iPhone, the Vendetta Pins widget shows them; in the browser, each pin installs as its own web app.",
      "The <code>tools</code> plugin shares skills and MCP tools with sandbox projects, each through one MCP gateway. Settings → MCP gateway lists your servers, and a person's or project's MCP tools row opens a picker with a switch per tool.",
      "Joined to a coordinator, a worker's tools reach the others: <code>--mcp SERVER@WORKER</code> picks another worker's server.",
      "An agent whose turn ended on its usage limit reads limited, with when the limit resets, and you get one alert. <code>[harnesses] resume_after_limit</code> prompts it to continue after the reset.",
      "Subagents a Claude, omp, or Codex agent runs show above the composer while they work, with their task, model, and current call.",
      "A turn that ends while subagents or background commands run reads running until they end, and the apps show how many jobs remain and for how long.",
      "A message that waits for the agent shows Cancel while it can still be kept from the agent.",
      "An agent that outlives Stop reads stopping, and Force stop ends it.",
      "<code>vendetta schedule add --at</code> takes plain local times, such as <code>tomorrow 09:00</code> or <code>in 20 minutes</code>.",
    ],
  },
  {
    date: "2026-11-29",
    title: "Agents across your computers",
    summary: "A coordinator joins the Vendetta on each of your computers into one list of agents, projects, and schedules, and a new agent starts on whichever computer you pick.",
    changes: [
      "A project is its repository: its checkouts and worktrees on every computer and container are one project, with each checkout's agents grouped beneath it.",
      "A new agent starts on the project's default place or one you pick in the chooser or the apps, cloning the repository there first when it has no checkout.",
      "<code>vendetta.toml</code> is read from the pushed default branch, trust is per project, and <code>on</code> places each agent by OS, tag, or computer.",
      "A project's container can run on another computer over SSH, which needs Docker or Podman and no Vendetta.",
      "A coordinator links the Vendetta on each of your computers: one list of agents, projects, schedules, and teams, and apps that connect to a computer directly while it is down.",
      "<code>vendetta release publish</code> and <code>vendetta coordinator rollout</code> update every computer together, and go back if one isn't healthy.",
      "<code>vendetta secret sync</code> gives every computer the same credential, sealed so the coordinator cannot read it.",
    ],
  },
  {
    date: "2026-11-18",
    title: "Secrets, and issues from your forges",
    summary: "Agents ask for passwords and tokens from your password manager and you approve each one; issues and pull requests from GitHub, GitLab, and Forgejo sit beside the overview.",
    changes: [
      "Agents can use passwords and tokens from your password manager. An agent asks, you answer on a card in the apps, Telegram, Discord, or the chooser, and the value goes only to the command that needs it. A Proton Pass plugin ships.",
      "Settings, Secrets lists the vaults agents see, the grants in force, and every read, with Revoke.",
      "The forges plugin lists your projects' issues and pull requests from GitHub, GitLab, and Forgejo beside the overview. Start an agent on one, or send it to an agent that is running.",
      "Agents Vendetta starts on your computer ask for approval as their provider normally does. Running them without asking is a setting per provider.",
      "A running Claude or omp agent switches model or effort from its chat.",
      "A new agent's chat opens at once, with a bar that says where its start is and Retry if it fails.",
      "Plugins can add a page to Settings and give a row its own actions menu.",
      "<code>vendetta project adopt</code> binds an agent that already runs to one a project file declares.",
    ],
  },
  {
    date: "2026-11-17",
    title: "Three plugins where messaging was one",
    summary: "Telegram, Discord, and the apps became separate plugins, and an agent's progress list shows above the message box.",
    changes: [
      "Telegram, Discord, and the apps' endpoint are separate plugins: <code>[plugins.telegram]</code>, <code>[plugins.discord]</code>, and <code>[plugins.app]</code>. Pairing is <code>vendetta app pair</code>.",
      "Progress, an agent's todo list, shows above the composer with done of total and the item in progress. Reply to an item as to a message.",
      "A turn that ends while the worker restarts is told once it is back.",
    ],
  },
];
