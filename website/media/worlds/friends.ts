// The friends world: Dessi hosts, Tom and Rui join her container project trail-maps,
// a hiking route app. This is Dessi's own Vendetta; friends-tom.ts is what Tom sees.
import { type J, type Mock, clear, connections, hour, minute, peopleAs, tools, usage } from "./lib";

export const capabilities = (over: Record<string, J> = {}): J[] =>
  ["claude-login", "git-proxy", "services", "master"].map((name) => ({ name, on: true, applied: true, available: true, ...over[name] }));

/** The trail-maps conversations, the same on both sides. */
export function trailChats(m: Mock, mine: "Dessi" | "Tom") {
  const { said, working, ago } = tools(m);
  const by = (name: string, via: J = { kind: "app" }) => (name === mine ? {} : { origin: { kind: "person", name, via } });

  said("tm1", 190, "owner", "Plan a two-day loop from Malyovitsa hut over the Scary Lake, about 14 km a day.", by("Dessi"));
  said("tm1", 186, "agent", "Here is a loop of 27.4 km with 1,890 m of climbing:\n\n| Day | From | To | Distance | Climb |\n| --- | --- | --- | --- | --- |\n| 1 | Malyovitsa hut | Scary Lake shelter | 13.1 km | 1,120 m |\n| 2 | Scary Lake shelter | Malyovitsa hut, by the Urdini lakes | 14.3 km | 770 m |\n\nDay 1 has one exposed stretch below the ridge. I marked it on the route.");
  said("tm1", 64, "owner", "Tom here. Can day 2 skip the scree field? My knee won't like it.", by("Tom"));
  said("tm1", 62, "agent", "Yes, Tom. The path along the east shore of the upper Urdini lake avoids the scree and adds 0.9 km. Day 2 is now 15.2 km with the same climb.");
  said("tm1", 31, "owner", "Add the spring below the shelter as a waypoint, we always refill there.", by("Rui"));
  said("tm1", 30, "agent", "Added **Spring below Scary Lake shelter** at 2,410 m, 350 m before the shelter on day 1. Rui, I marked it as seasonal: it is often dry after mid-September.");

  said("tm2", 26, "owner", "Import the waypoints from my old GPX files and remove the duplicates.", by("Dessi"));
  working(
    "tm2", 2,
    "The three files hold 214 waypoints. 61 are within 15 m of another one with a similar name, so I'm merging those and keeping the newer coordinates.\n\n⏺ Bash(python tools/gpx_merge.py data/gpx/*.gpx)\n⏺ Edit(data/waypoints.geojson)",
    [["Read the GPX files", "done"], ["Merge duplicates", "active"], ["Check names against the map", "pending"]],
  );

  said("tm3", 52, "owner", "The map is useless without signal. Make it work offline.", by("Rui"));
  said("tm3", 50, "agent", "The app can keep tiles for the areas you choose. A whole range at full detail is large, so I need to know how much to keep.");
  m.questions.ask(
    "tm3", "tiles",
    [{
      question: "How much of Rila should work offline?",
      options: [
        { label: "The planned route, 2 km each side", detail: "About 40 MB" },
        { label: "The whole national park", detail: "About 310 MB" },
        { label: "Ask on each trip" },
      ],
      recommended: 0,
    }],
    { then: "The planned route with 2 km each side it is. The app now downloads 38 MB of tiles when you save a trip.", ts: ago(49), live: false },
  );
}

