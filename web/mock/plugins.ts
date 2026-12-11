// The worker's Settings → Plugins page on a joined worker, as
// src/plugins/install/page.rs builds it (fixtures/plugins-page.json, written by its
// `the_apps_fixture_is_current` test): the fleet's installs ("For all your workers"),
// what this worker's config turns on (Waiting for you, Failed with Retry), and
// installed plugins whose switch says where its value comes from. Actions are
// recorded and answered with a notice, but for the fleet's Install, which a
// worker's own page refuses as the worker does.
//   /plugins/on             list it in Settings (off by default, as other
//                           specs count Settings' rows)
//   /plugins-actions        the page actions taken, in order
//   /plugins/reset          off, and the actions forgotten
import fixture from "./fixtures/plugins-page.json";

type J = any;

const actions: { action: string; args: J; fields: J }[] = [];
let shown = false;

export const pluginsContributions = (): J[] => (shown ? [pluginsContribution()] : []);

const pluginsContribution = (): J => ({
  plugin: "vendetta",
  id: "plugins",
  slot: "settings",
  label: "Plugins",
  icon: { symbol: "box" },
  order: 30,
  modes: ["advanced"],
  on: { page: "plugins" },
});

export function pluginsPage(): J {
  return { title: fixture.title, root: fixture.root, nodes: fixture.nodes };
}

export function pluginsAct(action: string, args: J, context: J): J {
  actions.push({ action, args, fields: context?.fields ?? {} });
  if (action === "fleet_install") return { ok: false, message: "Confirm it in the app paired with your coordinator." };
  return { ok: true, notice: `Done: ${action}` };
}

export function pluginsRoute(url: URL): Response | undefined {
  if (url.pathname === "/plugins-actions") return Response.json(actions);
  if (url.pathname === "/plugins/on") {
    shown = true;
    return new Response("ok");
  }
  if (url.pathname === "/plugins/reset") {
    shown = false;
    actions.length = 0;
    return new Response("ok");
  }
  return undefined;
}
