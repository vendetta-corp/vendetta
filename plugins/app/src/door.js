"use strict";
(async () => {
  // The worker of the page once served here shows no more notifications that lead here.
  const gone = navigator.serviceWorker?.getRegistrations().then((all) => Promise.all(all.map((one) => one.unregister())));
  await Promise.race([gone, new Promise((done) => setTimeout(done, 1000))]).catch(() => {});
  const { app, at } = document.documentElement.dataset;
  if (!app) return;
  // An app put on the Home Screen keeps its own storage and shows other addresses in a window over
  // it, so it can't become the new one.
  if (navigator.standalone || matchMedia("(display-mode: standalone)").matches) {
    document.getElementById("moved").hidden = true;
    document.getElementById("icon").hidden = false;
    return;
  }
  if (!at) return location.replace(app);
  const asked = new URLSearchParams(location.search);
  const named = (name) => encodeURIComponent(asked.get(name));
  let route = location.hash.startsWith("#/") ? location.hash.slice(2) : "";
  if (asked.get("page")) route = `view/${named("page")}`;
  else if (asked.get("conversation")) route = `conversation/${named("conversation")}${asked.get("reply") ? `/reply/${named("reply")}` : ""}`;
  location.replace(at + route);
})();
