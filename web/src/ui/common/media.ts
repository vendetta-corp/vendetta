// Cached blob URL fetching with offline retry.
import { useEffect, useState } from "react";
import { testMs } from "../../model/words";
import { store, useApp } from "../../model/store";

/** An attachment's object URL, downloaded once and cached in this browser. */
export function useBlobUrl(id: string | undefined): { url?: string; done: boolean } {
  const online = useApp((s) => s.isOnline);
  // Given up, it fetches again when the store offers it: a picture that failed while a worker restarted shows without a reload.
  const round = useApp((s) => (id ? (s.fetchRounds.get(id) ?? 0) : 0));
  const [result, setResult] = useState<{ id?: string; url?: string; done: boolean }>(() => ({ id, url: id ? store.blobs.url(id) : undefined, done: !!(id && store.blobs.url(id)) }));
  useEffect(() => {
    if (!id) return;
    let alive = true;
    const cached = store.blobs.url(id);
    if (cached) {
      setResult({ id, url: cached, done: true });
      return;
    }
    if (round === 0) setResult({ id, done: false });
    // Offline, it keeps loading until the connection returns.
    if (!online) return;
    void (async () => {
      // A chat opened while reconnecting asks too early, and one refused fetch fails every pending one.
      const unit = testMs("FETCH_RETRY", 1000);
      for (const pause of [0, 1, 3]) {
        await new Promise((resolve) => setTimeout(resolve, pause * unit));
        if (!alive) return;
        const url = await store.blobUrl(id);
        if (url) return alive && setResult({ id, url, done: true });
      }
      if (!alive) return;
      setResult({ id, done: true });
      store.gaveUpFetch(id);
    })();
    return () => {
      alive = false;
    };
  }, [id, online, round]);
  return result.id === id ? result : { done: false };
}
