// The window an agent's title opens, and what a chat still offers while its host is out of reach.
// What it says of subagents, teams, hosts and restarts: subagents, teams, workers, agent-actions.
import { expect, test } from "vitest";
import { type Opened, all, go, inFlight, mock, newChatScreen, openAbout, openApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

const about = (name: string) => screen.queryByRole("dialog", { name: `About ${name}` });

test("on a phone it is a sheet, and its host's menu opens in it", async () => {
  const { user } = await openApp("#/topic/t4", {
    width: 390,
    height: 844,
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  const sheet = await openAbout(user, "Checkout copy");
  expect(sheet.tagName).toBe("DIALOG");
  expect(within(sheet).getByRole("button", { name: "Stop agent" })).toBeEnabled();
  await user.click(within(sheet).getByRole("button", { name: "vm" }));
  // Outside a modal dialog nothing can be pressed.
  expect((await screen.findByRole("menu", { name: "On vm" })).closest("dialog")).toBe(sheet);
});

test("Escape leaves the model being typed, and only then the window", async () => {
  const { user } = await openApp("#/topic/t4");
  const window = within(await openAbout(user, "Checkout copy"));
  const model = await window.findByRole("combobox", { name: "Switch model" });
  // It stands still until what its provider takes was read.
  await waitFor(() => expect(model).toBeEnabled());
  await user.selectOptions(model, "Other…");
  const field = window.getByRole("textbox", { name: "Model name" });
  await waitFor(() => expect(field).toHaveFocus());
  await user.keyboard("claude{Escape}");
  expect(window.queryByRole("textbox", { name: "Model name" })).toBeNull();
  expect(about("Checkout copy")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(about("Checkout copy")).toBeNull());
});

test("while it is open the keys are its own: no digit or Ctrl+Enter answers the question behind it", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  const window = within(await openAbout(user, "Fix the HUD resize"));
  // What it asks, under its state.
  expect(document.querySelector(".about__says")!.textContent).toMatch(/\?$/);
  await user.keyboard("2");
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(window.getByRole("button", { name: "Usage details" })).toBeInTheDocument();
  expect(frames).toHaveLength(0);
});

test("each manager and member shows what its own host says, not this chat's", async () => {
  const { user } = await openApp("#/topic/t2", {
    before: async () => {
      await mock("/fleet?paired");
      // Its member runs on vm, which the coordinator does not hear.
      await mock("/fleet?vm=unreachable");
      await mock("/on-workers?vm=t1");
    },
  });
  const window = await openAbout(user, "Fix the HUD resize");
  const team = within(within(window).getByRole("region", { name: "Team" }));
  const state = (name: string) => within(team.getByRole("button", { name: new RegExp(name) })).getByRole("img").getAttribute("aria-label");
  await waitFor(() => expect(state("Web client parity")).toBe("Unknown"));
  expect(state("Resumed audit")).toBe("Starting…");
});

test("its changes open their tab even when nothing changed yet", async () => {
  const { user, store } = await openApp("#/topic/t5");
  const window = within(await openAbout(user, "Product photos"));
  await user.click(window.getByRole("button", { name: /#412/ }));
  const tab = await screen.findByRole("tab", { name: /^Changes/ });
  expect(tab).toHaveAttribute("aria-selected", "true");
  // In a chat where it was not asked for, the inspector opens on what that chat has.
  store.show({ kind: "topic", topic: "t2" });
  await waitFor(() => expect(screen.getByRole("main", { name: "Fix the HUD resize" })).toBeInTheDocument());
});

test("out of reach, a chat keeps what waits to be sent and takes nothing back", async () => {
  const { user } = await openApp("#/topic/t1", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers?vm=t1");
    },
  });
  const field = await waitFor(() => document.querySelector<HTMLElement>(".composer .composer__field")!);
  await user.type(field, "later, please");
  await user.click(screen.getByRole("button", { name: "Queue for after this turn" }));
  const cards = () => within(screen.getByRole("list", { name: "Queued messages" }));
  await waitFor(() => expect(cards().getByRole("button", { name: "Remove queued message" })).toBeInTheDocument());
  await mock("/fleet?vm=unreachable");
  await waitFor(() => expect(strip()).toHaveTextContent("vm is unreachable"));
  expect(cards().getByText("later, please")).toBeInTheDocument();
  expect(cards().queryAllByRole("button")).toHaveLength(0);
  await user.click(strip()!);
  expect(screen.getByRole("region", { name: "Queued" })).toBeInTheDocument();
  expect(within(screen.getByRole("region", { name: "Queued" })).queryAllByRole("button")).toHaveLength(0);
});

test("the strip's button is named by all it shows", async () => {
  await openApp("#/topic/t4");
  await mock("/progress?topic=t4&step=0");
  await mock(`/subagents?topic=t4&subagents=${encodeURIComponent(JSON.stringify([{ id: "s1", description: "Read the docs", status: "running" }]))}`);
  await waitFor(() => expect(strip()).toHaveTextContent("1 subagent"));
  expect(strip()).toHaveAccessibleName(/^Show Progress: Fix login token refresh, 1 subagent, 0 of 5 done$/);
  expect(strip()).toHaveAttribute("aria-expanded", "false");
});

test("a turn nobody timed counts from when this device first saw it, whatever chat is open", async () => {
  const { store } = await openApp("#/topic/t4");
  const first = store.runningSince.get("t14");
  expect(first).toBeTypeOf("number");
  store.show({ kind: "topic", topic: "t14" });
  await waitFor(() => expect(screen.getByRole("main", { name: "Endpoint examples" })).toBeInTheDocument());
  expect(store.runningSince.get("t14")).toBe(first);
  await mock("/state?topic=t14&state=idle");
  await waitFor(() => expect(store.runningSince.has("t14")).toBe(false));
  expect(all(".strip__since")).toHaveLength(0);
  // One deleted as it runs is forgotten too.
  await mock("/state?topic=t14&state=running");
  await waitFor(() => expect(store.runningSince.has("t14")).toBe(true));
  await mock("/forget?topic=t14");
  await waitFor(() => expect(store.state.topics.t14).toBeUndefined());
  expect(store.runningSince.has("t14")).toBe(false);
});

const headGlyph = () => document.querySelector(".chat__glyph [role=img]")?.getAttribute("aria-label");
const aboutGlyph = () => document.querySelector(".about__state [role=img]")?.getAttribute("aria-label");

test("with its sandbox stopped, neither the title nor the window says it works", async () => {
  const { user, store } = await openApp("#/");
  const inside = Object.values(store.state.topics).find((t) => t.sandbox?.state === "running" && !t.shared)!;
  await mock(`/state?topic=${inside.id}&state=running`);
  store.show({ kind: "topic", topic: inside.id });
  await waitFor(() => expect(headGlyph()).toBe("Working"));
  await mock(`/sandbox?name=${inside.sandbox!.name}&state=stopped`);
  await waitFor(() => expect(headGlyph()).toBe("Unknown"));
  await openAbout(user, inside.title);
  expect(aboutGlyph()).toBe("Unknown");
  expect(document.querySelector(".about__state strong")).toHaveTextContent(`${inside.sandbox!.name} is stopped`);
  expect(document.querySelector(".chat__title")).toHaveClass("is-dimmed");
});

test("ended, the window says a message starts it again and when it was last active, its sandbox down or not", async () => {
  const { user } = await openApp("#/topic/t9");
  await mock("/state?topic=t9&state=exited");
  await mock("/sandbox?name=groceries&state=stopped");
  await waitFor(() => expect(headGlyph()).toBe("Ended"));
  await openAbout(user, "Pantry sync");
  expect(document.querySelector(".about__state strong")).toHaveTextContent(/^Ended, a message starts it again$/);
  expect(document.querySelector(".about__since")).toHaveTextContent(/^last active /);
});

test("with its sharer out of reach, the title and the window both say so", async () => {
  const { user } = await openApp("#/topic/ts1", { before: () => mock("/sharing?on") });
  try {
    await mock("/state?topic=ts1&state=running");
    await waitFor(() => expect(headGlyph()).toBe("Working"));
    await mock("/sharing/peer?name=ana&state=unreachable");
    await waitFor(() => expect(headGlyph()).toBe("Unknown"));
    expect(document.querySelector(".chat__place .is-down")).toHaveTextContent("Ana offline");
    await openAbout(user, "Meal plan");
    expect(aboutGlyph()).toBe("Unknown");
    expect(document.querySelector(".about__state strong")).toHaveTextContent("Ana's Vendetta is unreachable");
  } finally {
    await mock("/sharing?off");
  }
});

test("Escape closes the window from its Model picker", async () => {
  const { user } = await openApp("#/topic/t4");
  const window = within(await openAbout(user, "Checkout copy"));
  const model = await window.findByRole("combobox", { name: "Switch model" });
  await waitFor(() => expect(model).toBeEnabled());
  model.focus();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(about("Checkout copy")).toBeNull());
});

test("out of reach, the host's menu says nothing else runs there, and the pickers stand still and say why", async () => {
  const { user } = await openApp("#/topic/t4", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers?vm=t4");
    },
  });
  const window = within(await openAbout(user, "Checkout copy"));
  await waitFor(() => expect(window.getByRole("combobox", { name: "Switch model" })).toBeEnabled());
  await mock("/fleet?vm=unreachable");
  await waitFor(() => expect(window.getByRole("combobox", { name: "Switch model" })).toBeDisabled());
  expect(window.getByRole("combobox", { name: "Switch effort" })).toBeDisabled();
  expect(document.querySelector(".model-picks")).toHaveTextContent("vm is unreachable");
  await user.click(window.getByRole("button", { name: "vm" }));
  expect(within(await screen.findByRole("menu", { name: "On vm" })).getAllByRole("menuitem").map((el) => el.textContent)).toEqual(["Nothing else runs on vm"]);
});

