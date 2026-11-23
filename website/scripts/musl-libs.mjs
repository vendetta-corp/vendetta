#!/usr/bin/env node
// The C++ runtime bun's musl build needs (libstdc++, libgcc_s), for an Alpine CI runner that
// has neither and no root to install them: Alpine's own packages for its release, fetched
// and unpacked into DIR. Prints DIR for LD_LIBRARY_PATH; prints nothing when the system has them.
//
//   node scripts/musl-libs.mjs DIR
import fs from "node:fs";
import path from "node:path";
import { gunzipSync } from "node:zlib";

const PACKAGES = ["libstdc++", "libgcc"];
const WANTED = /^usr\/lib\/(libstdc\+\+\.so[.0-9]*|libgcc_s\.so[.0-9]*)$/;
const dir = path.resolve(process.argv[2] ?? "musl-libs");

if (fs.existsSync("/usr/lib/libstdc++.so.6") && fs.existsSync("/usr/lib/libgcc_s.so.1")) process.exit(0);
const release = fs.readFileSync("/etc/alpine-release", "utf8").trim().split(".").slice(0, 2).join(".");
const arch = { x64: "x86_64", arm64: "aarch64" }[process.arch];
if (!arch) throw new Error(`no Alpine packages for ${process.arch}`);
const base = `https://dl-cdn.alpinelinux.org/alpine/v${release}/main/${arch}`;

async function get(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url}: ${response.status}`);
  return Buffer.from(await response.arrayBuffer());
}

/** Each entry of a tar archive: its name, type, link target, and bytes. */
function* tar(buffer) {
  for (let at = 0; at + 512 <= buffer.length; ) {
    const header = buffer.subarray(at, at + 512);
    if (header.every((byte) => byte === 0)) break;
    const text = (from, length) => header.subarray(from, from + length).toString("utf8").replace(/\0.*$/s, "");
    const size = parseInt(text(124, 12).trim() || "0", 8);
    const prefix = text(345, 155);
    const name = (prefix ? `${prefix}/` : "") + text(0, 100);
    yield { name, type: text(156, 1) || "0", link: text(157, 100), data: buffer.subarray(at + 512, at + 512 + size) };
    at += 512 + Math.ceil(size / 512) * 512;
  }
}

// The index names each package's current version (P: name, V: version, blank line between).
const index = [...tar(gunzipSync(await get(`${base}/APKINDEX.tar.gz`)))].find((entry) => entry.name === "APKINDEX");
const versions = new Map();
for (const record of index.data.toString("utf8").split("\n\n")) {
  const field = (key) => record.match(new RegExp(`^${key}:(.*)$`, "m"))?.[1];
  if (PACKAGES.includes(field("P"))) versions.set(field("P"), field("V"));
}
fs.mkdirSync(dir, { recursive: true });
for (const name of PACKAGES) {
  const version = versions.get(name);
  if (!version) throw new Error(`${name} is not in Alpine ${release}'s index`);
  // An .apk is gzip members one after another (signature, control, data): one tar stream.
  for (const entry of tar(gunzipSync(await get(`${base}/${name}-${version}.apk`)))) {
    if (!WANTED.test(entry.name)) continue;
    const target = path.join(dir, path.basename(entry.name));
    fs.rmSync(target, { force: true });
    if (entry.type === "2") fs.symlinkSync(entry.link, target);
    else if (entry.type === "0") fs.writeFileSync(target, entry.data, { mode: 0o755 });
  }
}
console.log(dir);
