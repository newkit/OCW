// Runs the light_rays example in a browser's engine (node's V8):
//   cargo build --release -p ocw-world --example light_rays --target wasm32-wasip1
//   node crates/ocw-world/examples/light_rays.mjs \
//     target/wasm32-wasip1/release/examples/light_rays.wasm FOLDER PLACE.map …
import { readFile } from "node:fs/promises";
import { WASI } from "node:wasi";

const [wasm, folder, ...maps] = process.argv.slice(2);
const wasi = new WASI({
  version: "preview1",
  args: ["light_rays", ...maps.map((m) => `/maps/${m}`)],
  preopens: { "/maps": folder },
});
const module = await WebAssembly.compile(await readFile(wasm));
wasi.start(await WebAssembly.instantiate(module, wasi.getImportObject()));
