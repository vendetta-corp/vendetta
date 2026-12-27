// What tests/person_sidebar_browser.mjs finds on the page in a real browser, and
// src/ui/person-sidebar.test.tsx checks in the gate: a page that renames any of it changes it here.
// Node reads this file as it is, so only types it can strip.

/** localStorage's `vendetta.NAME` values: the list by project, every project open. */
export const PREFS = { listBy: '"project"', followProjects: "false" };
/** There once the page's link is up. */
export const ONLINE = '[data-link="online"]';
export const SIDEBAR = "nav.sidebar";
export const SECTION = "section.group";
/** A section's "+", by its accessible name. */
export const ADD = /^Start an agent in /;
/** The screen "+" opens in a project of one's own, its field, and its start. */
export const SCREEN = "New agent";
export const MESSAGE = "First message";
export const START = /^Start the agent in /;

/** The sidebar as drawn. It runs inside the page: nothing from outside its own body. */
export function drawn(nav: Element) {
  const row = (a: HTMLElement) => ({ topic: decodeURIComponent(a.getAttribute("href")!.slice("#/topic/".length)), text: a.innerText.replace(/\s+/g, " ").trim() });
  const rows = (within: Element) => [...within.querySelectorAll<HTMLElement>('a[href^="#/topic/"]')];
  return {
    master: rows(nav).filter((a) => !a.closest("section.group") && !a.closest(".hit")).map(row),
    sections: [...nav.querySelectorAll("section.group")].map((s) => ({ label: s.getAttribute("aria-label"), rows: rows(s).map(row) })),
  };
}
