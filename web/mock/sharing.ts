// The mock's shared chats (docs/app-protocol.md "Shares", "Notes between people"): this
// device's person is Georgi; Ana shares her project recipes and Boris his project trip, his
// Vendetta out of reach; Georgi shares groceries with Ana. Off by default so the other
// fixtures stay as they are; MOCK_SHARING=1 or `/sharing?on` turns it on (and resets).
//   /sharing?on | ?off            the world, reset
//   /sharing/peer?name=ana&state=unreachable|linked
//                                 a person's link: their projects' groups and chats follow
//   /sharing/revoke?id=r-ana-recipes
//                                 a sharer ends a share: its chats go (topic_deleted)
//   /sharing/prompt?topic=t9&text=…
//                                 Ana prompts a chat of a project Georgi shares with her
//   /sharing/note?topic=ts1&text=…
//                                 Ana writes a note to Georgi in a chat she shares
// A shared chat's people are its sharer and whoever else it is shared with; `notes add`
// writes a note, which arrives as a message.

type J = any;

export interface SharingDeps {
  add(message: J): J;
  emit(frame: J): void;
  out(ws: any, text: string): void;
  later(fn: () => void, ms: number): void;
  blob(mime: string, data: string, extra?: J): J;
  svg(hue: number, label: string, w?: number, h?: number): string;
  /** A voice note's sound. */
  voice: J;
  groups: J[];
  topics: Record<string, J>;
  features: J;
  /** The sandbox of a chat of this person's, by chat. */
  sandboxes: Record<string, J>;
}

const INITIAL_ME = { name: "georgi", display_name: "Georgi" };
const INITIAL_PEOPLE: J[] = [
  { name: "ana", display_name: "Ana", state: "linked" },
  { name: "boris", display_name: "Boris", state: "unreachable" },
  { name: "cara", display_name: "Cara", state: "linked" },
];

/** Who else sees each received share's chats, beyond this person: the sharer first. */
const RECEIVED_PEOPLE: Record<string, J[]> = {
  "r-ana-recipes": [{ name: "ana", display_name: "Ana" }, { name: "cara", display_name: "Cara" }],
  "r-boris-trip": [{ name: "boris", display_name: "Boris" }],
  "r-ana-qa-hello": [{ name: "ana", display_name: "Ana" }],
};