test("the strip names a call in flight, never one that is done", async () => {
  await openApp("#/topic/t1");
  await inFlight("t1", [{ name: "Bash", detail: "cargo test" }, { name: "Read", detail: "src/a.ts", done: true }]);
  await waitFor(() => expect(strip()).toHaveTextContent("Running cargo test"));
  await inFlight("t1", [{ name: "Read", detail: "src/a.ts", done: true }]);
  await waitFor(() => expect(strip()).toHaveTextContent(/^Working/));
});

/** The menu of the host an agent's window names, opened, by its items. */
async function hostMenu({ user, store }: Opened, chat: string, host: string) {
  const window = await openAbout(user, chat);
  await waitFor(() => expect(store.projects).toBeTruthy());
  await user.click(within(window).getByRole("button", { name: host }));
  return within(await screen.findByRole("menu", { name: `On ${host}` }));
}

test("another agent of its project starts beside it: on its host, in its sandbox, or not where the project has no place", async () => {
  const fleet = async () => {
    await mock("/fleet?on");
    await mock("/on-workers");
  };
  const app = await openApp("#/topic/t9", { before: fleet });
  const { user } = app;
  // Its sandbox, never the host beneath it nor the project's default by chance.
  await user.click(await (await hostMenu(app, "Pantry sync", "desk")).findByRole("menuitem", { name: "New groceries agent on desk, sandbox groceries" }));
  expect(await newChatScreen().findByRole("group", { name: "Host: desk, sandbox groceries" })).toBeInTheDocument();
  await user.click(newChatScreen().getByRole("button", { name: "Cancel" }));
  // On a host of the project that is not its default.
  go("#/topic/t5");
  await screen.findByRole("main", { name: "Product photos" });
  await user.click(await (await hostMenu(app, "Product photos", "desk")).findByRole("menuitem", { name: "New acme-art.shop agent on desk" }));
  expect(await newChatScreen().findByRole("button", { name: "Host: desk" })).toBeInTheDocument();
  await user.click(newChatScreen().getByRole("button", { name: "Cancel" }));
  // vm is no place of the project: nothing to offer there.
  go("#/topic/t4");
  await screen.findByRole("main", { name: "Checkout copy" });
  const menu = await hostMenu(app, "Checkout copy", "vm");
  expect(menu.queryByRole("menuitem", { name: /^New / })).toBeNull();
});

