import { expect } from "@playwright/test";
import { MOCK } from "./helpers";

/** A page the agent sends to a chat, as a reply carrying it. */
export async function postPage(html: string, topic = "t4", name = "2026-10-31-test-page.html") {
  const response = await fetch(`${MOCK}/page?topic=${topic}&name=${name}`, { method: "POST", body: html });
  expect(response.ok).toBe(true);
}
