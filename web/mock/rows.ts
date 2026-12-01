// `/crowded`: a container project whose rows carry everything a row can at once, for the narrow-sidebar
// checks: a manager with a running member beneath it, a second, muted manager, and an exited manager with
// many unread messages, all on the project's machine, shared, on a branch, with long titles; and a chat in
// Chats. The next snapshot lists them.
import { type J, minute, sockets } from "./base";
import { add, groups, machines, topics } from "./world";

const GROUP = { id: "g-acme-web", name: "acme-web-company", machine: { name: "acme-web-company", state: "running" } };
const SHARES = [{ id: "s-acme-web", name: "Ana" }];
const CHECKOUT = { place: "host", path: "/home/me/projects/acme-web-company", name: "acme-web-company", branch: "main", cwd: "~/projects/acme-web-company" };

export function crowdedRoute(url: URL): Response | undefined {
  if (url.pathname !== "/crowded") return undefined;
  const at = Date.now();
  if (!groups.some((g) => g.id === GROUP.id)) groups.push(structuredClone(GROUP));
  const row = (id: string, fields: J) => {
    topics[id] = { id, group: GROUP.id, master: false, read: "0", created_ms: at - 60 * minute, shares: SHARES, checkout: CHECKOUT, ...fields };
    machines[id] = { ...GROUP.machine };
  };
  row("hw1", { title: "acme-web site relaunch", state: "running", manager: true });
  row("hw2", { title: "acme-web pricing copy", state: "idle", manager: true, managers: ["hw1"], muted: true });
  row("hw3", { title: "acme-web offer import", state: "exited", manager: true });
  row("hw4", { title: "Checkout form", state: "running", managers: ["hw3"], muted: true });
  // A chat in Chats, on no machine.
  topics.hw5 = { id: "hw5", title: "Quick invoice question", state: "idle", group: "g-chats", master: false, read: "0", created_ms: at - 30 * minute };
  add({ topic: "hw1", from: "agent", ts: at - 1 * minute, text: "Bash(q(){ curl -s localhost:8080/health; }; q)" });
  add({ topic: "hw2", from: "agent", ts: at - 2 * minute, text: "Hi Vasil. The pricing copy is ready for review." });
  for (let i = 0; i < 13; i++) add({ topic: "hw3", from: "agent", ts: at - 3 * 24 * 60 * minute + i * minute, text: `Imported offer batch ${i + 1}.` });
  add({ topic: "hw4", from: "agent", ts: at - 5 * minute, text: "Wiring the checkout form's validation." });
  add({ topic: "hw5", from: "agent", ts: at - 20 * minute, text: "The March invoice was paid on the 4th." });
  for (const ws of sockets) ws.close();
  return new Response("crowded");
}
