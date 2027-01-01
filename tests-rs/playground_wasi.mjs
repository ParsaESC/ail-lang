// Drives the playground's real assets headlessly: ailc_playground.wasm
// (frontend + wasm32-wasi capability check) and the prebuilt
// wasi-examples/*.wasm through playground/wasi-shim.mjs, the same host
// shim the browser page uses. Run by tests-rs/check_playground_wasi.sh.
import { readFileSync } from 'node:fs';
import { runWasiModule } from '../playground/wasi-shim.mjs';

let fail = 0;
const ok = (name, cond, extra = '') => {
  console.log(`${cond ? 'ok  ' : 'FAIL'} ${name}${cond ? '' : ' ' + extra}`);
  if (!cond) fail = 1;
};

// --- checker wasm: ail_check_wasi is the real E0603 validation -------
const checkerBytes = readFileSync(new URL('../playground/ailc_playground.wasm', import.meta.url));
const { instance } = await WebAssembly.instantiate(checkerBytes, {});
const w = instance.exports;
ok('checker_exports_ail_check_wasi', typeof w.ail_check_wasi === 'function');

function callChecker(fn, src) {
  const enc = new TextEncoder().encode(src);
  const ptr = w.ail_alloc(enc.length);
  new Uint8Array(w.memory.buffer, ptr, enc.length).set(enc);
  const packed = fn(ptr, enc.length);
  w.ail_free(ptr, enc.length);
  const o = Number(packed >> 32n), l = Number(packed & 0xffffffffn);
  const json = new TextDecoder().decode(new Uint8Array(w.memory.buffer, o, l));
  w.ail_free(o, l);
  return JSON.parse(json);
}
const wasiCheck = (src) => callChecker(w.ail_check_wasi, src);

let r = wasiCheck('fn main() -> i64 { println("hi"); return 0; }');
ok('wasi_pure_ok', r.ok === true && r.diagnostics.length === 0, JSON.stringify(r));

r = wasiCheck('@fs fn main() -> i64 { let s = fs_read_to_string("note.txt"); return s.len(); }');
ok('wasi_fs_ok', r.ok === true, JSON.stringify(r));
ok('wasi_fs_capability_listed',
   Array.isArray(r.capabilities) && r.capabilities.some((c) => c.effect === '@fs' && /preopen/.test(c.mapping)),
   JSON.stringify(r.capabilities));

r = wasiCheck('@net fn main() -> i64 { return 0; }');
ok('wasi_net_e0603', r.ok === false && r.diagnostics.some((d) => d.code === 'E0603' && /@net/.test(d.msg)),
   JSON.stringify(r));

r = wasiCheck('@proc fn main() -> i64 { return proc_run("ls"); }');
ok('wasi_proc_run_e0603', r.ok === false && r.diagnostics.some((d) => d.code === 'E0603' && /proc_run/.test(d.msg)),
   JSON.stringify(r));

r = wasiCheck('use std::net;\nfn main() -> i64 { return 0; }');
ok('wasi_std_net_import_e0603', r.ok === false && r.diagnostics.some((d) => d.code === 'E0603'),
   JSON.stringify(r));

r = wasiCheck('fn main() -> i64 { spawn { println(1); } return 0; }');
ok('wasi_spawn_e0603', r.ok === false && r.diagnostics.some((d) => d.code === 'E0603'),
   JSON.stringify(r));

// --- prebuilt examples through the browser shim -----------------------
const load = (name) => readFileSync(new URL(`../playground/wasi-examples/${name}.wasm`, import.meta.url));

let run = await runWasiModule(load('compute'), {});
ok('example_compute_exit0', run.exitCode === 0, JSON.stringify(run));
ok('example_compute_output', /fib20=6765/.test(run.stdout) && /json_builder/.test(run.stdout),
   run.stdout);

run = await runWasiModule(load('env_args'), {
  args: ['env_args.wasm', '--demo'],
  env: { AIL_DEMO: 'playground' },
});
ok('example_env_args', run.exitCode === 0 && /argc=2/.test(run.stdout) &&
   /arg1=--demo/.test(run.stdout) && /AIL_DEMO=playground/.test(run.stdout), run.stdout);

// @fs with a host-granted in-memory preopen: seeded file readable,
// write/read/list/remove roundtrip, escapes denied lexically.
run = await runWasiModule(load('fs_sandbox'), {
  preopen: { 'note.txt': 'seeded by host\n' },
});
ok('example_fs_preopen_exit0', run.exitCode === 0, JSON.stringify(run));
ok('example_fs_preopen_output',
   /seeded by host/.test(run.stdout) && /roundtrip=written in sandbox/.test(run.stdout) &&
   /escape_denied=true/.test(run.stdout) && /abs_denied=true/.test(run.stdout) &&
   /removed=true/.test(run.stdout), run.stdout);
ok('example_fs_preopen_state',
   run.files && run.files['note.txt'] === 'seeded by host\n' && !('out.txt' in run.files),
   JSON.stringify(run.files));

// Same module, no preopen granted: graceful failure, never a trap.
run = await runWasiModule(load('fs_sandbox'), {});
ok('example_fs_no_preopen_graceful',
   run.exitCode === 0 && /no_preopen_graceful=true/.test(run.stdout), run.stdout + run.stderr);
ok('example_fs_no_preopen_files_null', run.files === null, JSON.stringify(run.files));

// Exact stdout/stderr (cross-host suite compares these byte-for-byte
// against Node WASI and wasmtime; pinned here for the shim alone).
run = await runWasiModule(load('compute'), {});
ok('example_compute_exact_stdout',
   run.stdout === 'fib20=6765\nvec_sum=42\n' +
     'json_builder={"lang":"ail","answer":42} valid=true\n' && run.stderr === '',
   JSON.stringify(run));

run = await runWasiModule(load('env_args'), { args: ['env_args.wasm', 'x'], env: {} });
ok('example_env_missing_exact',
   run.exitCode === 0 &&
   run.stdout === 'argc=2\narg1=x\nAIL_DEMO=\nhas_demo=false\n', run.stdout);

// Capability denial in the shim itself: a seed path escaping the
// preopen is dropped, never materialised inside it.
run = await runWasiModule(load('fs_sandbox'), {
  preopen: { '../secret.txt': 'top secret', '/etc/passwd': 'x', 'note.txt': 'seeded by host\n' },
});
ok('example_fs_seed_escape_dropped',
   run.exitCode === 0 && !run.stdout.includes('top secret') &&
   run.files && !('../secret.txt' in run.files) && !('secret.txt' in run.files) &&
   run.files['note.txt'] === 'seeded by host\n',
   JSON.stringify(run));

process.exit(fail);
