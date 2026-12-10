// Providers as plugins publish them, against the mock's made-up ones
// (mock/providers.ts): Settings → Connections draws each `connections` page's
// `provider` node and walks each flow from data alone, New project lists a
// `new_project` source's items. Cancelling a device code and the secret flow stay in
// e2e/providers.spec.ts for now.
import { describe, expect, test } from "vitest";
import { all, go, mock, openApp, poll, screen, sentFrames, waitFor, within } from "../test/app";

/** Opens the app after the mock paths in `setup`, in Simple when asked. */
const open = (route = "#/settings", setup: string[] = [], simple = false) =>
  openApp(route, { prefs: { simple: String(simple) }, before: async () => { for (const path of setup) await mock(path); } });

const connectionsEl = () => screen.getByRole("region", { name: "Connections" });
const connections = () => within(connectionsEl());
const providerEl = (name: string) => connections().getByRole("group", { name });
const provider = (name: string) => within(providerEl(name));
const dialogEl = () => all("dialog[open]").at(-1)!;
const dialog = () => within(dialogEl());

describe("connections", () => {
  test("each provider shows from its data: icon, name, status, its buttons, and an unknown flow's message", async () => {
    const { user } = await open();
    await waitFor(() => expect(provider("Acme Code").getByText(/Not connected/)).toBeInTheDocument());
    expect(provider("Acme Code").getByText(/Your Acme Code account, for your projects/)).toBeInTheDocument();
    // A status no client knows: its detail; its own image for an icon.
    await waitFor(() => expect(provider("Lab").getByText(/Asleep until Monday/)).toBeInTheDocument());
    expect(providerEl("Lab").querySelectorAll("img.provider-glyph")).toHaveLength(1);
    // A flow kind no client knows: said so, with Cancel; an unknown action has no button.
    await waitFor(() => expect(provider("Weather").getByText("Update the app to connect this")).toBeInTheDocument());
    expect(provider("Weather").getAllByRole("button").map((el) => el.textContent?.trim())).toEqual(["Cancel"]);
    await user.click(provider("Weather").getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(provider("Weather").getByText(/Not connected/)).toBeInTheDocument());
    expect(provider("Weather").getByRole("button", { name: "Connect" })).toBeInTheDocument();
  });

  test("a device code: the code with Copy and the page to open, then the event connects it, and Disconnect", async () => {
    const { user } = await open();
    await user.click(await waitFor(() => provider("Acme Code").getByRole("button", { name: "Connect" })));
    await waitFor(() => expect(provider("Acme Code").getByText("WDJB-MJHT")).toBeInTheDocument());
    const link = provider("Acme Code").getByRole("link", { name: "Open code.acme.test" });
    expect(link).toHaveAttribute("href", "https://code.acme.test/login/device");
    expect(link).toHaveAttribute("target", "_blank");
    expect(provider("Acme Code").getByText(/Enter this code at code\.acme\.test:/)).toBeInTheDocument();
    expect(provider("Acme Code").getByLabelText("Time left").textContent).toMatch(/^Expires in 1[45] min$/);
    await user.click(provider("Acme Code").getByRole("button", { name: "Copy code" }));
    await poll(() => navigator.clipboard.readText(), (text) => expect(text).toBe("WDJB-MJHT"));
    // Nothing polls: the person entering the code reaches the page as an event.
    await mock("/providers/authorize?id=acme");
    await waitFor(() => expect(provider("Acme Code").getByText(/Connected as wile-e · Expires in 8 hours/)).toBeInTheDocument());
    expect(provider("Acme Code").queryByText("WDJB-MJHT")).toBeNull();
    await user.click(provider("Acme Code").getByRole("button", { name: "Disconnect" }));
    const ask = () => within(document.querySelector<HTMLElement>(".dialog--confirm")!);
    await waitFor(() => expect(ask().getByRole("heading", { name: "Disconnect Acme Code?" })).toBeInTheDocument());
    expect(ask().getByText(/Vendetta forgets this connection\. Projects that use it stop reaching it until you connect again\./)).toBeInTheDocument();
    await user.click(ask().getByRole("button", { name: "Disconnect" }));
    await waitFor(() => expect(provider("Acme Code").getByText(/Not connected · Acme Code keeps its grant until you revoke it there/)).toBeInTheDocument());
    expect(provider("Acme Code").getByRole("button", { name: "Connect" })).toBeInTheDocument();
  });

  test("a person's own connections only: what the admin gives is on People, not here", async () => {
    await open();
    await waitFor(() => expect(all(".provider > .setting:first-child strong", connectionsEl()).map((el) => el.textContent)).toEqual(["Acme Code", "Vault", "Weather", "Lab"]));
    expect(connections().queryByRole("heading", { name: "From the admin" })).toBeNull();
  });

  test("each connection's page is open while Connections shows, and closed when it goes", async () => {
    const sent = sentFrames(["ui_open", "ui_close"]);
    await open();
    await waitFor(() => expect(providerEl("Lab")).toBeInTheDocument());
    const pages = (type: string) => sent.filter((f) => f.type === type).map((f) => `${f.plugin}/${f.page}`);
    expect(pages("ui_open")).toEqual(expect.arrayContaining(["acme/acme", "vault/vault", "weather/weather", "lab/lab"]));
    expect(pages("ui_close")).toEqual([]);
    go("#/people");
    await poll(() => pages("ui_close").sort(), (closed) => expect(closed).toEqual(["acme/acme", "lab/lab", "vault/vault", "weather/weather"]));
  });

  test("Simple shows Connections too, without descriptions", async () => {
    await open("#/settings", [], true);
    await waitFor(() => expect(provider("Acme Code").getByRole("button", { name: "Connect" })).toBeInTheDocument());
    expect(connections().queryByText(/Your Acme Code account, for your projects/)).toBeNull();
  });

  test("with nothing to connect, Connections says so", async () => {
    await open("#/settings", ["/providers/none"]);
    await waitFor(() => expect(connections().getByText(/Nothing to connect here yet\./)).toBeInTheDocument());
    expect(connectionsEl().querySelectorAll(".provider")).toHaveLength(0);
    await mock("/providers/none?off");
    await waitFor(() => expect(providerEl("Acme Code")).toBeInTheDocument());
  });

});