export function createSharing(d: SharingDeps) {
  const now = Date.now();
  const minute = 60_000;
  let on = !!process.env.MOCK_SHARING;
  /** Whether sharing was on before an empty world turned it on; the next reset restores it. */
  let before: boolean | undefined;
  let me: J = INITIAL_ME;
  let sees: Record<string, J[]> = RECEIVED_PEOPLE;
  let people: J[] = [];
  let given: J[] = [];
  let received: J[] = [];

  /** Received shares' chats, by chat: the sharer and the project's group. */
  const sharedTopics: Record<string, { share: string; person: string }> = {};

  const stateOf = (person: string) => people.find((p) => p.name === person)?.state ?? "unreachable";

  function world() {
    me = INITIAL_ME;
    sees = RECEIVED_PEOPLE;
    people = structuredClone(INITIAL_PEOPLE);
    given = [{ id: "s-groceries", project: "groceries", person: "ana", name: "Ana", created_ms: now - 50 * minute }];
    received = [
      { id: "r-ana-recipes", project: "recipes", group: "g-peer-ana-recipes", person: "ana", by: "Ana" },
      { id: "r-boris-trip", project: "trip", group: "g-peer-boris-trip", person: "boris", by: "Boris" },
      // Shared before any agent ran in it: listed all the same.
      { id: "r-ana-qa-hello", project: "qa-hello", group: "g-peer-ana-qa-hello", person: "ana", by: "Ana" },
    ];
    for (const k of Object.keys(sharedTopics)) delete sharedTopics[k];
  }

  /** A world from outside (mock/custom.ts): its own person and people, what it gives, and what it receives, with who sees each received share. */
  function arrange(own: { me: J; people: J[]; given?: J[]; received?: J[]; sharedTopics?: Record<string, { share: string; person: string }>; receivedPeople?: Record<string, J[]> }) {
    on = true;
    ({ me, people } = own);
    given = own.given ?? [];
    received = own.received ?? [];
    sees = own.receivedPeople ?? {};
    for (const k of Object.keys(sharedTopics)) delete sharedTopics[k];
    Object.assign(sharedTopics, own.sharedTopics);
  }

  /** A fresh instance of a person who is not the admin: sharing on, nothing given or received yet. */
  function installEmpty() {
    before ??= on;
    on = true;
    world();
    given = [];
    received = [];
  }

  /** The received world's groups, chats, and history; called on a fresh fixture set. */
  function install() {
    if (before !== undefined) {
      on = before;
      before = undefined;
    }
    if (!on) return;
    world();
    d.features.admin = true;
    d.groups.push(
      { id: "g-peer-ana-recipes", name: "recipes", shared_by: "Ana", shared_state: stateOf("ana"), sandbox: { name: "recipes", state: "running" } },
      { id: "g-peer-boris-trip", name: "trip", shared_by: "Boris", shared_state: stateOf("boris"), sandbox: { name: "trip", state: "running" } },
      { id: "g-peer-ana-qa-hello", name: "qa-hello", shared_by: "Ana", shared_state: stateOf("ana") },
    );
    const shared = (id: string, title: string, group: string, state: string, share: string, person: string, sandbox: string, ago: number) => {
      sharedTopics[id] = { share, person };
      d.topics[id] = { id, title, state, group, master: false, read: "0", created_ms: now - ago * minute, peerSandbox: { name: sandbox, state: "running" } };
    };
    shared("ts1", "Meal plan", "g-peer-ana-recipes", "idle", "r-ana-recipes", "ana", "recipes", 120);
    shared("ts2", "Shopping list", "g-peer-ana-recipes", "running", "r-ana-recipes", "ana", "recipes", 30);
    shared("ts3", "Trip notes", "g-peer-boris-trip", "idle", "r-boris-trip", "boris", "trip", 300);
    // Ana's own prompt in her project: a card with her name, never this person's bubble.
    d.add({ topic: "ts1", from: "owner", ts: now - 110 * minute, text: "Plan dinners for the week, vegetarian on Monday.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } }, history: true });
    d.add({
      topic: "ts1",
      from: "agent",
      ts: now - 108 * minute,
      text: "Here's the week. Monday is a lentil curry; the rest are on the page.",
      blobs: [
        d.blob("image/svg+xml", d.svg(120, "Lentil curry"), { width: 1200, height: 800 }),
        d.blob("text/html", Buffer.from(mealPlanPage).toString("base64"), { file_name: "ana--recipes--2026-11-08-meal-plan.html" }),
      ],
      history: true,
    });
    // Ana's note to this person, from before Vendetta started.
    note("ts1", "@Georgi could you pick up the lentils on your way home?", { name: "ana", display_name: "Ana" }, ["georgi"], now - 100 * minute, true);
    // This person's own prompt in the shared chat: a bubble, as anywhere.
    d.add({ topic: "ts1", from: "owner", ts: now - 60 * minute, text: "Swap Thursday for something with tofu.", format: "plain", history: true });
    d.add({ topic: "ts1", from: "agent", ts: now - 59 * minute, text: "Thursday is now a tofu stir-fry.", history: true });
    // Ana's agent prompted this one: a person card with what of hers sent it.
    d.add({ topic: "ts2", from: "owner", ts: now - 25 * minute, text: "Turn the meal plan into a shopping list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Planner" } }, history: true });
    // What she sends with her words: a photo she marked, a photo and a voice note.
    const ana = { kind: "person", name: "Ana", via: { kind: "app" } };
    const fridge = d.blob("image/svg+xml", d.svg(90, "Fridge"), { width: 1200, height: 800 });
    d.add({
      topic: "ts2",
      from: "owner",
      ts: now - 24 * minute - 30_000,
      text: "Leave out what we have already. The jars on the door are nearly empty, so count those as gone, and put the mustard on the list only if the shop has the coarse one. Everything for the curry comes first; the rest can wait until we go again on Saturday, when I take the car and we can carry more.",
      format: "plain",
      marks: [{ number: 1, blob: fridge.id, rect: { x: 0.2, y: 0.25, w: 0.4, h: 0.4 }, note: "Is this still good?" }],
      marked: [fridge],
      origin: ana,
      history: true,
    });
    d.add({ topic: "ts2", from: "owner", ts: now - 24 * minute, kind: "image", text: "This is what the fridge still has.", format: "plain", blob: fridge, origin: ana, history: true });
    d.add({ topic: "ts2", from: "owner", ts: now - 23 * minute, kind: "voice", text: "", format: "plain", blob: d.voice, transcript: "We're out of olive oil, and I need six lemons for Saturday.", origin: ana, history: true });
    d.add({ topic: "ts3", from: "owner", ts: now - 290 * minute, text: "Collect the train times for Saturday.", format: "plain", origin: { kind: "person", name: "Boris", via: { kind: "terminal" } }, history: true });
    d.add({ topic: "ts3", from: "agent", ts: now - 288 * minute, text: "The 08:12 and the 09:40 both reach Leipzig before noon.", history: true });
    // Ana prompted groceries, which this person shares with her.
    d.add({ topic: "t9", from: "owner", ts: now - 45 * minute, text: "Add oat milk to the pantry list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } }, history: true });
    d.add({ topic: "t9", from: "agent", ts: now - 44 * minute, text: "Added oat milk.", history: true });
  }

  /** Who else sees a chat, this person left out; undefined for a chat no one else sees. */
  function chatPeople(topic: string): J[] | undefined {
    if (!on || !d.topics[topic]) return undefined;
    const received_ = sharedTopics[topic];
    if (received_) return received.some((s) => s.id === received_.share) ? sees[received_.share] ?? [] : undefined;
    const to = topicFields(d.topics[topic]).shares as J[] | undefined;
    return to?.length ? given.filter((s) => to.some((t) => t.id === s.id)).map((s) => ({ name: s.person, display_name: s.name })) : undefined;
  }

  /** A note in a shared chat, as the sharer keeps it: a message from the owner side with `note`, one content key. */
  function note(topic: string, text: string, by: J, mentions: string[], ts: number, history = false): J {
    const everyone = [{ name: me.name, display_name: me.display_name }, ...(chatPeople(topic) ?? Object.values(sees).flat())];
    const person = (name: string) => {
      const found = everyone.find((p) => p.name === name) ?? { name, display_name: name };
      return { name: found.name, display_name: found.display_name, ...(found.name === me.name ? { me: true } : {}) };
    };
    const message = d.add({ topic, from: "owner", ts, text, format: "plain", note: { by: person(by.name), mentions: mentions.map(person) }, ...(history ? { history: true } : {}) });
    message.same = [`note:${message.id}`];
    return message;
  }

  /** What a chat's topic event carries for sharing: `shared` for a received chat, `shares` for a given one, and a received chat's sandbox. */
  function topicFields(t: J): J {
    if (!on) return {};
    const received_ = sharedTopics[t.id];
    if (received_) {
      const share = received.find((s) => s.id === received_.share);
      if (!share) return {};
      return {
        shared: { by: share.by, state: stateOf(share.person) },
        sandbox: { ...t.peerSandbox },
      };
    }
    const sandbox = d.sandboxes[t.id]?.name;
    const project = d.groups.find((g) => g.id === t.group)?.name;
    const to = given
      .filter((s) => s.project === project && sandbox)
      .map(({ id, name }) => ({ id, name }));
    return to.length ? { shares: to } : {};
  }

  /** Why the worker refuses this request in a received chat, or nothing: "never" is what the sharer alone does. */
  function refusal(topic: string | undefined | null, need: "shared" | "never"): { reason: string; message: string } | undefined {
    if (!on || !topic) return undefined;
    const share = sharedTopics[topic] && received.find((s) => s.id === sharedTopics[topic].share);
    if (!share) return undefined;
    if (stateOf(share.person) !== "linked") return { reason: "peer_unreachable", message: `${share.by}'s Vendetta is not reachable; nothing was sent.` };
    if (need === "never") return { reason: "sharer_only", message: `Only ${share.by}, who shares this project, can do that.` };
    return undefined;
  }

  /** What each `agents` action on a received chat takes. */
  function agentsRefusal(frame: J): { reason: string; message: string } | undefined {
    const topic = frame.args?.topic ?? frame.args?.id;
    const need: Record<string, "shared" | "never"> = {
      info: "shared", commands: "shared", interrupt: "shared", resume: "shared", mute: "shared",
      stop: "never", delete: "never", rename: "never", keep: "never", avatar: "never", assign: "never", release: "never",
    };
    if (frame.action === "create" && frame.args?.group && on) {
      const share = received.find((s) => s.group === frame.args.group);
      if (share && stateOf(share.person) !== "linked") return { reason: "peer_unreachable", message: `${share.by}'s Vendetta is not reachable; nothing was started.` };
    }
    return need[frame.action] ? refusal(topic, need[frame.action]) : undefined;
  }

  /** A person's link changed: their projects' groups and chats say so. */
  const refreshTopics = (person: string) => {
    for (const share of received.filter((s) => s.person === person)) {
      const group = d.groups.find((g) => g.id === share.group);
      if (!group) continue;
      group.shared_state = stateOf(person);
      d.emit({ type: "group", group });
    }
    for (const [id, s] of Object.entries(sharedTopics)) if (s.person === person && d.topics[id]) d.emit({ type: "topic", topic: d.topics[id] });
  };

  /** A received share ends: its chats and its group go, as topic_deleted. */
  function endReceived(id: string) {
    const share = received.find((s) => s.id === id);
    if (!share) return false;
    received = received.filter((s) => s.id !== id);
    for (const [topic, s] of Object.entries(sharedTopics)) {
      if (s.share !== id) continue;
      delete sharedTopics[topic];
      delete d.topics[topic];
      d.emit({ type: "topic_deleted", topic });
    }
    if (!received.some((s) => s.group === share.group)) {
      const index = d.groups.findIndex((g) => g.id === share.group);
      if (index >= 0) d.groups.splice(index, 1);
    }
    return true;
  }

  /** Answers `notes`; false for any other frame. */
  function handle(ws: any, frame: J): boolean {
    if (frame.type !== "notes") return false;
    const args: J = frame.args ?? {};
    const reply = (body: J) => setTimeout(() => d.out(ws, JSON.stringify({ type: "notes_result", request: frame.request, ...(frame.action ? { action: frame.action } : {}), ...body })), 300);
    const ok = (value: J = {}) => reply({ ok: true, value });
    const fail = (reason: string, message: string) => reply({ ok: false, uncertain: false, reason, message });
    if (!on) return fail("not_shared", "No one else sees this chat."), true;
    const topic = String(args.topic ?? "");
    const chatOf = chatPeople(topic);
    if (!chatOf) return fail("not_shared", "No one else sees this chat."), true;
    if (frame.action === "people") return ok({ topic, people: chatOf.map((p) => ({ ...p })) }), true;
    if (frame.action === "add") {
      const text = typeof args.text === "string" ? args.text.trim() : "";
      const mentions: string[] = Array.isArray(args.mentions) ? args.mentions.map(String) : [];
      if (!text || !mentions.length) return fail("invalid", "A note needs its text and the people it names."), true;
      const gone = mentions.find((m) => !chatOf.some((p) => p.name === m));
      if (gone) return fail("not_in_chat", `${gone} no longer sees this chat.`), true;
      d.emit({ type: "message", message: note(topic, text, me, mentions, Date.now()) });
      return ok({ topic }), true;
    }
    return fail("invalid", "Unknown notes action."), true;
  }

  /** Answers `/sharing…`; undefined for any other path. `reset` restores every fixture. */
  function route(url: URL, reset: () => void): Response | undefined {
    if (url.pathname === "/sharing") {
      if (url.searchParams.has("on")) on = true;
      if (url.searchParams.has("off")) on = false;
      reset();
      return new Response(on ? "sharing on" : "sharing off");
    }
    if (!url.pathname.startsWith("/sharing/")) return undefined;
    const q = (name: string) => url.searchParams.get(name) ?? "";
    switch (url.pathname) {
      case "/sharing/peer": {
        const person = people.find((p) => p.name === q("name"));
        if (!person) return new Response("no such person", { status: 404 });
        person.state = q("state") || "linked";
        refreshTopics(person.name);
        return new Response(person.state);
      }
      case "/sharing/revoke": {
        const share = received.find((s) => s.id === q("id"));
        if (!share) return new Response("no such share", { status: 404 });
        // Clients toast a received share's chats going themselves, as the server sends no toast.
        endReceived(share.id);
        return new Response("revoked");
      }
      case "/sharing/prompt": {
        const topic = q("topic") || "t9";
        if (!d.topics[topic]) return new Response("no such chat", { status: 404 });
        const text = q("text") || "Add oat milk to the pantry list.";
        d.emit({ type: "message", message: d.add({ topic, from: "owner", ts: Date.now(), text, format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } } }) });
        d.later(() => d.emit({ type: "message", message: d.add({ topic, from: "agent", ts: Date.now(), text: "Done." }) }), 500);
        return new Response("prompted");
      }
      case "/sharing/note": {
        const topic = q("topic") || "ts1";
        if (!chatPeople(topic)) return new Response("not a shared chat", { status: 404 });
        d.emit({ type: "message", message: note(topic, q("text") || "@Georgi dinner is at eight.", { name: "ana" }, ["georgi"], Date.now()) });
        return new Response("noted");
      }
    }
    return new Response("Not found", { status: 404 });
  }

  /** A chat started in a received shared project joins it. */
  function adopt(topic: string, group: string) {
    const share = received.find((s) => s.group === group);
    if (!share) return;
    sharedTopics[topic] = { share: share.id, person: share.person };
    d.topics[topic].peerSandbox = { name: share.project, state: "running" };
  }

  /** Exited conversations of received projects that no longer have a chat: history alone lists them. */
  function history(): J[] {
    if (!on) return [];
    const share = received.find((s) => s.id === "r-boris-trip");
    if (!share) return [];
    return [{ id: "history-peer-trip", provider: "claude", project: "trip", title: "Book the hostel", state: "exited", updated_ms: now - 2 * 86_400_000, conversation_key: "k-peer-trip", shared: { by: share.by, state: stateOf(share.person) }, sandbox: { name: "trip", state: "running" } }];
  }

  /** Back to the sharing world a fresh mock starts with. */
  function off() {
    on = !!process.env.MOCK_SHARING;
    before = undefined;
  }

  return { off, arrange, install, installEmpty, adopt, topicFields, history, refusal, agentsRefusal, handle, route, isShared: (topic: string) => on && !!sharedTopics[topic] };
}

const mealPlanPage = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Meal plan</title><style>:root{--bg:#fff;--fg:#111}@media (prefers-color-scheme: dark){:root{--bg:#111;--fg:#eee}}body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px system-ui}li{padding:4px 0}</style></head><body><h1>Meal plan</h1><ol><li>Monday: lentil curry</li><li>Tuesday: pasta e fagioli</li><li>Wednesday: shakshuka</li><li>Thursday: tofu stir-fry</li><li>Friday: pizza</li></ol></body></html>`;
