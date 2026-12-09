// The worker's Settings → Workflows page, as src/workflows/page.rs builds it
// (fixtures/workflows-page.json, written by its `the_apps_fixture_is_current`
// test). Actions are recorded with their fields, and answered with a notice.
//   /workflows/on             list it in Settings (off by default, as other
//                             specs count Settings' rows)
//   /workflows-actions        the page actions taken, in order
//   /workflows/reset          off, and the actions forgotten
import fixture from "./fixtures/workflows-page.json";

type J = any;

const actions: { action: string; args: J; fields: J }[] = [];
let shown = false;

export const workflowsContributions = (): J[] => (shown ? [workflowsContribution()] : []);

const workflowsContribution = (): J => ({
  plugin: "vendetta",
  id: "workflows",
  slot: "settings",
  label: "Workflows",
  icon: { symbol: "list" },
  order: 31,
  on: { page: "workflows" },
});

export function workflowsPage(): J {
  return { title: fixture.title, root: fixture.root, nodes: fixture.nodes };
}

export function workflowsAct(action: string, args: J, context: J): J {
  actions.push({ action, args, fields: context?.fields ?? {} });
  return { ok: true, notice: `Done: ${action}` };
}

export function workflowsRoute(url: URL): Response | undefined {
  if (url.pathname === "/workflows-actions") return Response.json(actions);
  if (url.pathname === "/workflows/on") {
    shown = true;
    return new Response("ok");
  }
  if (url.pathname === "/workflows/reset") {
    shown = false;
    actions.length = 0;
    return new Response("ok");
  }
  return undefined;
}
