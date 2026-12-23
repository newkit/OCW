// Runs the light_rays and light_grid examples in a browser's engine (node's
// V8):
//   cargo build --release -p ocw-world --example light_grid --target wasm32-wasip1
//   node crates/ocw-world/examples/light.mjs \
//     target/wasm32-wasip1/release/examples/light_grid.wasm FOLDER ARGUMENT …
// The example sees FOLDER as /maps:
//   light_rays.wasm FOLDER /maps/meadow.map
//   light_grid.wasm FOLDER ride /maps meadow /maps/meadow-wide.map browser
import { readFile } from "node:fs/promises";
import { WASI } from "node:wasi";

const [wasm, folder, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: "preview1",
  args: ["light", ...args],
  preopens: { "/maps": folder },
});
const module = await WebAssembly.compile(await readFile(wasm));
wasi.start(await WebAssembly.instantiate(module, wasi.getImportObject()));