test("a host that takes no agent of its project says why and starts none", async () => {
  const app = await openApp("#/topic/t5", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  const { store } = app;
  await store.refreshProjects();
  store.projects = store.projects!.map((p) => ({ ...p, places: p.places?.map((place) => (place.place === "desk" ? { ...place, checkout: undefined, refused: "project_unreachable" as const, reason: "forge.example does not answer from desk" } : place)) }));
  store.changed();
  const item = await (await hostMenu(app, "Product photos", "desk")).findByRole("menuitem", { name: /^New acme-art\.shop agent on desk/ });
  expect(item).toBeDisabled();
  expect(item).toHaveTextContent("forge.example does not answer from desk");
});

test("a headless agent shows Headless beside its harness and hides Terminal in its details", async () => {
  const { user } = await openApp("#/topic/t2");
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  expect(screen.getByRole("tab", { name: "Terminal" })).toBeInTheDocument();
  await mock("/headless?topic=t2");
  await waitFor(() => expect(screen.queryByRole("tab", { name: "Terminal" })).toBeNull());
  await openAbout(user, "Fix the HUD resize");
  expect(about("Fix the HUD resize")).toHaveTextContent("Headless");
});

test("Go on headless and Go on in a terminal send restart with headless true and false", async () => {
  const frames = sentFrames(["agents"]);
  const { user } = await openApp("#/topic/t7");
  const chat = await screen.findByRole("main", { name: "Training coach" });
  const title = () => chat.querySelector<HTMLElement>(".chat__about")!;
  await user.click(title());
  await user.click(await screen.findByRole("menuitem", { name: "Go on headless" }));
  await waitFor(() =>
    expect(frames).toContainEqual(expect.objectContaining({ type: "agents", action: "restart", args: { topic: "t7", headless: true } })),
  );
  // Once headless, the menu offers Go on in a terminal, which sends headless: false; not while it still changes.
  await user.click(title());
  const back = await screen.findByRole("menuitem", { name: "Go on in a terminal" });
  await waitFor(() => expect(back).toBeEnabled());
  await user.click(back);
  await waitFor(() =>
    expect(frames).toContainEqual(expect.objectContaining({ type: "agents", action: "restart", args: { topic: "t7", headless: false } })),
  );
});

test("Go on headless is hidden for a computer omitted from launch_options.headless", async () => {
  const { user, store } = await openApp("#/topic/t7");
  const chat = await screen.findByRole("main", { name: "Training coach" });
  await waitFor(() => expect(store.launchOptions).toBeDefined());
  // Point t7 at an older linked worker not present in launchOptions.headless.
  store.launchOptions = { ...store.launchOptions!, headless: { other: { claude: false } } };
  (store as unknown as { changed: () => void }).changed();
  await user.click(chat.querySelector<HTMLElement>(".chat__about")!);
  await screen.findByRole("menuitem", { name: "Restart" });
  expect(screen.queryByRole("menuitem", { name: "Go on headless" })).toBeNull();
});
