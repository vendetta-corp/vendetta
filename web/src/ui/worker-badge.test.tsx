// Where each chat runs (#381): on a coordinator's fleet every chat names its worker, its own
// endpoint's too, and a sandbox's chat its sandbox; a row puts the place before its folder or
// beside its name, the header and details in full, and search finds a chat by it. Two projects
// of one name, one on each worker, fold apart (docs/app-protocol.md, "Workers").
import { expect, test } from "vitest";
import { all, mock, openApp, reloadApp, row, screen, waitFor, within } from "../test/app";

const rows = (title: string) => all(".sidebar .row").filter((el) => el.querySelector(".row__title")?.textContent === title);

test("off a coordinator a host's chat names no place, a sandbox's its sandbox", async () => {
  await openApp();
  expect(all(".sidebar .worker-mark")).toHaveLength(0);
  expect(row("Product photos").querySelector(".place-mark")).toBeNull();
  expect(within(row("Pantry sync")).getByRole("img", { name: "On sandbox groceries" })).toBeInTheDocument();
});

test("on a fleet every chat names where it runs, search finds it by that, and same-named projects fold apart", async () => {
  const { user } = await openApp("#/", { before: () => mock("/on-workers") });
  // Every row names its worker: vm's chat vm, the rest desk.
  await waitFor(() => expect(within(row("Checkout copy")).getByRole("img", { name: "On vm" })).toBeInTheDocument());
  expect(within(row("Product photos")).getByRole("img", { name: "On desk" })).toBeInTheDocument();
  expect(within(row("Pantry sync")).getByRole("img", { name: "On desk · sandbox groceries" })).toBeInTheDocument();
  // Search finds a chat by where it runs.
  await user.keyboard("{Control>}k{/Control}");
  const search = await screen.findByRole("dialog", { name: "Search" });
  await user.keyboard("vm");
  await within(search).findByText("Checkout copy");
  await user.keyboard("{Escape}");
  // Two acme-art.shop projects: one on vm, one on desk.
  const shops = screen.getAllByRole("region", { name: "acme-art.shop" }).filter((el) => el.closest(".sidebar"));
  expect(shops).toHaveLength(2);
  const on = (name: string) => shops.find((shop) => within(shop.querySelector<HTMLElement>(".project")!).queryByRole("img", { name }));
  expect(on("On vm")).toBeTruthy();
  const here = on("On desk")!;
  expect(here).toBeTruthy();
  // Folding one leaves the other open, after a reload too.
  await user.click(within(here).getByRole("button", { name: "Hide acme-art.shop's agents" }));
  await waitFor(() => expect(rows("Product photos")).toHaveLength(0));
  expect(rows("Checkout copy").length).toBeGreaterThan(0);
  await reloadApp();
  await waitFor(() => expect(rows("Checkout copy").length).toBeGreaterThan(0));
  expect(rows("Product photos")).toHaveLength(0);
  // The header says it in full.
  await user.click(rows("Checkout copy")[0].querySelector<HTMLElement>(".row__link")!);
  await waitFor(() => expect(document.querySelector(".chat__head .chat__place")).toHaveTextContent(/^vm$/));
});
