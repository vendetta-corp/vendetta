// Web Push: the Settings toggle, the subscription the server is told of on
// each connection, and the service worker showing pushes and opening chats.
// The browser's push service is a stand-in: no push leaves the sandbox.
import { type BrowserContext, type Page, type Worker, expect } from "@playwright/test";
import { online, test } from "./helpers";

/** What these tests use of the service worker's global scope (the WebWorker lib's, which the DOM lib leaves out). */
interface WorkerScope extends EventTarget {
  registration: ServiceWorkerRegistration;
  clients: { matchAll(options?: ClientQueryOptions): Promise<object[]> };
  PushEvent: new (type: string, init: { data: string }) => Event;
  NotificationEvent: new (type: string, init: { notification: Notification }) => Event;
}

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** PushManager over a stand-in subscription, as a browser with a push service gives it. */
function standInPushService() {
  const w = window as unknown as { __subscribes: number };
  const stored = () => {
    const raw = sessionStorage.getItem("standInSubscription");
    if (!raw) return null;
    const { key } = JSON.parse(raw) as { key: number[] };
    return {
      endpoint: "https://push.example/send/e2e",
      options: { applicationServerKey: new Uint8Array(key).buffer, userVisibleOnly: true },
      toJSON: () => ({ endpoint: "https://push.example/send/e2e", expirationTime: null, keys: { p256dh: "BStandIn", auth: "standin" } }),
      unsubscribe: async () => {
        sessionStorage.removeItem("standInSubscription");
        return true;
      },
    };
  };
  w.__subscribes = 0;
  PushManager.prototype.getSubscription = async () => stored() as unknown as PushSubscription;
  PushManager.prototype.subscribe = async (options?: PushSubscriptionOptionsInit) => {
    w.__subscribes += 1;
    const key = Array.from(new Uint8Array(options!.applicationServerKey as ArrayBuffer));
    sessionStorage.setItem("standInSubscription", JSON.stringify({ key }));
    return stored() as unknown as PushSubscription;
  };
}

