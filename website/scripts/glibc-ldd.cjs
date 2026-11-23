// Preloaded into node on the Linux CI runner (NODE_OPTIONS=--require): the runner is Alpine,
// so /usr/bin/ldd is musl's, but its node is a glibc build. Native packages' loaders (napi-rs:
// rolldown, lightningcss, Astro's compiler; detect-libc for sharp) read that file to choose
// their binding, so they would take musl ones this node cannot load: they read glibc's.
const fs = require("node:fs");
const { syncBuiltinESMExports } = require("node:module");

const read = fs.readFileSync;
fs.readFileSync = function readFileSync(file, options) {
  if (file === "/usr/bin/ldd") {
    const text = "#!/bin/sh\n# GNU C Library (glibc) ldd\n";
    return typeof options === "string" || options?.encoding ? text : Buffer.from(text);
  }
  return read.apply(this, arguments);
};
syncBuiltinESMExports();
