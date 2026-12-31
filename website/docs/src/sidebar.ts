// The sidebar: groups and pages in the order of plan/docs.md. A page appears once its
// file exists, so writers' pages show up as they land. A file in a group folder that
// isn't listed here goes to the end of its group under its own title.
import { existsSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";

type Page = [slug: string, label: string];
export type Group = { dir: string; label: string; line: string; pages: Page[] };

export const groups: Group[] = [
  {
    dir: "start",
    label: "Start",
    line: "What Vendetta is, installing it, and a first agent answered from your phone.",
    pages: [
      ["what-it-is", "What Vendetta is"],
      ["install", "Install"],
      ["first-agent", "Your first agent"],
      ["connect", "Connect your phone or browser"],
      ["glossary", "Words Vendetta uses"],
    ],
  },
  {
    dir: "guides",
    label: "Guides",
    line: "One problem each, from start to finish.",
    pages: [
      ["several-agents", "Several agents, one phone"],
      ["leads-and-teams", "Leads and teams"],
      ["share-with-a-friend", "Share with a friend"],
      ["family-list", "Add a family member"],
      ["invited", "You've been invited"],
      ["review-video", "Review an agent's video"],
      ["telegram-discord", "Answer from Telegram or Discord"],
      ["nightly-job", "A nightly job"],
      ["checklist-page", "A checklist page you reuse"],
    ],
  },
  {
    dir: "using",
    label: "Using it",
    line: "Each screen and feature: the terminal, the apps, voice, schedules, teams.",
    pages: [
      ["chooser", "In the terminal: chooser"],
      ["overview", "In the terminal: overview"],
      ["apps", "In the apps"],
      ["groups", "Group chats"],
      ["projects", "Projects and places"],
      ["marketplace", "Marketplace"],
      ["messaging", "Telegram and Discord"],
      ["hud", "HUD and tab labels"],
      ["hud-sections", "HUD sections"],
      ["voice", "Voice notes and dictation"],
      ["voice-mode", "Voice mode and Listen"],
      ["marks", "Marks on photos, video, audio"],
      ["progress", "Following an agent's progress"],
      ["search-keyboard", "Search and keyboard"],
      ["scheduling", "Schedules"],
      ["webhooks", "Webhooks"],
      ["tasks", "Tasks"],
      ["changes", "Changes"],
      ["usage", "Usage"],
      ["secrets", "Secrets"],
      ["skills-and-tools", "Skills and MCP servers"],
      ["master", "Master, managers, teams"],
      ["workflows", "Workflows"],
      ["review-workflow", "Reviewed pull requests"],
      ["agents", "Managed agents"],
      ["notifications", "Notifications"],
    ],
  },
  {
    dir: "running",
    label: "Running it",
    line: "Publishing, people, sandboxes, several hosts, upgrades, security.",
    pages: [
      ["requirements", "Requirements and platforms"],
      ["publish", "Publish the apps privately"],
      ["iphone-app", "The iPhone app"],
      ["people", "People"],
      ["sandboxes", "Sandboxes"],
      ["coordinator", "Several hosts: coordinator"],
      ["hosts", "Hosts as VMs"],
      ["project-file", "Project file"],
      ["configuration", "Configuration reference"],
      ["commands", "Command reference"],
      ["configuration-keys", "Configuration keys"],
      ["delivery-log", "Delivery log"],
      ["terminals", "Terminals: tmux, Kitty"],
      ["plugins", "Plugins"],
      ["upgrade", "Upgrade"],
      ["backup", "Back up and move"],
      ["run-at-login", "Run at login"],
      ["security", "Security"],
      ["troubleshooting", "Troubleshooting"],
    ],
  },
  {
    dir: "building",
    label: "Building on it",
    line: "Plugins, clients, the two protocols, and how to contribute.",
    pages: [
      ["architecture", "Architecture"],
      ["write-a-plugin", "Write a plugin"],
      ["plugin-reference", "Plugin reference"],
      ["plugin-ui", "Plugin UI"],
      ["protocol", "Control protocol"],
      ["app-protocol", "App protocol"],
      ["terminal-protocol", "Terminal protocol"],
      ["dictation-frontend", "Dictation frontends"],
      ["write-a-client", "Write a client"],
      ["agent-skills", "Agent skills"],
      ["contribute", "Contribute"],
      ["design-rules", "Design rules"],
    ],
  },
  {
    dir: "reference",
    label: "Reference",
    line: "Questions people ask, what changed, and the licence.",
    pages: [
      ["faq", "FAQ"],
      ["changelog", "Changelog"],
      ["licence", "Licence"],
    ],
  },
];

const content = fileURLToPath(new URL("./content/docs/", import.meta.url));

function slugsOnDisk(dir: string): string[] {
  const path = content + dir;
  if (!existsSync(path)) return [];
  return readdirSync(path)
    .filter((name) => /\.mdx?$/.test(name))
    .map((name) => name.replace(/\.mdx?$/, ""));
}

/**
 * The groups with only the pages that exist, in order. `ids` are the pages there are
 * ("start/install"); without them the content folder is read.
 */
export function presentGroups(ids?: string[]) {
  return groups.map((group) => {
    const onDisk = ids
      ? ids.filter((id) => id.startsWith(`${group.dir}/`)).map((id) => id.slice(group.dir.length + 1))
      : slugsOnDisk(group.dir);
    const listed = group.pages.filter(([slug]) => onDisk.includes(slug));
    const extra = onDisk.filter((slug) => !group.pages.some(([known]) => known === slug)).sort();
    return { ...group, listed, extra };
  });
}

/** Starlight's `sidebar` option. */
export function sidebar() {
  return presentGroups()
    .filter((group) => group.listed.length + group.extra.length > 0)
    .map((group) => ({
      label: group.label,
      items: [
        ...group.listed.map(([slug, label]) => ({ label, slug: `${group.dir}/${slug}` })),
        ...group.extra.map((slug) => `${group.dir}/${slug}`),
      ],
    }));
}
