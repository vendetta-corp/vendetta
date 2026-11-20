// The extensions import the interactive helper as `install` writes it beside them,
// `./.vendetta/interactive.ts`; in this repository it is the provider SDK's one copy.
import { plugin } from "bun";
import { resolve } from "node:path";

const helper = resolve(import.meta.dir, "../crates/provider/integrations/interactive.ts");

plugin({
  name: "vendetta interactive helper",
  setup(build) {
    build.onResolve({ filter: /(^|\/)\.vendetta\/interactive(\.ts)?$/ }, () => ({ path: helper }));
  },
});
