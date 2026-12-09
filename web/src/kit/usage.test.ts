import { beforeEach, describe, expect, it } from "vitest";
import { setKnownHarnesses } from "./harnesses";
import { contextLine, dollars, fill, limitLabel, modelProvider, parseAgentInfo, percentOf, planName, providerName, readTime, recordedAgo, resetsIn, shortLimit, tokens, whole } from "./usage";

const harness = (id: string, name: string) => ({ id, name, capabilities: [], efforts: [], launchable: true, running: true });

beforeEach(() => setKnownHarnesses([harness("claude", "Claude"), harness("codex", "Codex"), harness("omp", "OMP"), harness("opencode", "OpenCode"), harness("agy", "Antigravity")]));

const minute = 60_000;

describe("usage formatting", () => {
  it("shortens token counts without rounding up", () => {
    expect(tokens(0)).toBe("0");
    expect(tokens(340)).toBe("340");
    expect(tokens(999)).toBe("999");
    expect(tokens(1000)).toBe("1k");
    expect(tokens(4_560)).toBe("4.5k");
    expect(tokens(12_000)).toBe("12k");
    expect(tokens(12_345)).toBe("12.3k");
    expect(tokens(713_695)).toBe("713k");
    expect(tokens(999_999)).toBe("999k");
    expect(tokens(1_000_000)).toBe("1M");
    expect(tokens(2_300_000)).toBe("2.3M");
    expect(tokens(4_560_000)).toBe("4.5M");
    expect(tokens(51_000_000)).toBe("51M");
    expect(tokens(340_000_000)).toBe("340M");
    expect(tokens(1_200_000_000)).toBe("1.2B");
  });

  it("colors a gauge by how full it is", () => {
    expect(percentOf(713_695, 1_000_000)).toBe(71);
    expect(percentOf(5, 0)).toBe(0);
    expect(fill(0)).toBe("low");
    expect(fill(59)).toBe("low");
    expect(fill(60)).toBe("mid");
    expect(fill(84)).toBe("mid");
    expect(fill(85)).toBe("high");
    expect(fill(100)).toBe("high");
  });

  it("describes the context by what is known of it", () => {
    expect(contextLine({ used: 713_695, window: 1_000_000 })).toBe("713k of 1M tokens · 71%");
    expect(contextLine({ used: 713_695 })).toBe("713k tokens in context");
    expect(contextLine(undefined)).toBe("Not recorded");
  });

  it("counts down to a limit's reset", () => {
    const now = 1_000_000_000_000;
    expect(resetsIn(now + (2 * 60 + 14) * minute + 30_000, now)).toBe("resets in 2h 14m");
    expect(resetsIn(now + 2 * 60 * minute, now)).toBe("resets in 2h");
    expect(resetsIn(now + 14 * minute, now)).toBe("resets in 14m");
    expect(resetsIn(now + 20_000, now)).toBe("resets now");
    expect(resetsIn(now + (3 * 24 + 4) * 60 * minute, now)).toBe("resets in 3d 4h");
    expect(resetsIn(now + 2 * 24 * 60 * minute, now)).toBe("resets in 2d");
    expect(resetsIn(now, now)).toBe("resets now");
    expect(resetsIn(now - minute, now)).toBe("resets now");
  });

  it("says how long ago a record was written", () => {
    const now = 1_000_000_000_000;
    expect(recordedAgo(now - 20_000, now)).toBe("just now");
    expect(recordedAgo(now + 5_000, now)).toBe("just now");
    expect(recordedAgo(now - 5 * minute, now)).toBe("5 min ago");
    expect(recordedAgo(now - 60 * minute, now)).toBe("1 hour ago");
    expect(recordedAgo(now - 3 * 60 * minute, now)).toBe("3 hours ago");
    expect(recordedAgo(now - 24 * 60 * minute, now)).toBe("1 day ago");
    expect(recordedAgo(now - 3 * 24 * 60 * minute, now)).toBe("3 days ago");
  });

  it("says when figures were read, to the second", () => {
    expect(readTime(Date.UTC(2026, 10, 1, 14, 32, 5), "UTC")).toBe("14:32:05");
    expect(readTime(Date.UTC(2026, 10, 1, 9, 4, 0), "UTC")).toBe("09:04:00");
  });

  it("names plans, providers, limits, and amounts", () => {
    expect(planName("max 20x")).toBe("Max 20x");
    expect(planName("pro")).toBe("Pro");
    expect(planName("team plus")).toBe("Team Plus");
    expect(providerName("claude")).toBe("Claude");
    expect(providerName("codex")).toBe("Codex");
    expect(providerName("omp")).toBe("OMP");
    expect(providerName("opencode")).toBe("OpenCode");
    expect(providerName("agy")).toBe("Antigravity");
    // An id no harness has shows as itself.
    expect(providerName("acme")).toBe("acme");
    expect(limitLabel({ name: "Weekly", scope: "Opus", usedPercent: 61 })).toBe("Weekly · Opus");
    expect(limitLabel({ name: "5-hour", usedPercent: 5 })).toBe("5-hour");
    // The dashboard's usage names them by their window.
    expect(shortLimit({ name: "5-hour", usedPercent: 5, windowMinutes: 300 })).toBe("5h");
    expect(shortLimit({ name: "Weekly", usedPercent: 61, windowMinutes: 10_080 })).toBe("wk");
    expect(shortLimit({ name: "Daily", usedPercent: 1, windowMinutes: 1440 })).toBe("day");
    expect(shortLimit({ name: "Burst", usedPercent: 1, windowMinutes: 15 })).toBe("15m");
    expect(shortLimit({ name: "Monthly", usedPercent: 1, windowMinutes: 43_200 })).toBe("30d");
    expect(shortLimit({ name: "Credits", usedPercent: 1 })).toBe("Credits");
    expect(dollars(1.23)).toBe("$1.23");
    expect(dollars(1234.5)).toBe("$1,234.50");
    expect(dollars(0.001)).toBe("<$0.01");
    expect(dollars(0)).toBe("$0.00");
    expect(whole(3848)).toBe("3,848");
  });
});

