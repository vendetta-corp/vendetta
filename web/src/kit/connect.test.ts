// Replays fixtures/kit/connect.json: which endpoint the app connects to, as the shared kit says.
import { describe, expect, it } from "vitest";
import fixture from "../../../fixtures/kit/connect.json";
import { Endpoints } from "./connect";

describe("Endpoints", () => {
  it("follows the fixture step by step", () => {
    const timers = { fallback: fixture.timers.fallback_ms, retry: fixture.timers.retry_ms };
    expect(fixture.cases.length).toBeGreaterThan(0);
    for (const c of fixture.cases) {
      let endpoints = new Endpoints(fixture.coordinator, timers);
      endpoints.workers("workers" in c ? c.workers : fixture.workers);
      c.steps.forEach((step, index) => {
        const what = `${c.name}, step ${index}`;
        const expected = (step as { expect?: unknown }).expect;
        switch (step.do) {
          case "target": {
            const target = endpoints.target(step.at);
            const want = expected as { url: string; worker: string | null; fresh: boolean };
            expect({ url: target.url, worker: target.worker?.name ?? null, fresh: target.fresh }, what).toEqual(want);
            break;
          }
          case "answered":
            endpoints.answered(step.at);
            break;
          case "failed":
            endpoints.failed(step.at);
            break;
          case "retry":
            expect(endpoints.retryDue(step.at) ?? null, what).toEqual(expected);
            break;
          case "back":
            endpoints.coordinatorAnswered();
            break;
          case "alive":
            endpoints.alive(step.at);
            break;
          case "resumed":
            endpoints.resumed(step.at);
            break;
          case "workers":
            endpoints.workers((step as { workers?: unknown }).workers);
            break;
          case "unreachable":
            expect(endpoints.workerUnreachable((step as { worker?: string | null }).worker ?? undefined), what).toBe(expected);
            break;
          case "serving":
            endpoints.serving((step as { worker?: string | null }).worker ?? undefined);
            break;
          case "note":
            expect(endpoints.unreachableNote((step as { name?: string }).name ?? ""), what).toBe(expected);
            break;
          case "coordinator":
            expect(endpoints.hasWorkers(), what).toBe(expected);
            break;
          case "direct":
            expect(endpoints.direct()?.name ?? null, what).toEqual(expected);
            break;
          case "reload": {
            const saved = endpoints.save();
            endpoints = new Endpoints(fixture.coordinator, timers);
            expect(endpoints.load(saved), what).toBe(true);
            break;
          }
          default:
            throw new Error(`${what}: unknown step ${step.do}`);
        }
      });
    }
  });
});
