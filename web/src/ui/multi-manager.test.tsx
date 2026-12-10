// An agent with several managers: listed beneath each, the others named there; Managers… adds
// and removes them; leaving one manager's team keeps the others; a cycle is refused with its reason.
import { expect, test } from "vitest";
import { all, mock, openApp, poll, screen, waitFor, within, type Opened } from "../test/app";

const managerSets = async () => JSON.parse(await mock("/managers")) as Record<string, unknown>[];
const dialog = () => screen.queryByRole("dialog", { name: "Managers" });
const its = () => within(within(dialog()!).getByRole("group", { name: "Its Managers" })).getAllByRole("checkbox");
const mux = () => screen.getByRole("region", { name: "vendetta" });
const titled = (title: string) => all(".row", mux()).filter((r) => r.querySelector(".row__title")?.textContent === title);
const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });

/** "Web client parity" (in Fix the HUD resize's team) gets Release notes as a second manager from Managers…. */
async function addSecond(user: Opened["user"]) {
  await rightClick(user, titled("Web client parity")[0]);
  await user.click(await screen.findByRole("menuitem", { name: "Managers…" }));
  await waitFor(() => expect(its().map((el) => el.textContent)).toEqual([expect.stringMatching(/Fix the HUD resize/)]));
  expect(its()[0]).toHaveAttribute("aria-checked", "true");
  await user.type(within(dialog()!).getByRole("textbox", { name: "Find an agent" }), "release");
  await user.click(await waitFor(() => within(within(dialog()!).getByRole("group", { name: "Agents" })).getByRole("checkbox", { name: /Release notes/ })));
  await user.click(within(dialog()!).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(dialog()).toBeNull());
  await poll(managerSets, (sets) => expect(sets).toEqual([{ topic: "t1", managers: ["t2", "t3"] }]));
}

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1280, height: 900 },
]) {
  test(`a member of two managers shows beneath each, naming the other there, and both in its chat (${size.name})`, async () => {
    const { user } = await openApp("#/", size);
    await addSecond(user);
    await waitFor(() => expect(titled("Web client parity")).toHaveLength(2));
    // Beneath each manager, "also" and the other's name.
    const beneath = (manager: string) => {
      const rows = all(".row", mux()).map((r) => ({ title: r.querySelector(".row__title")?.textContent, depth: Number(r.getAttribute("data-depth") ?? 0), also: r.querySelector(".team-also .team-tag__names")?.textContent ?? "" }));
      const at = rows.findIndex((r) => r.title === manager);
      const team = [];
      for (let i = at + 1; i < rows.length && rows[i].depth > rows[at].depth; i++) team.push(rows[i]);
      return team.find((r) => r.title === "Web client parity");
    };
    expect(beneath("Fix the HUD resize")).toMatchObject({ depth: 1, also: "also Release notes" });
    expect(beneath("Release notes")).toMatchObject({ depth: 1, also: "also Fix the HUD resize" });
    expect(within(titled("Web client parity")[0]).getByRole("button", { name: "Also managed by Fix the HUD resize" })).toBeInTheDocument();
    // Beneath one manager, the mark names the other: a tap opens that one's chat, not the member's.
    await user.click(titled("Web client parity")[0].querySelector(".team-also")!);
    await waitFor(() => expect(location.hash).toBe("#/topic/t2"));
    // Its chat names both; the mark opens either one's chat from a short list.
    location.hash = "#/topic/t1";
    const mark = () => screen.getByRole("main", { name: "Web client parity" }).querySelector<HTMLElement>(".chat__head .team-tag--member")!;
    await waitFor(() => expect(mark()).toHaveAccessibleName("Managed by Fix the HUD resize and Release notes"));
    expect(mark()).not.toHaveAttribute("title");
    expect(mark().querySelector(".team-tag__names")).toHaveTextContent(/^Fix the HUD r…, Release notes$/);
    await user.click(mark());
    const choose = within(await screen.findByRole("menu", { name: "Open a Manager's Chat" }));
    // One layer: its managers, then Managers… to change them; Save's toast no longer over it.
    expect(choose.getAllByRole("menuitem").map((el) => el.textContent)).toEqual(["Fix the HUD resize", "Release notes", "Managers…"]);
    expect(document.querySelector(".toast")).toBeNull();
    await user.click(choose.getByRole("menuitem", { name: "Managers…" }));
    await waitFor(() => expect(its().map((el) => el.textContent)).toEqual([expect.stringMatching(/Fix the HUD resize/), expect.stringMatching(/Release notes/)]));
    await user.click(within(dialog()!).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(dialog()).toBeNull());
    await user.click(mark());
    await user.click(within(await screen.findByRole("menu", { name: "Open a Manager's Chat" })).getByRole("menuitem", { name: "Release notes" }));
    await waitFor(() => expect(location.hash).toBe("#/topic/t3"));
  });
}

test("Remove from a manager beneath it leaves that team alone; removing in Managers… too", async () => {
  const { user } = await openApp("#/");
  await addSecond(user);
  // The row beneath Release notes: its menu leaves Release notes.
  const underRelease = await waitFor(() => all(".row", mux()).find((r) => r.querySelector(".team-also")?.textContent?.includes("Fix the HUD resize"))!);
  await rightClick(user, underRelease);
  await user.click(await screen.findByRole("menuitem", { name: "Remove from Release notes’s Team" }));
  await waitFor(() => expect(titled("Web client parity")).toHaveLength(1));
  await waitFor(() => expect(titled("Web client parity")[0].querySelector(".team-also")).toBeNull());
  // Still in Fix the HUD resize's team; Managers… removes that one too.
  await rightClick(user, titled("Web client parity")[0]);
  expect(await screen.findByRole("menuitem", { name: "Remove from Fix the HUD resize’s Team" })).toBeInTheDocument();
  await user.click(screen.getByRole("menuitem", { name: "Managers…" }));
  await user.click(await waitFor(() => its()[0]));
  await waitFor(() => expect(its()[0]).toHaveAttribute("aria-checked", "false"));
  await user.click(within(dialog()!).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(dialog()).toBeNull());
  await poll(managerSets, (sets) => expect(sets).toEqual([{ topic: "t1", managers: ["t2", "t3"] }, { topic: "t1", managers: [] }]));
  await waitFor(() => expect(titled("Web client parity")[0]).not.toHaveClass("row--member"));
});

test("a manager that would make the agent its own manager is refused, its reason shown, nothing changed", async () => {
  // Web client parity manages Release notes through an agent without a chat here: the server knows, this client does not.
  const { user } = await openApp("#/");
  await mock("/hidden-manager?member=t3&manager=t1");
  await rightClick(user, titled("Web client parity")[0]);
  await user.click(await screen.findByRole("menuitem", { name: "Managers…" }));
  await user.click(await waitFor(() => within(within(dialog()!).getByRole("group", { name: "Agents" })).getByRole("checkbox", { name: /Release notes/ })));
  await user.click(within(dialog()!).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(within(dialog()!).getByRole("alert")).toHaveTextContent(/^An agent cannot join the team of a manager in its own team, at any depth$/));
  expect(titled("Web client parity")).toHaveLength(1);
});
