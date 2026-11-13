// The shared Rust kit (crates/kit), built to WebAssembly by scripts/kit.sh.
// It loads before any module that calls it runs; tests read it from disk.
import init, { initSync } from "./wasm/kit";

const wasm = new URL("./wasm/kit_bg.wasm", import.meta.url);
if (wasm.protocol === "file:") {
  const fs = "node:fs/promises";
  const { readFile } = (await import(/* @vite-ignore */ fs)) as { readFile(url: URL): Promise<Uint8Array<ArrayBuffer>> };
  initSync({ module: await readFile(wasm) });
} else {
  await init({ module_or_path: wasm });
}

export * from "./wasm/kit";
