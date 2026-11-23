//! What changed in Vendetta, newest first, from the product's own history. There are no
//! version numbers yet, so each entry is a day.
export interface Release { date: string; title: string; changes: string[] }
export const releases: Release[] = [
  {
    date: "2026-11-18",
    title: "Secrets, and issues from your forges",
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
    changes: [
      "Telegram, Discord, and the apps' endpoint are separate plugins: <code>[plugins.telegram]</code>, <code>[plugins.discord]</code>, and <code>[plugins.app]</code>. Pairing is <code>vendetta app pair</code>.",
      "Progress, an agent's todo list, shows above the composer with done of total and the item in progress. Reply to an item as to a message.",
      "A turn that ends while the worker restarts is told once it is back.",
    ],
  },
];