async function open(page: Page, context: BrowserContext, route: string) {
  await fetch(`${MOCK}/reset`);
  await context.grantPermissions(["notifications"]);
  await context.addInitScript(standInPushService);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const frames = async () => (await (await fetch(`${MOCK}/web-push`)).json()) as Record<string, any>[];
const features = async () => (await (await fetch(`${MOCK}/features`)).json()) as Record<string, any>;

test("notifications subscribe with the server's key and again on each connection", async ({ page, context }) => {
  await open(page, context, "#/settings");
  const toggle = page.getByRole("switch", { name: "Notifications" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(page.getByText("while you are elsewhere")).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(page.getByText("reach this browser with no tab open")).toBeVisible();
  const key = (await features()).web_push_key;
  await expect.poll(frames).toEqual([
    {
      type: "web_push_subscribe",
      key,
      subscription: { endpoint: "https://push.example/send/e2e", expirationTime: null, keys: { p256dh: "BStandIn", auth: "standin" } },
    },
  ]);
  // A reconnection names the same subscription again, without making another.
  await page.reload();
  await online(page);
  await expect.poll(async () => (await frames()).length).toBe(2);
  expect(await page.evaluate(() => (window as unknown as { __subscribes: number }).__subscribes)).toBe(0);
  await expect(page.getByRole("switch", { name: "Notifications" })).toHaveAttribute("aria-checked", "true");

  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).at(-1)?.type).toBe("web_push_unsubscribe");
  expect(await page.evaluate(() => sessionStorage.getItem("standInSubscription"))).toBeNull();
});

/** The worker sees every tab as out of front, as when the browser is behind another app. */
async function inBackground(worker: Worker) {
  await worker.evaluate(() => {
    const clients = (self as unknown as WorkerScope).clients;
    const matchAll = clients.matchAll.bind(clients);
    clients.matchAll = (async (options?: ClientQueryOptions) =>
      (await matchAll(options)).map(
        (client) =>
          new Proxy(client, {
            get: (target, key) => {
              if (key === "focused") return false;
              const value = Reflect.get(target, key, target);
              return typeof value === "function" ? value.bind(target) : value;
            },
          }),
      )) as typeof clients.matchAll;
  });
}

test("the service worker shows a push and its click opens the chat", async ({ page, context }) => {
  await open(page, context, "#/settings");
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).length).toBe(1);
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  // A tab in front shows it in the page: the browser shows nothing.
  const inFront = await worker.evaluate(async () => {
    const sw = self as unknown as WorkerScope;
    const data = JSON.stringify({ title: "Build", body: "Done.", topic: "t1", message: "100", question: false, alert: null, badge: 2 });
    sw.dispatchEvent(new sw.PushEvent("push", { data }));
    // sleep-ok: a window in which no notification may be shown.
    await new Promise((resolve) => setTimeout(resolve, 500));
    return (await sw.registration.getNotifications()).length;
  });
  expect(inFront).toBe(0);
  await inBackground(worker);
  const shown = await worker.evaluate(async () => {
    const sw = self as unknown as WorkerScope;
    const data = JSON.stringify({ title: "Build", body: "Done.", topic: "t1", message: "101", question: false, alert: null, badge: 2 });
    sw.dispatchEvent(new sw.PushEvent("push", { data }));
    for (let i = 0; i < 50; i++) {
      const notifications = await sw.registration.getNotifications();
      if (notifications.length) return notifications.map((n) => ({ title: n.title, body: n.body, tag: n.tag, data: n.data }));
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    return [];
  });
  expect(shown).toEqual([{ title: "Build", body: "Done.", tag: "vendetta-t1", data: { topic: "t1", fleetKey: null, message: "101" } }]);
  // A reply is silent; one its agent flagged rings, as a push that does not say.
  const silent = (rings?: boolean) =>
    worker.evaluate(async (rings) => {
      const sw = self as unknown as WorkerScope;
      const message = String(rings);
      sw.dispatchEvent(new sw.PushEvent("push", { data: JSON.stringify({ title: "Build", body: "Done.", topic: "t1", message, rings }) }));
      for (let i = 0; i < 50; i++) {
        const found = (await sw.registration.getNotifications()).find((n) => n.data.message === message);
        if (found) return found.silent;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      return undefined;
    }, rings);
  expect(await silent(false)).toBe(true);
  expect(await silent(true)).toBe(false);
  expect(await silent()).toBe(false);

  await worker.evaluate(async () => {
    const sw = self as unknown as WorkerScope;
    const [notification] = await sw.registration.getNotifications();
    sw.dispatchEvent(new sw.NotificationEvent("notificationclick", { notification }));
  });
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect(page.getByRole("main", { name: "Settings" })).toBeHidden();
});

test("an alert push's click opens the agent's chat, and a root-chat alert's the root chat", async ({ page, context }) => {
  await open(page, context, "#/settings");
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).length).toBe(1);
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  await inBackground(worker);
  // The server's pushes: an agent's alert titled as its chat, a root-chat alert as its source.
  const click = (notice: Record<string, unknown>) =>
    worker.evaluate(async (notice) => {
      const sw = self as unknown as WorkerScope;
      for (const old of await sw.registration.getNotifications()) old.close();
      sw.dispatchEvent(new sw.PushEvent("push", { data: JSON.stringify(notice) }));
      for (let i = 0; i < 50; i++) {
        const [notification] = await sw.registration.getNotifications();
        if (notification) {
          const shown = { title: notification.title, data: notification.data, interaction: notification.requireInteraction };
          sw.dispatchEvent(new sw.NotificationEvent("notificationclick", { notification }));
          return shown;
        }
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      return undefined;
    }, notice);
  expect(await click({ title: "Training coach", body: "Next set", topic: "t7", message: "201", question: false, alert: "alarm" })).toEqual({ title: "Training coach", data: { topic: "t7", fleetKey: null, message: "201" }, interaction: true });
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(page.getByRole("main", { name: "Settings" })).toBeHidden();
  expect(await click({ title: "bambu-watch-p1p", body: "P1P: the print finished.", topic: null, message: "202", question: false, alert: "bell" })).toEqual({ title: "bambu-watch-p1p", data: { topic: null, fleetKey: null, message: "202" }, interaction: false });
  await expect(page).toHaveURL(/#\/notices\/202$/);
});

test("a tab left untouched in front shows nothing, so the worker does", async ({ page, context }) => {
  await page.clock.install();
  await open(page, context, "#/settings");
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).length).toBe(1);
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  // Two minutes pass with no key or pointer.
  await page.clock.fastForward("02:01");
  await worker.evaluate(() => {
    const sw = self as unknown as WorkerScope;
    sw.dispatchEvent(new sw.PushEvent("push", { data: JSON.stringify({ title: "Build", body: "Done.", topic: "t1", message: "400" }) }));
  });
  await worker.evaluate("turn");
  expect(await worker.evaluate(async () => (await (self as unknown as WorkerScope).registration.getNotifications()).length)).toBe(1);
});

