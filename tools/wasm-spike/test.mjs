import { readFileSync } from 'node:fs';
const bytes = readFileSync(process.argv[2]);
const { instance } = await WebAssembly.instantiate(bytes, {});
const fib = instance.exports.__ail_fn_fib;
const add = instance.exports.__ail_fn_add;
const checks = [
  ['fib(20)', fib(20n), 6765n],
  ['fib(0)', fib(0n), 0n],
  ['add(2,3)', add(2n, 3n), 5n],
];
let fail = 0;
for (const [name, got, want] of checks) {
  const ok = got === want;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name} = ${got} (want ${want})`);
  if (!ok) fail = 1;
}
try {
  add(9223372036854775807n, 1n);
  console.log('FAIL overflow should trap'); fail = 1;
} catch { console.log('ok   i64 overflow traps'); }
process.exit(fail);
