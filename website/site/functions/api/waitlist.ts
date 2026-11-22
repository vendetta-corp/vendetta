//! POST /api/waitlist: stores one email address in the WAITLIST KV namespace.
//! A script gets JSON back; a plain form post is sent on to /waitlist-saved.

interface KV {
  get(key: string): Promise<string | null>;
  put(key: string, value: string): Promise<void>;
}
interface Context {
  request: Request;
  env: { WAITLIST?: KV };
}

const EMAIL = /^[^\s@]{1,64}@[^\s@]{1,190}\.[^\s@]{2,}$/;

function answer(request: Request, ok: boolean, status: number, error?: string): Response {
  if ((request.headers.get("accept") ?? "").includes("application/json")) {
    return Response.json(ok ? { ok } : { ok, error }, { status, headers: { "cache-control": "no-store" } });
  }
  const to = ok ? "/waitlist-saved" : "/pricing";
  return new Response(null, { status: 303, headers: { location: to, "cache-control": "no-store" } });
}

export async function onRequestPost({ request, env }: Context): Promise<Response> {
  // A form on another site can't add addresses.
  const origin = request.headers.get("origin");
  if (origin && new URL(origin).host !== new URL(request.url).host) {
    return answer(request, false, 403, "wrong origin");
  }
  let email = "";
  try {
    const form = await request.formData();
    email = String(form.get("email") ?? "").trim().toLowerCase();
  } catch {
    return answer(request, false, 400, "not a form");
  }
  if (email.length > 254 || !EMAIL.test(email)) return answer(request, false, 400, "not an email address");
  if (!env.WAITLIST) return answer(request, false, 500, "storage is not set up");

  // One record per address; asking twice keeps the first date.
  if (!(await env.WAITLIST.get(email))) {
    await env.WAITLIST.put(email, JSON.stringify({ at: new Date().toISOString() }));
  }
  return answer(request, true, 200);
}

export function onRequest(): Response {
  return new Response("POST an email address", { status: 405, headers: { allow: "POST" } });
}
