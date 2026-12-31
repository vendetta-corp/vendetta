// A plan's limits say how old each figure is.
import { render } from "@testing-library/react";
import { expect, test } from "vitest";
import type { UsageLimit } from "../kit/usage";
import { Limits } from "./Usage";

const NOW = 1_800_000_000_000;
const limit = (name: string, asOfMs?: number): UsageLimit => ({ name, usedPercent: 10, asOfMs });
const drawn = (limits: UsageLimit[]) => {
  const { container } = render(<Limits title="Max 20x plan" limits={limits} now={NOW} />);
  const texts = (kind: string) => [...container.querySelectorAll(kind)].map((said) => said.textContent);
  return { shared: texts(".limits__age"), lines: texts(".limits__read") };
};

test("a fresh limit says nothing, an old one its age, an undated one that it has none", () => {
  const fresh = limit("5-hour", NOW - 60_000);
  const old = limit("Weekly", NOW - 3 * 3_600_000);
  expect(drawn([fresh])).toEqual({ shared: [], lines: [] });
  expect(drawn([fresh, old, limit("Weekly")])).toEqual({ shared: [], lines: ["as of 3 hours ago", "age unknown"] });
  expect(drawn([old, old])).toEqual({ shared: [" · as of 3 hours ago"], lines: [] });
  expect(drawn([limit("5-hour"), limit("Weekly")])).toEqual({ shared: [" · age unknown"], lines: [] });
});
