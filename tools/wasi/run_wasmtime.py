#!/usr/bin/env python3
"""Run an AIL wasm32-wasi command module under wasmtime (Python API).

    python3 tools/wasi/run_wasmtime.py <program.wasm> [args...]

Requires the wasmtime Python package (`pip install wasmtime`); this is
the fallback for machines without the wasmtime CLI (see
tools/wasi/run-wasmtime.sh). Conventions match tools/wasi/run.mjs
(Node host) exactly so hosts are comparable: argv[0] is the .wasm path
as given, the host environment is passed through, filesystem access is
deny-by-default (no preopen unless AIL_WASI_PREOPEN=<host dir>, granted
as the sole preopen at guest '/sandbox'), the exit code is the
program's proc_exit/main-return code, and a trap exits 134 mirroring
native SIGABRT.
"""
import os
import sys


def main(argv):
    if len(argv) < 2:
        print("usage: run_wasmtime.py <program.wasm> [args...]",
              file=sys.stderr)
        return 2
    try:
        import wasmtime
        from wasmtime import Engine, Linker, Module, Store, WasiConfig
    except ImportError:
        print("run_wasmtime.py: wasmtime package not installed "
              "(pip install wasmtime)", file=sys.stderr)
        return 2

    wasm_path, args = argv[1], argv[2:]
    cfg = WasiConfig()
    cfg.argv = [wasm_path, *args]
    cfg.env = list(os.environ.items())
    cfg.inherit_stdout()
    cfg.inherit_stderr()
    preopen = os.environ.get("AIL_WASI_PREOPEN")
    if preopen:
        cfg.preopen_dir(preopen, "/sandbox")

    store = Store(Engine())
    store.set_wasi(cfg)
    linker = Linker(store.engine)
    linker.define_wasi()
    try:
        module = Module.from_file(store.engine, wasm_path)
        instance = linker.instantiate(store, module)
        instance.exports(store)["_start"](store)
        return 0
    except wasmtime.ExitTrap as exc:
        return exc.code
    except wasmtime.Trap as exc:
        print(f"wasm trap: {exc}", file=sys.stderr)
        return 134


if __name__ == "__main__":
    sys.exit(main(sys.argv))
