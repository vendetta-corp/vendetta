// A member whose manager runs in another project.
// Changelog sweep runs in acme-art.shop; its manager, Docs lead, in docs-site.
// That a phone's row keeps its name and mark whole is layout: e2e/cross-project.spec.ts.
import { expect, test } from "vitest";
import { go, openApp, screen, waitFor, within } from "../test/app";

/** The row titled exactly `title` within `scope`. */
const titled = (scope: HTMLElement, title: string) =>
  [...scope.querySelectorAll<HTMLElement>(".row")].filter((row) => row.querySelector(".row__title")?.textContent === title);
const group = (name: string) => screen.getByRole("region", { name });
/** The row titled `title` in a project page's Agents list. */
const pageRow = (project: string, title: string) => titled(within(screen.getByRole("main", { name: project })).getByRole("region", { name: "Agents" }), title)[0];

test("lists a member in its own project managed by its manager elsewhere, and in its manager's with its own project", async () => {
  const { user } = await openApp();
  // In its own project it heads a row of its own.
  const own = titled(group("acme-art.shop"), "Changelog sweep");
  expect(own).toHaveLength(1);
  expect(own[0]).not.toHaveClass("row--member");
  const mark = within(own[0]).getByTestId("managed-by");
  expect(mark).toHaveTextContent(/^Managed by Docs lead$/);
  expect(mark).toHaveAccessibleName("Managed by Docs lead");
  expect(own[0].querySelector(".team-tag--member:not(.managed-by)")).toBeNull();
  // Beneath its manager it stays nested, with its own project's name.
  const nested = titled(group("docs-site"), "Changelog sweep")[0];
  expect(nested).toHaveClass("row--member");
  expect(within(nested).getByTestId("elsewhere-project")).toHaveTextContent(/^acme-art\.shop$/);
  expect(within(nested).getByRole("img", { name: "In acme-art.shop" })).toBeInTheDocument();
  // A member sharing its manager's project wears neither.
  expect(titled(group("docs-site"), "API reference lead")[0].querySelector(".managed-by, .elsewhere-tag")).toBeNull();
  // "Managed by" opens the manager's chat; the nested row opens the member's.
  await user.click(mark);
  await waitFor(() => expect(location.hash).toBe("#/topic/t11"));
  await screen.findByRole("main", { name: "Docs lead" });
  await user.click(titled(group("docs-site"), "Changelog sweep")[0].querySelector(".row__title")!);
  await waitFor(() => expect(location.hash).toBe("#/topic/t12"));
});

test("marks the member the same way on each project's page", async () => {
  const { user } = await openApp("#/project/acme-art.shop");
  await waitFor(() => expect(within(pageRow("acme-art.shop", "Changelog sweep")).getByTestId("managed-by")).toHaveTextContent(/^Managed by Docs lead$/));
  go("#/project/docs-site");
  await screen.findByRole("main", { name: "docs-site" });
  await waitFor(() => expect(pageRow("docs-site", "Changelog sweep")).toHaveClass("row--member"));
  expect(within(pageRow("docs-site", "Changelog sweep")).getByTestId("elsewhere-project")).toHaveTextContent(/^acme-art\.shop$/);
  go("#/project/acme-art.shop");
  await screen.findByRole("main", { name: "acme-art.shop" });
  await user.click(within(pageRow("acme-art.shop", "Changelog sweep")).getByTestId("managed-by"));
  await waitFor(() => expect(location.hash).toBe("#/topic/t11"));
});
