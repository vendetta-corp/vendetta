//! GET /media/*.mp4: answers byte-range requests with 206. Pages serves a static file
//! whole even when asked for a range, and Safari plays a video only from ranges.
//! Sizes come from sizes.json, written by the build (scripts/media-ranges.mjs).

import sizes from "./sizes.json";

interface Context {
  request: Request;
  params: { path?: string[] };
  next: () => Promise<Response>;
}

const SIZES: Record<string, number> = sizes;

export async function onRequestHead({ params, next }: Context): Promise<Response> {
  const res = await next();
  const size = SIZES[(params.path ?? []).join("/")];
  if (res.status !== 200 || size === undefined) return res;
  const headers = new Headers(res.headers);
  headers.set("accept-ranges", "bytes");
  headers.set("content-length", String(size));
  return new Response(null, { status: 200, headers });
}

export async function onRequestGet({ request, params, next }: Context): Promise<Response> {
  const res = await next();
  const size = SIZES[(params.path ?? []).join("/")];
  if (res.status !== 200 || !res.body || size === undefined || res.headers.has("content-encoding")) return res;

  const headers = new Headers(res.headers);
  headers.set("accept-ranges", "bytes");
  const range = request.headers.get("range");
  const m = range ? /^bytes=(\d*)-(\d*)$/.exec(range.trim()) : null;
  if (!m || (m[1] === "" && m[2] === "")) {
    headers.set("content-length", String(size));
    return new Response(res.body, { status: 200, headers });
  }

  let start: number;
  let end: number;
  if (m[1] === "") {
    start = Math.max(0, size - Number(m[2]));
    end = size - 1;
  } else {
    start = Number(m[1]);
    end = m[2] === "" ? size - 1 : Math.min(Number(m[2]), size - 1);
  }
  if (start > end || start >= size) {
    await res.body.cancel();
    return new Response(null, { status: 416, headers: { "content-range": `bytes */${size}` } });
  }

  headers.set("content-range", `bytes ${start}-${end}/${size}`);
  headers.set("content-length", String(end - start + 1));
  return new Response(slice(res.body, start, end + 1), { status: 206, headers });
}

/** The bytes [from, to) of a stream; stops reading once `to` is reached. */
function slice(body: ReadableStream<Uint8Array>, from: number, to: number): ReadableStream<Uint8Array> {
  const reader = body.getReader();
  let pos = 0;
  return new ReadableStream<Uint8Array>({
    // Reads until it has bytes to hand out: a pull that enqueues nothing isn't called again.
    async pull(out) {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) {
          out.close();
          return;
        }
        const s = Math.max(from - pos, 0);
        const e = Math.min(to - pos, value.length);
        pos += value.length;
        if (s < e) out.enqueue(value.subarray(s, e));
        if (pos >= to) {
          out.close();
          await reader.cancel();
          return;
        }
        if (s < e) return;
      }
    },
    cancel() {
      return reader.cancel();
    },
  });
}
