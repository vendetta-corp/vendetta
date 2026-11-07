// A browser's side of Web Push in WebCrypto, apart from the plugin's code:
// `keys` prints a subscription's keys; `open` reads {jwk, p256dh, auth,
// body, authorization, key} on stdin, checks the VAPID token's signature
// with the server's key, decrypts the aes128gcm record, and prints
// {claims, plaintext}.
const b64 = (bytes: ArrayBuffer | Uint8Array) => Buffer.from(bytes as ArrayBuffer).toString("base64url");
const unb64 = (text: string) => new Uint8Array(Buffer.from(text, "base64url"));
const text = new TextEncoder();

async function hkdf(salt: Uint8Array, secret: Uint8Array, info: Uint8Array, bits: number) {
  const key = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveBits"]);
  return new Uint8Array(await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt, info }, key, bits));
}

const concat = (...parts: Uint8Array[]) => {
  const out = new Uint8Array(parts.reduce((n, part) => n + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
};

if (process.argv[2] === "keys") {
  const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"])) as CryptoKeyPair;
  const auth = crypto.getRandomValues(new Uint8Array(16));
  console.log(JSON.stringify({ p256dh: b64(await crypto.subtle.exportKey("raw", pair.publicKey)), auth: b64(auth), jwk: await crypto.subtle.exportKey("jwk", pair.privateKey) }));
} else {
  const input = JSON.parse(await Bun.stdin.text());
  const [token, key] = input.authorization.replace(/^vapid t=/, "").split(", k=");
  if (key !== input.key) throw new Error("the token names another key");
  const [header, claims, signature] = token.split(".");
  const verifier = await crypto.subtle.importKey("raw", unb64(key), { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
  const signed = await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, verifier, unb64(signature), text.encode(`${header}.${claims}`));
  if (!signed) throw new Error("the VAPID signature does not verify");

  const body = unb64(input.body);
  const salt = body.slice(0, 16);
  const idLength = body[20];
  const sender = body.slice(21, 21 + idLength);
  const record = body.slice(21 + idLength);
  const ua = unb64(input.p256dh);
  const own = await crypto.subtle.importKey("jwk", input.jwk, { name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"]);
  const theirs = await crypto.subtle.importKey("raw", sender, { name: "ECDH", namedCurve: "P-256" }, false, []);
  const shared = new Uint8Array(await crypto.subtle.deriveBits({ name: "ECDH", public: theirs }, own, 256));
  const ikm = await hkdf(unb64(input.auth), shared, concat(text.encode("WebPush: info\0"), ua, sender), 256);
  const cek = await hkdf(salt, ikm, text.encode("Content-Encoding: aes128gcm\0"), 128);
  const nonce = await hkdf(salt, ikm, text.encode("Content-Encoding: nonce\0"), 96);
  const aes = await crypto.subtle.importKey("raw", cek, "AES-GCM", false, ["decrypt"]);
  let plain = new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: nonce }, aes, record));
  let end = plain.length - 1;
  while (end >= 0 && plain[end] === 0) end--;
  if (plain[end] !== 2) throw new Error("no last-record delimiter");
  plain = plain.slice(0, end);
  console.log(JSON.stringify({ claims: JSON.parse(Buffer.from(claims, "base64url").toString()), plaintext: new TextDecoder().decode(plain) }));
}
