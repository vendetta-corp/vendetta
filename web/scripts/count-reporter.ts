// Prints how many tests this Playwright run (one shard) has, as one line scripts/e2e.ts reads and drops.
import type { Reporter, Suite } from "@playwright/test/reporter";

export default class CountReporter implements Reporter {
  onBegin(_config: unknown, suite: Suite) {
    process.stdout.write(`e2e-count: ${suite.allTests().length}\n`);
  }
  printsToStdio() {
    return false;
  }
}
