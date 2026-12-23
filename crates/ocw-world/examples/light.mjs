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
const imports = wasi.getImportObject();
// The clock is asked before every probe; node 22 crashes in its garbage
// collection when its own answers that often.
let memory;
imports.wasi_snapshot_preview1.clock_time_get = (_id, _precision, at) => {
  const ns = BigInt(Math.round(performance.now() * 1e6));
  new DataView(memory.buffer).setBigUint64(at, ns, true);
  return 0;
};
const module = await WebAssembly.compile(await readFile(wasm));
const instance = await WebAssembly.instantiate(module, imports);
memory = instance.exports.memory;
wasi.start(instance);
