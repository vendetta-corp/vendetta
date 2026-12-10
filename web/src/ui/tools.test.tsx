// The worker's MCP gateway pages (docs/dev/plugin-ui-tools.md), drawn from the samples the worker's
// own page builder writes (mock/tools.ts): Settings opens the gateway page with every server's
// state, the other workers, and who gets what; a target's row opens its tool picker in Settings'
// column with its way back; search narrows it to matching tools; a server's All switch locks its
// tools on; Add a server asks for its name, URL, and token item and sends them; a person's MCP
// tools row opens the same picker; the empty and off pages.
import { afterAll, expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

const actions = async () => JSON.parse(await mock("/mcp-gateway-actions")) as { page: string; action: string; args: Record<string, unknown>; fields?: Record<string, string> }[];
const main = (name: string) => within(screen.getByRole("main", { name }));
const ready = () => mock("/mcp-gateway?state=ready");

afterAll(() => mock("/mcp-gateway?off"));

test("Settings opens the gateway: every server's state, the other workers, and who gets what", async () => {
  const { user } = await openApp("#/settings", { before: ready });
  const row = await screen.findByTestId("settings-ui-vendetta-mcp-gateway");
  expect(row).toHaveTextContent("MCP gateway");
  await user.click(within(row).getByRole("button", { name: "Open MCP gateway" }));
  await waitFor(() => expect(location.hash).toBe("#/p/vendetta/mcp-gateway"));
  await waitFor(() => expect(main("MCP gateway").getByText("7 servers · 11 tools")).toBeInTheDocument());
  for (const [server, status] of [["github", "Ready"], ["notion", "Needs sign-in"], ["printer-cam", "Couldn't start"], ["vault", "Waiting for its token"], ["weather", "Not listed yet"], ["old-feed", "Can't be shared"]]) {
    expect(within(main("MCP gateway").getByRole("listitem", { name: server })).getByText(status, { exact: true })).toBeInTheDocument();
  }
  expect(within(main("MCP gateway").getByRole("region", { name: "Other workers" })).getByText("Offline")).toBeInTheDocument();
  expect(main("MCP gateway").getByText("7 tools · 1 skill")).toBeInTheDocument();
});

test("a target opens its picker in Settings' column with its way back; search narrows it; All locks a server's tools on", async () => {
  const { user } = await openApp("#/p/vendetta/mcp-gateway", { before: ready });
  await user.click(await waitFor(() => main("MCP gateway").getByText("Ana", { exact: true })));
  await waitFor(() => expect(location.hash).toBe("#/p/vendetta/tools-ana"));
  const picker = await screen.findByRole("main", { name: "Tools for Ana" });
  expect(picker).toHaveClass("is-settings");
  const tools = () => main("Tools for Ana");
  expect(tools().getByRole("button", { name: "Back to MCP gateway" })).toBeInTheDocument();
  await waitFor(() => expect(tools().getByText("7 of 15 tools")).toBeInTheDocument());
  await user.type(tools().getByRole("searchbox", { name: "Search tools" }), "plane");
  await waitFor(() => expect(tools().queryByText("create_issue", { exact: true })).toBeNull());
  expect(tools().getByText("plane_cycle", { exact: true })).toBeInTheDocument();
  expect(tools().queryByText("printer-cam", { exact: true })).toBeNull();
  await user.clear(tools().getByRole("searchbox", { name: "Search tools" }));
  const all = tools().getByRole("switch", { name: "All tools of homelab" });
  expect(all).not.toBeChecked();
  await user.click(all);
  await waitFor(() => expect(tools().getByRole("switch", { name: "posthog_query" })).toBeChecked());
  expect(tools().getByRole("switch", { name: "posthog_query" })).toBeDisabled();
  expect((await actions()).map((a) => [a.action, a.args.what])).toEqual([["toggle", "mcp:homelab"]]);
});

test("Add a server asks for its name, URL, and token item, and sends them", async () => {
  const { user } = await openApp("#/p/vendetta/mcp-gateway", { before: ready });
  await user.click(await waitFor(() => main("MCP gateway").getByRole("button", { name: "Add a server" })));
  const dialog = within(await screen.findByRole("dialog", { name: "Add an MCP server" }));
  await user.type(dialog.getByLabelText("Name"), "homelab2");
  await user.type(dialog.getByLabelText("URL"), "https://gateway.example/mcp");
  await user.type(dialog.getByLabelText("Token in your password manager"), "pass://Homelab/Gateway");
  await user.click(dialog.getByRole("button", { name: "Add" }));
  await screen.findByText("Added homelab2. Confirm its token in Settings → Secrets.");
  const [added] = await actions();
  expect(added.action).toBe("add_server");
  expect(added.fields).toEqual({ name: "homelab2", url: "https://gateway.example/mcp", token: "pass://Homelab/Gateway" });
});

test("a person's MCP tools row opens their picker", async () => {
  // People's screens draw from the mock's sharing world.
  const { user } = await openApp("#/people/ana", { before: async () => (await ready(), await mock("/sharing?on")) });
  await user.click(await screen.findByRole("button", { name: /^MCP tools:/ }));
  await waitFor(() => expect(location.hash).toBe("#/p/vendetta/tools-ana"));
  await screen.findByRole("main", { name: "Tools for Ana" });
});

test("with no servers, and with the plugin off, the page says so", async () => {
  await openApp("#/p/vendetta/mcp-gateway", { before: () => mock("/mcp-gateway?state=empty") });
  await waitFor(() => expect(main("MCP gateway").getByRole("heading", { name: "No MCP servers yet" })).toBeInTheDocument());
  expect(main("MCP gateway").getByRole("button", { name: "Add a server" })).toBeInTheDocument();
  await openApp("#/p/vendetta/mcp-gateway", { before: () => mock("/mcp-gateway?state=off") });
  await waitFor(() => expect(main("MCP gateway").getByRole("heading", { name: "The tools plugin is off" })).toBeInTheDocument());
});
