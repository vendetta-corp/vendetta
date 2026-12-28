// The extensions import the interactive helper as `install` writes it beside them,
// `./.vendetta/interactive.ts`; in this repository it is the harness SDK's one copy.
// OpenCode gives its terminal's plugins `solid-js`: here, fixtures/solid.ts.
import { plugin } from "bun";
import { resolve } from "node:path";
import * as solid from "./fixtures/solid";

const helper = resolve(import.meta.dir, "../crates/harness/integrations/interactive.ts");

plugin({
  name: "vendetta interactive helper",
  setup(build) {
    build.onResolve({ filter: /^\.\/interactive\.ts$|(^|\/)\.vendetta\/interactive(\.ts)?$/ }, () => ({ path: helper }));
    build.module("solid-js", () => ({ exports: solid, loader: "object" }));
  },
});
