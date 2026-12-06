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