describe("project sources", () => {
  for (const simple of [false, true]) {
    test(`New project lists a connected provider's items and clones the picked one (${simple ? "Simple" : "Advanced"})`, async () => {
      const sent = sentFrames(["projects", "ui_action"]);
      const { user } = await open("#/", ["/sharing?on", "/providers/authorize?id=acme"], simple);
      await user.click(within(document.querySelector<HTMLElement>(".sidebar")!).getAllByRole("button", { name: "More" })[0]);
      await user.click(await screen.findByRole("menuitem", { name: "New project" }));
      if (simple) await user.click(await waitFor(() => dialog().getByRole("button", { name: "Copy from Acme Code" })));
      else await user.click(await waitFor(() => dialog().getByRole("radio", { name: "Copy from Acme Code" })));
      const items = () => within(dialog().getByRole("list", { name: "Copy from Acme Code" }));
      await waitFor(() => expect(items().getAllByRole("button")).toHaveLength(4));
      expect(within(items().getByRole("button", { name: /acme\/rockets/ })).getByText("Private")).toBeInTheDocument();
      await user.type(dialog().getByRole("textbox", { name: "Search" }), "wile");
      await waitFor(() => expect(items().getAllByRole("button")).toHaveLength(2));
      await user.clear(dialog().getByRole("textbox", { name: "Search" }));
      await waitFor(() => expect(items().getAllByRole("button")).toHaveLength(4));
      await user.click(items().getByRole("button", { name: /acme\/rockets/ }));
      await waitFor(() => expect(items().getByRole("button", { name: /acme\/rockets/ })).toHaveAttribute("aria-pressed", "true"));
      await waitFor(() => expect(dialog().getByText(/Makes ~\/projects\/rockets/)).toBeInTheDocument());
      await user.click(dialog().getByRole("button", { name: "Create" }));
      await waitFor(() => expect(dialogEl().querySelector(".job")).not.toBeNull());
      const create = sent.find((f) => f.type === "projects" && f.action === "create");
      expect(create?.args).toEqual({ from: { clone: "https://code.acme.test/acme/rockets.git" } });
      const searched = sent.filter((f) => f.type === "ui_action");
      expect(searched.map((f) => f.context?.query)).toContain("wile");
      expect(searched.every((f) => f.plugin === "acme" && f.node === "acme-source" && f.page === undefined && f.item === undefined)).toBe(true);
    });
  }

  test("no new_project contribution, no source", async () => {
    const { user } = await open("#/", ["/sharing?on"]);
    await user.click(within(document.querySelector<HTMLElement>(".sidebar")!).getAllByRole("button", { name: "More" })[0]);
    await user.click(await screen.findByRole("menuitem", { name: "New project" }));
    await waitFor(() => expect(dialog().getByRole("radio", { name: "Clone URL" })).toBeInTheDocument());
    expect(dialog().queryByText(/Copy from Acme Code/)).toBeNull();
  });
});
