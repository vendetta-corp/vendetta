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

test("push notifications subscribe with the server's key and again on each connection", async ({ page, context }) => {
  await open(page, context, "#/settings");
  const toggle = page.getByRole("switch", { name: "Push notifications" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(page.getByText("reach this browser with no tab open")).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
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
  await expect(page.getByRole("switch", { name: "Push notifications" })).toHaveAttribute("aria-checked", "true");

  await page.getByRole("switch", { name: "Push notifications" }).click();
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
  await page.getByRole("switch", { name: "Push notifications" }).click();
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
  await page.getByRole("switch", { name: "Push notifications" }).click();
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
  await page.getByRole("switch", { name: "Push notifications" }).click();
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

test("push notifications say why they cannot turn on", async ({ page, context }) => {
  await open(page, context, "#/settings");
  await fetch(`${MOCK}/features?web_push=off`);
  await page.reload();
  await online(page);
  await page.getByRole("switch", { name: "Push notifications" }).click();
  await expect(page.getByText("The server has Web Push turned off.")).toBeVisible();
  await expect(page.getByRole("switch", { name: "Push notifications" })).toHaveAttribute("aria-checked", "false");
  expect(await frames()).toEqual([]);
});
