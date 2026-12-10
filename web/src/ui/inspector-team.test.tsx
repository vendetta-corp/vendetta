// The inspector's Team view: a chat's managers above it to the top and, for a
// manager, its members beneath; the view stays as the owner moves between chats.
import { expect, test } from "vitest";
import { go, openApp, reloadApp, screen, waitFor, within } from "../test/app";

const inspector = () => within(screen.getByRole("complementary", { name: /^About / }));
const team = () => inspector().queryByRole("region", { name: "Team" });
const names = (region: string) => [...(team() && within(team()!).queryByRole("region", { name: region })?.querySelectorAll(".team-view__name") || [])].map((el) => el.textContent);

test("a sub-manager shows its managers above and its members beneath; a member shows the chain above it", async () => {
  const { user } = await openApp("#/topic/t13");
  await user.click(inspector().getByRole("button", { name: "Team" }));
  await waitFor(() => expect(names("Managers")).toEqual(["Docs lead"]));
  await waitFor(() => expect(names("Its team")).toEqual(["Endpoint examples", "Error codes table"]));
  expect(team()!.querySelector(".is-current .team-view__name")).toHaveTextContent(/^API reference lead$/);
  // A member opens from there; the view stays Team, now its chain above it, to the top.
  const member = [...within(team()!).getByRole("region", { name: "Its team" }).querySelectorAll<HTMLElement>(".team-view__name")].find((el) => el.textContent === "Endpoint examples")!;
  await user.click(member);
  await waitFor(() => expect(location.hash).toBe("#/topic/t14"));
  await waitFor(() => expect(names("Managers")).toEqual(["API reference lead", "Docs lead"]));
  expect(within(team()!).getByText("managed by")).toBeInTheDocument();
  expect(within(team()!).queryByRole("region", { name: "Its team" })).toBeNull();
  // An agent in no team says so.
  go("#/topic/t4");
  await waitFor(() => expect(within(team()!).getByRole("region", { name: "Managers" })).toHaveTextContent("In no team."));
});

test("the inspector's view stays as the owner moves between a manager and an agent, and after a reload", async () => {
  const { user } = await openApp("#/topic/t2");
  await user.click(inspector().getByRole("button", { name: "Team" }));
  await waitFor(() => expect(names("Its team")).toEqual(["Resumed audit", "Web client parity"]));
  go("#/topic/t1");
  await waitFor(() => expect(inspector().getByRole("button", { name: "Team" })).toHaveAttribute("aria-pressed", "true"));
  await waitFor(() => expect(names("Managers")).toEqual(["Fix the HUD resize"]));
  const again = await reloadApp();
  await waitFor(() => expect(names("Managers")).toEqual(["Fix the HUD resize"]), { timeout: 15_000 });
  // Terminal too: the chat now shown is read.
  await again.user.click(inspector().getByRole("button", { name: "Terminal" }));
  await waitFor(() => expect(inspector().getByRole("heading", { name: "Terminal" })).toBeInTheDocument());
  go("#/topic/t2");
  await waitFor(() => expect(inspector().getByRole("button", { name: "Terminal" })).toHaveAttribute("aria-pressed", "true"));
  expect(inspector().getByRole("heading", { name: "Terminal" })).toBeInTheDocument();
  expect(team()).toBeNull();
});
