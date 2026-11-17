// The docs' small behaviours: "/" opens search, Copy on code blocks, tabs that remember
// the reader's choice, and clips that play only while in view.

function typing(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName))
  );
}

document.addEventListener("keydown", (event) => {
  if (event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey || typing(event.target)) return;
  const open = document.querySelector<HTMLButtonElement>("site-search button[data-open-modal]");
  if (!open || open.disabled) return;
  event.preventDefault();
  open.click();
});

document.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>(".vt-copy");
  if (!button) return;
  const text = button.dataset.copy ?? button.closest(".vt-code")?.querySelector("pre")?.textContent ?? "";
  navigator.clipboard?.writeText(text.replace(/\n$/, "")).then(() => {
    button.textContent = "Copied";
    window.setTimeout(() => (button.textContent = "Copy"), 2000);
  });
});

// Tabs: one choice per label, kept across pages ("macOS" stays chosen everywhere).
const TAB_KEY = "vt-tab";

function chosenTabs(): string[] {
  try {
    return JSON.parse(localStorage.getItem(TAB_KEY) ?? "[]");
  } catch {
    return [];
  }
}

function selectTab(group: HTMLElement, label: string): boolean {
  const tabs = [...group.querySelectorAll<HTMLButtonElement>(":scope > .vt-tablist > [role=tab]")];
  const index = tabs.findIndex((tab) => tab.textContent === label);
  if (index < 0) return false;
  tabs.forEach((tab, at) => {
    tab.setAttribute("aria-selected", String(at === index));
    tab.tabIndex = at === index ? 0 : -1;
  });
  group.querySelectorAll<HTMLElement>(":scope > .vt-tabpanel").forEach((panel, at) => {
    panel.hidden = at !== index;
  });
  return true;
}

function chooseTab(label: string) {
  document.querySelectorAll<HTMLElement>("[data-vt-tabs]").forEach((group) => selectTab(group, label));
  try {
    localStorage.setItem(TAB_KEY, JSON.stringify([label, ...chosenTabs().filter((l) => l !== label)].slice(0, 12)));
  } catch {
    // Storage is off; the choice lasts for this page.
  }
}

for (const group of document.querySelectorAll<HTMLElement>("[data-vt-tabs]")) {
  for (const label of chosenTabs()) if (selectTab(group, label)) break;
  const list = group.querySelector<HTMLElement>(":scope > .vt-tablist");
  list?.addEventListener("click", (event) => {
    const tab = (event.target as HTMLElement).closest<HTMLElement>("[role=tab]");
    if (tab?.textContent) chooseTab(tab.textContent);
  });
  list?.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") return;
    const tabs = [...list.querySelectorAll<HTMLElement>("[role=tab]")];
    const at = tabs.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    const next = tabs[(at + (event.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length]!;
    next.focus();
    if (next.textContent) chooseTab(next.textContent);
  });
}

// Clips loop while in view. With reduced motion they wait for the reader's Play.
const clips = document.querySelectorAll<HTMLVideoElement>("video[data-vt-clip]");
if (clips.length > 0) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
    clips.forEach((clip) => (clip.controls = true));
  } else {
    const watcher = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const clip = entry.target as HTMLVideoElement;
          if (entry.isIntersecting) clip.play().catch(() => (clip.controls = true));
          else clip.pause();
        }
      },
      { threshold: 0.4 },
    );
    clips.forEach((clip) => watcher.observe(clip));
  }
}