/** Shows `notice` as the worker would, then clicks it. */
async function showAndClick(worker: Worker, notice: Record<string, unknown>) {
  await worker.evaluate(async (notice) => {
    const sw = self as unknown as WorkerScope;
    for (const old of await sw.registration.getNotifications()) old.close();
    sw.dispatchEvent(new sw.PushEvent("push", { data: JSON.stringify(notice) }));
    for (let i = 0; i < 50; i++) {
      const [notification] = await sw.registration.getNotifications();
      if (notification) return sw.dispatchEvent(new sw.NotificationEvent("notificationclick", { notification }));
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  }, notice);
}

test("a push from another endpoint of the fleet opens its chat by its fleet key, with the page open or not", async ({ page, context }) => {
  await fetch(`${MOCK}/reset`);
  // Paired with worker desk, which numbers its chats `w…`; the coordinator pushes with its own ids.
  await fetch(`${MOCK}/fleet?renumber`);
  await context.grantPermissions(["notifications"]);
  await context.addInitScript(standInPushService);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1?worker=desk`, token: "mock-token" }])));
  await page.goto("/#/settings");
  await page.reload();
  await online(page);
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).length).toBe(1);
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  await inBackground(worker);
  const notice = { title: "Release notes", body: "Done.", topic: "t1", fleet_key: "fleet-t1", message: "300", question: false, alert: null, badge: 1 };
  await showAndClick(worker, notice);
  await expect(page).toHaveURL(/#\/topic\/wt1$/);
  await expect(page.getByRole("main", { name: "Settings" })).toBeHidden();

  // No tab open: the click opens the page at the push's route (a synthetic click may not open
  // a window, so the test opens it), which opens the chat once its snapshot lists it.
  const route = await worker.evaluate(() => (self as unknown as { route(topic: string | null, fleetKey: string | null): string }).route("t1", "fleet-t1"));
  expect(route).toBe("#/push/t1/fleet-t1");
  await page.close();
  const fresh = await context.newPage();
  await fresh.goto("/" + route);
  await expect(fresh).toHaveURL(/#\/topic\/wt1$/, { timeout: 15_000 });
  await expect(fresh.locator(".chat__head")).toBeVisible();
});

test("a server with Web Push turned off leaves the switch on, its notices coming while a tab is open", async ({ page, context }) => {
  await open(page, context, "#/settings");
  await fetch(`${MOCK}/features?web_push=off`);
  await page.reload();
  await online(page);
  const toggle = page.getByRole("switch", { name: "Notifications" });
  await toggle.click();
  await expect(page.getByText("The server has Web Push turned off, so these come only while a Vendetta tab is open.")).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  expect(await frames()).toEqual([]);
});

test("either old switch turns the one on, and a browser without Web Push shows notices from its tabs", async ({ page, context }) => {
  await open(page, context, "#/settings");
  const toggle = page.getByRole("switch", { name: "Notifications" });
  // "Desktop notifications" alone: push comes with it, on the next connection.
  await page.evaluate(() => localStorage.setItem("vendetta.notifications", "true"));
  await page.reload();
  await online(page);
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect.poll(async () => (await frames()).at(-1)?.type).toBe("web_push_subscribe");
  expect(await page.evaluate(() => localStorage.getItem("vendetta.notifications"))).toBe("false");
  // Off in one tab is off in the others.
  const second = await context.newPage();
  await second.goto("/#/settings");
  await online(second);
  const other = second.getByRole("switch", { name: "Notifications" });
  await expect(other).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect.poll(async () => (await frames()).at(-1)?.type).toBe("web_push_unsubscribe");
  await expect(other).toHaveAttribute("aria-checked", "false");
  await second.close();
  await page.reload();
  await online(page);
  await expect(toggle).toHaveAttribute("aria-checked", "false");

  await context.addInitScript(() => delete (window as { PushManager?: unknown }).PushManager);
  await page.reload();
  await online(page);
  await toggle.click();
  await expect(page.getByText("This browser has no push service, so these come only while a Vendetta tab is open.")).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
});

/** A push service that refuses, as Brave's does with Google's services off, until `pushAccepts` is stored. */
function refusingPushService() {
  const subscribe = PushManager.prototype.subscribe;
  PushManager.prototype.subscribe = function (options?: PushSubscriptionOptionsInit) {
    if (localStorage.getItem("pushAccepts")) return subscribe.call(this, options);
    // Not answered yet, as for the first moments of a load.
    if (localStorage.getItem("pushSlow")) return new Promise<PushSubscription>(() => {});
    return Promise.reject(new DOMException("Registration failed - push service error", "AbortError"));
  };
}

const ONLY_OPEN = "only while a Vendetta tab is open";
const MAC_TOO = "macOS must allow them too";

for (const { name, agent, brave, mac } of [
  { name: "Brave on a Mac", agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0", brave: true, mac: true },
  { name: "another browser elsewhere", agent: "Mozilla/5.0 (X11; Linux x86_64) Chrome/140.0", brave: false, mac: false },
]) {
  test(`a refused push service leaves the switch on with why, in ${name}`, async ({ page, context }) => {
    await context.addInitScript(
      ([agent, brave]) => {
        Object.defineProperty(navigator, "userAgent", { get: () => agent });
        if (brave) Object.defineProperty(navigator, "brave", { value: {} });
        else delete (Navigator.prototype as { brave?: unknown }).brave;
      },
      [agent, brave] as const,
    );
    await open(page, context, "#/settings");
    await context.addInitScript(refusingPushService);
    await page.reload();
    await online(page);
    const toggle = page.getByRole("switch", { name: "Notifications" });
    await toggle.click();
    await expect(page.getByText(ONLY_OPEN)).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("brave://settings/privacy")).toHaveCount(brave ? 1 : 0);
    await expect(page.getByRole("button", { name: "Copy address" })).toHaveCount(brave ? 1 : 0);
    await expect(page.getByText(MAC_TOO)).toHaveCount(mac ? 1 : 0);
    expect(await frames()).toEqual([]);
    await toggle.click();
    await expect(page.getByText(ONLY_OPEN)).toHaveCount(0);
    await expect(toggle).toHaveAttribute("aria-checked", "false");
  });
}

/** The tab goes behind another: it is not in front, and its chats are not read. */
const behind = (page: Page) =>
  page.evaluate(() => {
    document.hasFocus = () => false;
    window.dispatchEvent(new Event("blur"));
  });

const say = (topic: string, text: string) => fetch(`${MOCK}/say?topic=${topic}&text=${encodeURIComponent(text)}`);

/** Counts what pages hand the worker and what it shows. */
const watch = (worker: Worker) =>
  worker.evaluate(() => {
    const sw = self as unknown as WorkerScope & { handed: number; bodies: string[] };
    sw.handed = 0;
    sw.bodies = [];
    sw.addEventListener("message", () => void sw.handed++);
    const show = sw.registration.showNotification.bind(sw.registration);
    sw.registration.showNotification = (title, options) => {
      sw.bodies.push(options?.body ?? "");
      return show(title, options);
    };
  });

/** What was shown, once `handed` notices came from pages and each was dealt with. */
async function shownAfter(worker: Worker, handed: number): Promise<string[]> {
  await expect.poll(() => worker.evaluate(() => (self as unknown as { handed: number }).handed)).toBeGreaterThanOrEqual(handed);
  await worker.evaluate("turn");
  return worker.evaluate(() => (self as unknown as { bodies: string[] }).bodies);
}

/** Whether the browser has saved a chat state that holds `text`, which the next load draws. */
const saved = (page: Page, text: string) =>
  page.evaluate(async (text) => {
    for (const { name = "" } of await indexedDB.databases()) {
      if (!name.startsWith("vendetta-state.")) continue;
      const db = await new Promise<IDBDatabase>((done) => (indexedDB.open(name).onsuccess = (event) => done((event.target as IDBOpenDBRequest).result)));
      const values = await new Promise<unknown[]>((done) => (db.transaction(db.objectStoreNames[0]).objectStore(db.objectStoreNames[0]).getAll().onsuccess = (event) => done((event.target as IDBRequest).result)));
      db.close();
      if (JSON.stringify(values).includes(text)) return true;
    }
    return false;
  }, text);

const open_ = (worker: Worker) => worker.evaluate(async () => (await (self as unknown as WorkerScope).registration.getNotifications()).map((n) => n.body));

test("where pushes are refused, open tabs show each notice once, and pushes take over once accepted", async ({ page, context }) => {
  await open(page, context, "#/topic/t4");
  await context.addInitScript(refusingPushService);
  await page.goto("/#/settings");
  await page.reload();
  await online(page);
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect(page.getByText(ONLY_OPEN)).toBeVisible();
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  await watch(worker);

  // The chat in front shows what is said, and no notice.
  await page.goto("/#/topic/t4");
  await say("t4", "Seen as it came.");
  await expect(page.getByText("Seen as it came.").first()).toBeVisible();

  const second = await context.newPage();
  await second.goto("/#/settings");
  await online(second);
  await expect(second.getByText(ONLY_OPEN)).toBeVisible();
  await behind(page);
  await behind(second);
  await inBackground(worker);

  await say("t4", "Done.");
  expect(await shownAfter(worker, 2)).toEqual(["Done."]);

  // Both tabs are elsewhere, so only the click can open the chat.
  await page.evaluate(() => void (location.hash = "#/settings"));
  await worker.evaluate(async () => {
    const sw = self as unknown as WorkerScope;
    const [notification] = await sw.registration.getNotifications();
    sw.dispatchEvent(new sw.NotificationEvent("notificationclick", { notification }));
  });
  await expect.poll(() => [page.url(), second.url()].filter((url) => url.endsWith("#/topic/t4")).length).toBeGreaterThan(0);

  await say("t7", "Next set.");
  expect(await shownAfter(worker, 4)).toEqual(["Done.", "Next set."]);
  expect(await open_(worker)).toContain("Next set.");
  // Read in a tab in front, its notice goes. The reader draws the chat from what the other tabs
  // saved, and so reads it before its link is up.
  await expect.poll(() => saved(second, "Next set."), { timeout: 20_000 }).toBe(true);
  const reader = await context.newPage();
  await reader.goto("/#/topic/t7");
  await online(reader);
  await expect.poll(() => open_(worker)).not.toContain("Next set.");
  await reader.close();
  await second.close();

  // A load starts from the last answer: what comes before this one's is shown.
  await page.evaluate(() => localStorage.setItem("pushSlow", "true"));
  await page.goto("/#/settings");
  await page.reload();
  await online(page);
  await expect(page.getByText(ONLY_OPEN)).toBeVisible();
  await behind(page);
  await say("t4", "Before the answer.");
  await expect.poll(() => open_(worker)).toContain("Before the answer.");
  await page.evaluate(() => localStorage.removeItem("pushSlow"));

  // The owner allows the push service: the next connection subscribes, and the line goes.
  await page.evaluate(() => localStorage.setItem("pushAccepts", "true"));
  await page.goto("/#/settings");
  await page.reload();
  await online(page);
  await expect.poll(async () => (await frames()).at(-1)?.type).toBe("web_push_subscribe");
  await expect(page.getByText(ONLY_OPEN)).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Notifications" })).toHaveAttribute("aria-checked", "true");
  await watch(worker);
  await behind(page);
  await say("t4", "Pushed now.");
  await page.goto("/#/topic/t4");
  await expect(page.getByText("Pushed now.").first()).toBeVisible();
  expect(await shownAfter(worker, 0)).toEqual([]);

  // Off ends both: the subscription here and at the server, and the tab's own notices.
  await page.goto("/#/settings");
  await page.getByRole("switch", { name: "Notifications" }).click();
  await expect.poll(async () => (await frames()).at(-1)?.type).toBe("web_push_unsubscribe");
  await page.evaluate(() => localStorage.removeItem("pushAccepts"));
  await behind(page);
  await say("t4", "Nobody told.");
  await page.goto("/#/topic/t4");
  await expect(page.getByText("Nobody told.").first()).toBeVisible();
  expect(await shownAfter(worker, 0)).toEqual([]);
});
