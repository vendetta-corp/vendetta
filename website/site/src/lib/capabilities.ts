// What Vendetta does, by capability, and how each app does each: the inventory in
// src/data/capabilities.json, merged into the groups the site shows.
import data from "../data/capabilities.json";

export type Level = "full" | "partial" | "no" | "unknown";
export interface Cell { level: Level; how: string }
export interface Capability { name: string; summary: string; clients: Record<string, Cell> }
export interface Group { name: string; blurb: string; capabilities: Capability[] }

export const apps: { key: string; name: string; blurb: string }[] = [
  { key: "ios", name: "iPhone", blurb: "The iPhone app" },
  { key: "web", name: "Web", blurb: "Any browser" },
  { key: "tui", name: "Terminal", blurb: "The chooser" },
  { key: "chat", name: "Telegram, Discord", blurb: "A chat you already use" },
  { key: "desktop", name: "Desktop", blurb: "HUD, dictation, alerts" },
  { key: "cli", name: "CLI", blurb: "For you and your agents" },
];

const merge: [string, string, string[]][] = [
  ["Agents and what they do", "Every agent, its state, and what it is doing now.", ["Agent list and status", "What the agent is doing"]],
  ["Questions and chat", "Answer, approve, and talk to any agent.", ["Questions and approvals", "Chatting with agents"]],
  ["Running agents and teams", "Start, stop, resume; managers, teams, the Master.", ["Starting, stopping, and resuming agents", "Master, managers, and teams"]],
  ["Voice, photos, and video", "Talk, listen, and mark photos, video, and audio.", ["Voice", "Photos, videos, audio, and marks"]],
  ["Pages and apps", "Pages agents make for you, and apps you or they pick from a marketplace.", ["Pages and apps"]],
  ["Code changes and issues", "Review an agent's diffs, comment on lines, start work from issues.", ["Changes, issues, and pull requests"]],
  ["Schedules and alerts", "Tasks, schedules, webhooks, and what pings you.", ["Tasks, schedules, and webhooks", "Alerts and notifications"]],
  ["Passwords and sharing", "Secrets you approve, and people you share with.", ["Passwords and secrets", "People and sharing"]],
  ["Machines, plugins, and keys", "Sandboxes, hosts, plugins, settings, shortcuts.", ["Places, sandboxes, hosts, and plugins", "Navigation, keys, and settings"]],
];

const source = (data as { groups: { name: string; capabilities: Capability[] }[] }).groups;
export const groups: Group[] = merge.map(([name, blurb, parts]) => ({
  name,
  blurb,
  capabilities: parts.flatMap((p) => {
    const g = source.find((s) => s.name === p);
    if (!g) throw new Error(`capabilities: no group "${p}"`);
    return g.capabilities;
  }),
}));
if (groups.reduce((n, g) => n + g.capabilities.length, 0) !== source.reduce((n, g) => n + g.capabilities.length, 0))
  throw new Error("capabilities: a source group is left out of the merge");

export const cell = (c: Capability, app: string): Cell => c.clients[app] ?? { level: "unknown", how: "" };
export const has = (c: Capability, app: string) => ["full", "partial"].includes(cell(c, app).level);

// `code` in the inventory's text shows as code.
export const code = (text: string) =>
  text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/`([^`]+)`/g, "<code>$1</code>");
