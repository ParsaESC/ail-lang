const fs = require("fs");
const path = require("path");
const wasmPath = path.join(__dirname, "target", "math.wasm");
const buf = fs.readFileSync(wasmPath);

WebAssembly.instantiate(buf).then(({ instance }) => {
    const f20 = instance.exports.fib(20n);
    const d = instance.exports.dist_sq(3.0, 4.0);
    console.log(`WASM fib(20) = ${f20}`);
    console.log(`WASM dist_sq(3, 4) = ${d}`);
    if (f20 !== 6765n) throw new Error("fib(20) mismatch");
    if (Math.abs(d - 25.0) > 1e-9) throw new Error("dist_sq mismatch");
});
