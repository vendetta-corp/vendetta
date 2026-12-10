// The resources plugin's page against the mock's (docs/dev/plugin-ui-resources.md, mock/resources.ts):
// its nav entry's status and key, the hosts collapsed to their title lines, a host opened to its
// meters, sparklines, and tables, narrow columns left out on a phone, the single host open, and the
// Overview's Hosts row and notices opening the page. Where a phone puts a host's meters, and figures
// that move holding their width, stay in e2e/resources.spec.ts: they are layout.
import { describe, expect, test } from "vitest";
import { all, go, mock, openApp, screen, waitFor, within } from "../test/app";

/** Opens the app on fresh fixtures with the resources plugin on, its figures still unless `move`. */
const open = (route: string, query = "variant=full&move=0", width?: number, height?: number) => openApp(route, { width, height, before: () => mock(`/resources?on=1&${query}`) });

const $ = <T extends HTMLElement = HTMLElement>(selector: string, root: ParentNode = document) => root.querySelector<T>(selector);
const must = <T extends HTMLElement = HTMLElement>(selector: string, root: ParentNode = document) => {
  const found = $<T>(selector, root);
  if (!found) throw new Error(`no ${selector}`);
  return found;
};
const resources = () => screen.getByRole("main", { name: "Resources" });
const host = (name: string) => must(`[data-section="host:${name}"]`, resources());
const nav = () => {
  const found = all(".sidebar .nav-item").find((el) => el.textContent?.includes("Resources"));
  if (!found) throw new Error("no Resources nav item");
  return found;
};
const texts = (els: Element[]) => els.map((el) => el.textContent?.trim());