describe("usage parsing", () => {
  it("reads a full reply", () => {
    const info = parseAgentInfo({
      provider: "claude",
      supported: true,
      as_of_ms: 1793316000000,
      id: null,
      conversation_key: "k",
      model: { id: "claude-opus-5-5", name: "Opus 5.5", provider: null, effort: "xhigh", detail: "thinking summarized" },
      context: { used: 713695, window: 1000000 },
      session: { input: 12000, output: 340000, cache_read: 51000000, cache_write: 900000, reasoning: 120000, cost_usd: null, responses: 3848 },
      limits: [
        { name: "5-hour", scope: null, used_percent: 5.0, window_minutes: 300, resets_at_ms: 1793320000000, as_of_ms: 1793315000000 },
        { name: "Weekly", scope: "Opus", used_percent: 61.0, window_minutes: 10080, resets_at_ms: null, as_of_ms: null },
        { name: "", used_percent: 3 },
        { name: "Broken", used_percent: "lots" },
      ],
      plan: "max 20x",
      credits: { has_credits: true, unlimited: false, balance: "12.40" },
    });
    expect(info).toEqual({
      provider: "claude",
      supported: true,
      asOfMs: 1793316000000,
      model: { id: "claude-opus-5-5", name: "Opus 5.5", provider: undefined, effort: "xhigh", detail: "thinking summarized" },
      context: { used: 713695, window: 1000000 },
      session: { input: 12000, output: 340000, cacheRead: 51000000, cacheWrite: 900000, reasoning: 120000, costUsd: undefined, responses: 3848 },
      limits: [
        { name: "5-hour", scope: undefined, usedPercent: 5, windowMinutes: 300, resetsAtMs: 1793320000000, asOfMs: 1793315000000 },
        { name: "Weekly", scope: "Opus", usedPercent: 61, windowMinutes: 10080, resetsAtMs: undefined, asOfMs: undefined },
      ],
      plan: "max 20x",
      credits: { balance: "12.40", unlimited: false },
    });
    expect(modelProvider(info!)).toBe("Claude");
  });

  it("reads what each provider leaves out", () => {
    const omp = parseAgentInfo({
      provider: "omp",
      supported: true,
      as_of_ms: null,
      model: { id: "claude-sonnet-5", name: "Sonnet 5", provider: "anthropic", effort: null, detail: null },
      context: { used: 48210, window: null },
      session: { input: 1, output: 2, cache_read: 0, cache_write: 0, reasoning: null, cost_usd: 1.23, responses: 4 },
      limits: [],
      plan: null,
      credits: null,
    })!;
    expect(omp.asOfMs).toBeUndefined();
    expect(omp.context).toEqual({ used: 48210, window: undefined });
    expect(omp.session?.costUsd).toBe(1.23);
    expect(omp.session?.reasoning).toBeUndefined();
    expect(omp.credits).toBeUndefined();
    // Without the vendor's name, the harness whose usage it is.
    expect(modelProvider(omp)).toBe("OMP");
    const served = parseAgentInfo({
      provider: "omp",
      model: { id: "claude-sonnet-5", name: "Sonnet 5", provider: "anthropic", provider_name: "Claude" },
    })!;
    // The model's vendor as the harness names it.
    expect(modelProvider(served)).toBe("Claude");

    const unlimited = parseAgentInfo({ provider: "codex", supported: true, limits: [], credits: { unlimited: true, balance: null } })!;
    expect(unlimited.credits).toEqual({ balance: undefined, unlimited: true });
    expect(unlimited.model).toBeUndefined();
    expect(unlimited.session).toBeUndefined();

    expect(parseAgentInfo({ provider: "opencode", supported: false })).toEqual({
      provider: "opencode",
      supported: false,
      asOfMs: undefined,
      model: undefined,
      context: undefined,
      session: undefined,
      limits: [],
      plan: undefined,
      credits: undefined,
    });
    expect(parseAgentInfo({ supported: true })).toBeUndefined();
    expect(parseAgentInfo(null)).toBeUndefined();
  });
});

const live = import.meta.glob("../../../fixtures/kit/live.json", { eager: true, import: "default" });

describe("the status Live Activity's usage", () => {
  // The lock screen reads what the Overview's strip shows: its window labels
  // and its rounded percent, the rest left.
  it("labels and rounds each listed window as the strip does", () => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const cases = (live["../../../fixtures/kit/live.json"] as any).usage as any[];
    expect(cases.length).toBeGreaterThan(0);
    for (const c of cases) {
      const info = parseAgentInfo({ provider: c.provider.toLowerCase(), limits: c.limits });
      for (const usage of c.usage) {
        const shown = info!.limits.filter((l) => shortLimit(l) === usage.window && 100 - Math.round(l.usedPercent) === usage.left);
        expect(shown.length, c.name).toBeGreaterThan(0);
        expect(providerName(info!.provider), c.name).toBe(usage.name);
      }
    }
  });
});
