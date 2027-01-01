#!/usr/bin/env node
// Run an AIL wasm32-wasi command module under Node's WASI host.
//
//   node tools/wasi/run.mjs <program.wasm> [args...]
//
// argv[0] is the .wasm path, matching native argv conventions.
// The host environment is passed through. Filesystem access is
// deny-by-default: no preopen unless AIL_WASI_PREOPEN=<host dir> is
// set, in which case that dir is the sole preopen (guest '/sandbox')
// and @fs relative paths resolve under it (docs/wasi.md). Exit code is the
// program's proc_exit/main-return code; a trap (e.g. bounds-check
// abort) exits 134, mirroring native SIGABRT.
import { readFileSync } from 'node:fs';
import { WASI } from 'node:wasi';

const [wasmPath, ...args] = process.argv.slice(2);
if (!wasmPath) {
  console.error('usage: node tools/wasi/run.mjs <program.wasm> [args...]');
  process.exit(2);
}

const wasi = new WASI({
  version: 'preview1',
  args: [wasmPath, ...args],
  env: process.env,
  preopens: process.env.AIL_WASI_PREOPEN ? { '/sandbox': process.env.AIL_WASI_PREOPEN } : {},
});

const bytes = readFileSync(wasmPath);
const { instance } = await WebAssembly.instantiate(bytes, {
  wasi_snapshot_preview1: wasi.wasiImport,
});

try {
  const code = wasi.start(instance);
  process.exit(typeof code === 'number' ? code : 0);
} catch (err) {
  // Node surfaces proc_exit as an error carrying the exit code on some
  // versions; a genuine trap has no numeric code.
  if (err && typeof err.code === 'number') process.exit(err.code);
  console.error(`wasm trap: ${err && err.message ? err.message : err}`);
  process.exit(134);
}
