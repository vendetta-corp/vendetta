import { expect, test } from "vitest";
import { kitVersion } from "./rust";

test("the Rust kit loads", () => {
  expect(kitVersion()).toMatch(/^\d+\.\d+\.\d+$/);
});