export default function friends(m: Mock) {
  const w = m.world;
  const t = tools(m);
  const { now, said } = t;
  clear(m);
  connections(m, "dessi-hikes");
  usage(m, { tm1: [72_400, 1_000_000, 61], tm2: [118_900, 1_000_000, 97], tm3: [41_700, 1_000_000, 33] }, [22, 37]);
  Object.assign(w.details, { question: "How much of Rila should work offline?", running: "Merging duplicate waypoints" });
  m.custom.runningLine = () => "61 duplicates merged; checking the names against the map.";

  t.project("g-trail", "trail-maps", { machine: { name: "trail-maps", state: "running" } });
  t.project("g-blog", "hut-notes");
  t.agent("tm1", "Rila two-day loop", "idle", "g-trail", "claude", { created_ms: now - 200 * minute });
  t.agent("tm2", "Waypoint import", "running", "g-trail", "claude", { tools: [{ name: "Bash", detail: "python tools/gpx_merge.py data/gpx/*.gpx" }] });
  t.agent("tm3", "Offline tiles", "question", "g-trail", "claude");
  t.agent("bn1", "October trip report", "idle", "g-blog", "claude");
  for (const id of ["tm1", "tm2", "tm3"]) (w.machines ?? w.sandboxes)[id] = { name: "trail-maps", state: "running" };

  said("master", 70, "owner", "Who used trail-maps today?");
  said("master", 69, "agent", "Tom asked for a change to day 2 of the Rila loop an hour ago, and Rui added a waypoint and asked for offline maps. **Offline tiles** is waiting on a question about how much to keep.");
  trailChats(m, "Dessi");
  said("bn1", 400, "owner", "Turn my notes from the October trip into a post.");
  said("bn1", 395, "agent", "The draft is in `posts/2026-10-rila.md`: 640 words, with the three photos you marked. I kept your line about the fog on the ridge as the opening.");

  // Sharing and People: Tom and Rui, the projects of this world, and its skills.
  peopleAs(m, {
    '"vendetta"': '"trail-maps"', "project:vendetta": "project:trail-maps", "s-vendetta-ana": "s-trail-maps-tom",
    xdealer: "hut-notes", dotfiles: "gear-list", pinebox: "bike-routes", groceries: "ski-trips", shop: "photo-blog",
    "ana-k": "tom-hikes", ana: "tom", Ana: "Tom", boris: "rui", Boris: "Rui", georgi: "dessi", Georgi: "Dessi",
    humanizer: "trip-report", "Remove signs of AI writing": "Turns notes and photos into a post",
    "writing-plans": "gpx-tools", "Plans for multi-step work": "Reads, merges, and checks GPX tracks",
    "refero-design": "map-style", "UI design research": "The app's colours and symbols for trails",
    "systematic-debugging": "route-check", "Find the cause before fixing": "Checks a route against the map and the season",
    "proton-pass": "keyring", brave: "browser", "legacy-sse": "old-weather",
  }, ["cleo", "dana"]);
  // Rui's address is live; `/people/address?name=rui&state=fix` shows the steps to fix it.
  const swapped = m.custom.people;
  m.custom.people = (fixture: J) => {
    const f = swapped(fixture);
    for (const p of f.overview.people) if (p.address.state === "fix") p.address.state = "live";
    // trail-maps is shared with Rui too, as the chats say.
    if (!process.env.FRIENDS_BEFORE_RUI) {
      f.overview.me.projects.find((p: J) => p.name === "trail-maps").shared_with.push({ person: "rui", display_name: "Rui", share: "s-trail-maps-rui" });
      f.overview.me.line = "3 projects · 1 shared";
      f.overview.people.find((p: J) => p.name === "rui").projects.push({ name: "trail-maps", owner: "me", share: "s-trail-maps-rui", state: "running" });
    }
    return f;
  };
  // Tom shares his bike-routes project with Dessi.
  t.project("g-peer-tom-bike", "bike-routes", { shared_by: "Tom", sandbox: { name: "bike-routes", state: "running" } });
  t.agent("tb1", "Gravel loop from Pancharevo", "idle", "g-peer-tom-bike", "claude", { peerSandbox: { name: "bike-routes", state: "running" }, created_ms: now - 90 * minute });
  said("tb1", 88, "owner", "Find a gravel loop from Pancharevo, about 50 km, back before lunch.", { origin: { kind: "person", name: "Tom", via: { kind: "app" } } });
  said("tb1", 85, "agent", "A 48 km loop over Bistritsa and the Iskar dam, 820 m of climbing, mostly forest road. The track is in `routes/pancharevo-gravel.gpx`.");
  said("tb1", 20, "owner", "Is there water on the way?");
  said("tb1", 19, "agent", "Two springs: one at the Bistritsa chapel, km 14, and one below Kokalyane, km 31. Dessi, both run all year.");
  const person = (name: string, display_name: string, extra: J = {}) => ({ name, display_name, admin: false, me: false, state: "linked", ...extra });
  const instance = (name: string, display_name: string, port: number, extra: J = {}) => ({
    name, display_name, port, web_url: `https://workstation.example.ts.net:${port}`, state: "ready", worker_running: true, endpoint_up: true, current: true, link: "linked",
    projects: [], capabilities: capabilities({ master: { on: false } }), own: [], ...extra,
  });
  w.sharing.arrange({
    me: { name: "dessi", display_name: "Dessi" },
    people: [{ name: "dessi", display_name: "Dessi", admin: true, me: true, state: "linked" }, person("tom", "Tom"), person("rui", "Rui")],
    // FRIENDS_BEFORE_RUI: the day Dessi shares the project with Rui.
    given: [
      { id: "s-trail-tom", project: "trail-maps", person: "tom", name: "Tom", created_ms: now - 3 * 24 * hour },
      ...(process.env.FRIENDS_BEFORE_RUI ? [] : [{ id: "s-trail-rui", project: "trail-maps", person: "rui", name: "Rui", created_ms: now - 3 * 24 * hour }]),
    ],
    instances: [instance("tom", "Tom", 8744), instance("rui", "Rui", 8745, { capabilities: capabilities({ master: { on: false }, "git-proxy": { on: false } }) })],
    projects: {
      dessi: [{ name: "trail-maps", state: "running", repo: "/home/dessi/projects/trail-maps", origin: "existing", image_current: true, memory: "4g", agents: 3, shares: [{ id: "s-trail-tom", name: "Tom" }, { id: "s-trail-rui", name: "Rui" }] }],
      tom: [],
      rui: [],
    },
    received: [{ id: "r-tom-bike", project: "bike-routes", group: "g-peer-tom-bike", person: "tom", by: "Tom" }],
    sharedTopics: { tb1: { share: "r-tom-bike", person: "tom" } },
    receivedPeople: { "r-tom-bike": [{ name: "tom", display_name: "Tom" }] },
    tools: [
      { kind: "mcp", name: "elevation", state: "ok", reload: true },
      { kind: "skill", name: "gpx-tools", description: "Reads, merges, and checks GPX tracks", state: "ok" },
      { kind: "skill", name: "map-style", description: "The app's colours and symbols for trails", state: "ok" },
      { kind: "skill", name: "trip-report", description: "Turns notes and photos into a post", state: "ok" },
    ],
    picks: { people: { tom: ["mcp:elevation", "skill:gpx-tools"], rui: ["skill:gpx-tools"] }, machines: ["skill:gpx-tools", "skill:map-style"], everyone: [], own: {}, stale: {}, reloads: [] },
  });
}