describe("on a computer", () => {
  test("the nav entry shows its status, F opens the page, and its hosts open to their figures", async () => {
    const { user } = await open("#/settings");
    await waitFor(() => expect(must(".nav-item__status", nav()).textContent?.trim()).toBe("91%"));
    expect(must(".nav-item__status", nav())).toHaveClass("is-ask");
    expect(must(".nav-status__dot", nav())).toBeInTheDocument();
    expect($(".nav-item__count", nav())).toBeNull();
    expect(nav()).toHaveAttribute("aria-label", "Resources, 91%");
    const row = () => must('[data-action="nav:resources/resources"]', screen.getByRole("region", { name: "Shortcuts" }));
    await waitFor(() => expect(row()).toHaveTextContent("F"));
    await user.click(within(row()).getByRole("button", { name: "Change Resources" }));
    await user.keyboard("g");
    await waitFor(() => expect(within(row()).getByRole("alert")).toHaveTextContent(/^G is already Changes\.$/));
    await user.keyboard("d");
    await waitFor(() => expect(must(".shortcut__keys", row())).toHaveTextContent("D"));
    await user.click(within(row()).getByRole("button", { name: "Reset Resources" }));
    await waitFor(() => expect(must(".shortcut__keys", row())).toHaveTextContent("F"));

    go("#/");
    await screen.findByRole("main", { name: "Overview" });
    await user.keyboard("f");
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/resources\/resources$/));
    await waitFor(() => expect(nav()).toHaveAttribute("aria-current", "page"));
    await waitFor(() => within(resources()).getByRole("heading", { name: "Resources" }));
    await waitFor(() => within(resources()).getByText("4 hosts · 1 needs attention"));
    expect(all(".dash-notice", resources())).toHaveLength(3);

    await waitFor(() => expect(must(".ui-section__dot", host("arch"))).toHaveClass("is-ask"));
    expect(must(".ui-section__subtitle", host("arch"))).toHaveTextContent("16 cores");
    expect(all(".ui-section__trailing .ui-meter.is-compact", host("arch"))).toHaveLength(3);
    expect(within(host("arch")).getByRole("meter", { name: "CPU" })).toHaveAttribute("aria-valuetext", "91%");
    expect($(".ui-section__body", host("arch"))).toBeNull();
    expect(must(".ui-section__subtitle", host("studio")).textContent?.trim()).toBe("Unreachable since 14:02");
    expect(within(host("studio")).queryAllByRole("button")).toHaveLength(0);

    await user.click(within(host("arch")).getByRole("button", { name: "arch" }));
    await waitFor(() => expect(within(host("arch")).getByRole("button", { name: "arch" })).toHaveAttribute("aria-expanded", "true"));
    const body = () => must(".ui-section__body", host("arch"));
    await waitFor(() => expect(within(body()).getByRole("meter", { name: "Memory" })).toHaveAttribute("aria-valuetext", "56.1 / 61.0 GiB"));
    expect(all(".ui-meter:not(.is-compact)", body())).toHaveLength(5);
    expect(all(".ui-spark__svg", body())).toHaveLength(4);
    const cpuSpark = all(".ui-spark", body()).find((el) => el.textContent?.includes("CPU"))!;
    expect(all(".ui-spark__stroke", cpuSpark)).toHaveLength(2);
    expect(all(".ui-spark.is-bars .ui-spark__bar", body())).toHaveLength(16);
    const agents = within(within(body()).getByRole("region", { name: "Agents" }));
    expect(texts(agents.getAllByRole("columnheader"))).toEqual(["Agent", "Project", "CPU", "Memory"]);
    expect(agents.getAllByRole("row")).toHaveLength(5);
    expect(must("tr.is-muted", body())).toHaveTextContent("website");
    await user.keyboard("o");
    await waitFor(() => expect(location.hash).not.toMatch(/resources/));
    await user.keyboard("f");
    await waitFor(() => must(".ui-section__body", host("arch")));
    await user.click(within(host("edge")).getByRole("button", { name: "edge" }));
    await waitFor(() => within(host("edge")).getByText("No agent in a scope"));
  });

  test("the Overview's Hosts row and its notices open Resources", async () => {
    const { user } = await open("#/");
    const overview = () => screen.getByRole("main", { name: "Overview" });
    const hosts = () => {
      const found = all(".dash-strip__part", overview()).find((el) => el.textContent?.includes("Hosts"));
      if (!found) throw new Error("no Hosts part");
      return found;
    };
    await waitFor(() => expect(hosts()).toHaveTextContent("arch"));
    expect(hosts()).toHaveTextContent("CPU 91% · RAM 92% · Disk 97%");
    await waitFor(() => expect(must(".dash-notice", overview())).toHaveTextContent("arch"));
    await user.click(hosts());
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/resources\/resources$/));
    await waitFor(() => within(resources()).getByRole("heading", { name: "Resources" }));
    go("#/");
    const notice = await waitFor(() => {
      const found = all(".dash-notice", overview()).find((el) => el.textContent?.includes("Memory 92% used"));
      if (!found) throw new Error("no notice");
      return found;
    });
    await user.click(notice);
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/resources\/resources$/));
  });

  test("one host is open; one being measured says so", async () => {
    await open("#/p/resources/resources", "variant=single&move=0");
    await waitFor(() => must(".ui-section__body", host("arch")));
    expect(within(host("arch")).queryAllByRole("button")).toHaveLength(0);
    await mock("/resources?variant=measuring");
    await waitFor(() => expect(must(".ui-section__subtitle", host("arch")).textContent?.trim()).toBe("Measuring…"));
    await waitFor(() => expect($(".nav-item__status", nav())).toBeNull());
  });

  test("with the plugin off, nothing changes", async () => {
    await open("#/");
    await waitFor(() => nav());
    await mock("/resources?on=0");
    await waitFor(() => expect(all(".sidebar .nav-item").filter((el) => el.textContent?.includes("Resources"))).toHaveLength(0));
    expect(all(".dash-strip__part", screen.getByRole("main", { name: "Overview" })).filter((el) => el.textContent?.includes("Hosts"))).toHaveLength(0);
  });
});

describe("on a phone", () => {
  test("narrow tables leave out their wide columns", async () => {
    const { user } = await open("#/p/resources/resources", undefined, 390, 844);
    await user.click(await waitFor(() => within(host("arch")).getByRole("button", { name: "arch" })));
    const agents = () => within(within(host("arch")).getByRole("region", { name: "Agents" }));
    await waitFor(() => expect(texts(agents().getAllByRole("columnheader"))).toEqual(["Agent", "CPU", "Memory"]));
    const sandboxes = all("table", host("arch")).at(-1)!;
    expect(texts(within(sandboxes).getAllByRole("columnheader"))).toEqual(["Sandbox", "State", "CPU", "Memory"]);
  });
});
