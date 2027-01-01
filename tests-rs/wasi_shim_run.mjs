#!/usr/bin/env node
// Headless browser-shim runner: instantiate a wasm32-wasi module through
// playground/wasi-shim.mjs exactly as the playground page does (same
// runWasiModule entry point, in-memory preopen, no real fs access from
// the shim itself), so tests can compare the shim against real WASI
// hosts (Node, wasmtime) on stdout/stderr/exit code.
//
//   node tests-rs/wasi_shim_run.mjs <program.wasm> [args...]
//
// Mirrors tools/wasi/run.mjs conventions: argv[0] is the .wasm path as
// given, environment is passed through, and AIL_WASI_PREOPEN=<host dir>
// seeds the shim's in-memory preopen from that dir (recursively) and
// writes the final in-memory contents back, so host-side state after
// the run is comparable with a real preopen. Without it, no preopen is
// granted and @fs must fail gracefully. A trap exits 134.
// NOTE: this verifies the shim under Node, not in a real browser.
import { readFileSync, readdirSync, statSync, writeFileSync, rmSync, mkdirSync } from 'node:fs';
import { join, relative, dirname } from 'node:path';
import { runWasiModule } from '../playground/wasi-shim.mjs';

const [wasmPath, ...args] = process.argv.slice(2);
if (!wasmPath) {
  console.error('usage: node tests-rs/wasi_shim_run.mjs <program.wasm> [args...]');
  process.exit(2);
}

function seedFromDir(dir) {
  const seed = {};
  const walk = (d) => {
    for (const name of readdirSync(d)) {
      const p = join(d, name);
      if (statSync(p).isDirectory()) walk(p);
      else seed[relative(dir, p).split('\\').join('/')] = readFileSync(p, 'utf8');
    }
  };
  walk(dir);
  return seed;
}

const preopenDir = process.env.AIL_WASI_PREOPEN || null;
let result;
try {
  result = await runWasiModule(readFileSync(wasmPath), {
    args: [wasmPath, ...args],
    env: process.env,
    preopen: preopenDir ? seedFromDir(preopenDir) : null,
  });
} catch (err) {
  console.error(`wasm trap: ${err && err.message ? err.message : err}`);
  process.exit(134);
}

if (preopenDir && result.files) {
  // Write back: remove host files the guest removed, write final contents.
  for (const rel of Object.keys(seedFromDir(preopenDir))) {
    if (!(rel in result.files)) rmSync(join(preopenDir, rel), { force: true });
  }
  for (const [rel, content] of Object.entries(result.files)) {
    const p = join(preopenDir, rel);
    mkdirSync(dirname(p), { recursive: true });
    writeFileSync(p, content);
  }
}
process.stdout.write(result.stdout);
process.stderr.write(result.stderr);
process.exit(result.exitCode);
