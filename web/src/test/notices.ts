// The service worker as the page sees it, recording the notices the page hands it to show.
import { WORKER } from "../model/hosts";
import type { Notice } from "../model/push";

export function standInWorker(show: (notice: Notice) => void) {
  const registration = {
    active: { scriptURL: new URL(WORKER, location.href).href, postMessage: (data: { notice: Notice }) => show(data.notice) },
    getNotifications: async () => [],
    pushManager: { getSubscription: async () => null },
  };
  Object.defineProperty(navigator, "serviceWorker", {
    configurable: true,
    value: { getRegistration: async () => registration, register: async () => registration, ready: Promise.resolve(registration), addEventListener() {} },
  });
}
