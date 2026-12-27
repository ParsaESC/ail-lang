"""
AIL v2.0.0 Unified Agent-First Toolchain CLI (`ail`).

Subcommands (supporting `--json` for machine-readable agent workflows):
  ail new <name> [--lib]
  ail build [file] [--release] [--debug] [--shared] [--locked] [--target native|wasm|cuda|rocm|llvm] [--json] [-o out]
  ail run [file] [--release] [-- args...]
  ail check [file] [--fix] [--json]
  ail fix <file> [--json]
  ail explain <code> [--json]
  ail index [path] [--json]
  ail context [path] [-o AIL.agent.md]
  ail verify [path] [--json]
  ail setup [--json]
  ail refactor rename <path> <old> <new> [--dry-run] [--json]
  ail agents status|lock|unlock [...] [--json]
  ail test [path] [--format text|json|tap] [--snapshot] [--check] [--repro SEED]
  ail bench [path]
  ail fmt [path] [--check]
  ail lint [path] [--json]
  ail add <pkg> [--version VER] [--registry DIR]
  ail publish [--registry DIR]
  ail doc [path] [-o dir]
  ail repl | lsp | debug | profile | info
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import shutil
import tempfile
import time
from pathlib import Path
from typing import List, Optional

from ailc.bindgen import generate_bindings
from ailc.windows_toolchain import (
    WINDOWS_TARGETS,
    build_windows_binary,
    detect_windows_toolchain,
    manage_windows_service,
    package_project,
)
from ailc.agent_tools import (
    AgentLockManager,
    check_source,
    explain_error,
    fix_source,
    generate_agent_context,
    index_project,
    map_project,
    query_symbol,
    refactor_rename,
)
from ailc.api import API_VERSION, CompileError, LANGUAGE_VERSION
from ailc.docgen import generate_docs
from ailc.fmt import format_source
from ailc.linker import ensure_runtime_built
from ailc.lint import lint_source
from ailc.lsp import run_lsp_stdio
from ailc.pipeline import CompilerPipeline
from ailc.pkg import (
    add_dependency,
    create_project,
    dependency_search_paths,
    load_manifest,
    publish_package,
)
from ailc.repl import run_repl


def _resolve_entry(path_arg: Optional[str]) -> tuple[Path, Path]:
    cwd = Path.cwd()
    if path_arg:
        p = Path(path_arg).resolve()
        if p.is_file():
            return p, p.parent
        if (p / "ail.toml").exists():
            m = load_manifest(p)
            return p / m.entry, p
    if (cwd / "ail.toml").exists():
        m = load_manifest(cwd)
        return cwd / m.entry, cwd
    raise FileNotFoundError("Specify an .ail source file or run inside a project with ail.toml")


def _find_ail_files(target: Path) -> List[Path]:
    if target.is_file():
        return [target]
    return sorted(p for p in target.rglob("*.ail") if ".ail_deps" not in p.parts)


def cmd_new(args: argparse.Namespace) -> int:
    dest = Path.cwd() / args.name
    create_project(dest, args.name, is_lib=args.lib)
    print(f"Created AIL {'library' if args.lib else 'binary'} package '{args.name}' at {dest}")
    return 0


def cmd_build(args: argparse.Namespace) -> int:
    src_file, proj_dir = _resolve_entry(args.file)
    if args.locked and (proj_dir / "ail.toml").exists() and not (proj_dir / "ail.lock").exists():
        msg = "Locked build failed: ail.lock is missing"
        if args.json:
            print(json.dumps({"ok": False, "error": msg}))
        else:
            print(f"error: {msg}", file=sys.stderr)
        return 1

    search_paths = dependency_search_paths(proj_dir)
    pipe = CompilerPipeline(search_paths=search_paths)
    if args.target in WINDOWS_TARGETS:
        ext = ".dll" if args.shared else ".exe"
        out_path = Path(args.output) if args.output else (proj_dir / "target" / (src_file.stem + ext))
        res_c = pipe.compile_source(src_file.read_text(encoding="utf-8"), str(src_file), target="native", mode="lib" if args.shared else "exe", output_path=None, release=args.release, codegen_options={"release": args.release})
        info = build_windows_binary(
            res_c.artifact.content,
            out_path,
            target=args.target,
            release=args.release,
            debug=args.debug,
            shared=args.shared,
            static_ucrt=getattr(args, "static_ucrt", False),
        )
        if args.json:
            print(json.dumps(info, indent=2))
        else:
            print(f"Built Windows binary {out_path} ({args.target}, {info['toolchain']}, {info['size_bytes']} bytes)")
        return 0

    ext_map = {"wasm": ".wasm", "cuda": ".cu", "rocm": ".hip", "llvm": ".ll"}
    native_ext = ".exe" if os.name == "nt" else ""
    ext = ext_map.get(args.target, ".so" if args.shared else native_ext)
    default_out = proj_dir / "target" / (src_file.stem + ext)
    out_path = Path(args.output) if args.output else default_out
    src_text = src_file.read_text(encoding="utf-8")
    # Incremental source-level cache (bypassed if file has local module imports)
    can_cache = ("use " not in src_text) and (not args.link_c)
    cache_dir = proj_dir / ".ail_cache"
    cache_key = hashlib.sha256(
        f"v2:{LANGUAGE_VERSION}:{args.target}:{args.release}:{args.debug}:{args.shared}:{src_text}".encode("utf-8")
    ).hexdigest()[:24]
    cached_art = cache_dir / f"src_{cache_key}.bin"
    if can_cache and cached_art.exists():
        t_c0 = time.perf_counter()
        out_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(cached_art, out_path)
        dt_ms = (time.perf_counter() - t_c0) * 1000.0
        sha = hashlib.sha256(out_path.read_bytes()).hexdigest()
        if args.json:
            print(json.dumps({
                "ok": True, "output": str(out_path), "target": args.target,
                "sha256": sha, "cached": True, "total_ms": round(dt_ms, 2),
                "timings_ms": {"cache_hit": round(dt_ms, 3)},
            }, indent=2))
        else:
            print(f"Built {out_path} ({args.target}, {dt_ms:.1f} ms, cached)")
        return 0

    res = pipe.compile_source(
        src_text,
        str(src_file),
        target=args.target,
        mode="lib" if args.shared else "exe",
        output_path=out_path,
        release=args.release,
        debug=args.debug,
        shared=args.shared,
        extra_c_files=args.link_c or [],
        codegen_options={"release": args.release},
    )
    if can_cache and out_path.exists():
        cache_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(out_path, cached_art)
    total_ms = sum(res.timings_ms.values())
    sha = hashlib.sha256(out_path.read_bytes()).hexdigest() if out_path.exists() else ""
    if args.json:
        print(json.dumps({
            "ok": True, "output": str(out_path), "target": args.target,
            "sha256": sha, "total_ms": round(total_ms, 2), "timings_ms": {k: round(v, 3) for k, v in res.timings_ms.items()},
        }, indent=2))
    else:
        print(f"Built {out_path} ({args.target}, {total_ms:.1f} ms)")
    return 0


def cmd_run(args: argparse.Namespace) -> int:
    src_file, proj_dir = _resolve_entry(args.file)
    pipe = CompilerPipeline(search_paths=dependency_search_paths(proj_dir))
    out_path = proj_dir / "target" / (src_file.stem + (".exe" if os.name == "nt" else ""))
    pipe.compile_source(src_file.read_text(encoding="utf-8"), str(src_file), target="native", mode="exe", output_path=out_path, release=args.release, codegen_options={"release": args.release})
    run_args = list(args.program_args or [])
    if run_args and run_args[0] == "--":
        run_args = run_args[1:]
    return subprocess.run([str(out_path)] + run_args).returncode


def cmd_check(args: argparse.Namespace) -> int:
    src_file, proj_dir = _resolve_entry(args.file)
    src = src_file.read_text(encoding="utf-8")
    sp = dependency_search_paths(proj_dir)
    compact = bool(getattr(args, "compact", False))
    if args.fix:
        res = fix_source(src, str(src_file), search_paths=sp)
        if res["changed"]:
            src_file.write_text(res["fixed_source"], encoding="utf-8")
        if args.json or compact:
            payload = {k: v for k, v in res.items() if k != "fixed_source"}
            print(json.dumps(payload, separators=(",", ":") if compact else None, indent=None if compact else 2))
        else:
            print(f"Fixed {len(res['fixes_applied'])} issue(s) in {src_file}; ok={res['ok']}")
        return 0 if bool(res.get("ok")) else 1
    res = check_source(src, str(src_file), search_paths=sp, compact=compact)
    if args.json or compact:
        if compact:
            print(json.dumps(res, separators=(",", ":")))
        else:
            print(json.dumps(res, indent=2))
    else:
        if res["ok"]:
            print(f"check ok: {src_file} ({res['check_ms']} ms)")
        else:
            for d in res["diagnostics"]:
                print(f"{d['span']['file']}:{d['span']['line']}:{d['span']['col']}: error[{d['code']}]: {d['message']}", file=sys.stderr)
    return 0 if bool(res.get("ok")) else 1


def cmd_fix(args: argparse.Namespace) -> int:
    src_file = Path(args.file).resolve()
    rounds = 12 if getattr(args, "all", False) else 8
    res = fix_source(src_file.read_text(encoding="utf-8"), str(src_file), search_paths=dependency_search_paths(src_file.parent), max_rounds=rounds)
    if res["changed"]:
        src_file.write_text(res["fixed_source"], encoding="utf-8")
    if args.json:
        print(json.dumps({k: v for k, v in res.items() if k != "fixed_source"}, separators=(",", ":")))
    else:
        print(f"Applied {len(res['fixes_applied'])} fix(es) to {src_file}; ok={res['ok']}")
    return 0 if bool(res.get("ok")) else 1


def cmd_map(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    compact = bool(getattr(args, "compact", False))
    m = map_project(target, compact=compact)
    if compact:
        print(json.dumps(m, separators=(",", ":")))
    else:
        print(json.dumps(m, indent=2))
    return 0


def cmd_query(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    res = query_symbol(target, args.symbol)
    print(json.dumps(res, separators=(",", ":")))
    return 0 if res.get("ok") else 1


def cmd_explain(args: argparse.Namespace) -> int:
    info = explain_error(args.code)
    if args.json:
        print(json.dumps(info, indent=2))
    else:
        if not info["ok"]:
            print(info["error"], file=sys.stderr)
            return 1
        print(f"[{info['code']}] {info['title']}\n\n{info['explanation']}\n\nFailing:\n{info['failing']}\n\nPassing:\n{info['passing']}")
    return 0 if info["ok"] else 1


def cmd_index(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    idx = index_project(target)
    print(json.dumps(idx, indent=2))
    return 0


def cmd_context(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    out = Path(args.output or "AIL.agent.md").resolve()
    p = generate_agent_context(target, out)
    print(f"Generated agent context -> {p}")
    return 0


def cmd_package(args: argparse.Namespace) -> int:
    proj = Path(args.path or ".").resolve()
    out_dir = Path(args.out).resolve() if args.out else (proj / "dist" / args.target)
    info = package_project(proj, args.target, out_dir, app_name=args.name or proj.name)
    if args.json:
        print(json.dumps(info, indent=2))
    else:
        print(f"Packaged {info['app_name']} for {args.target}: {len(info['artifacts'])} artifact(s) in {out_dir}")
    return 0


def cmd_bindgen(args: argparse.Namespace) -> int:
    in_path = Path(args.input).resolve()
    code = generate_bindings(in_path, abi=args.abi)
    if args.output:
        Path(args.output).write_text(code, encoding="utf-8")
        print(f"Generated bindings -> {args.output}")
    else:
        print(code)
    return 0


def cmd_service(args: argparse.Namespace) -> int:
    info = manage_windows_service(args.action, args.name, binary_path=args.bin)
    if args.json:
        print(json.dumps(info, indent=2))
    else:
        print(f"Windows service `{args.name}` ({args.action}): {info.get('windows_command', 'ok')}")
    return 0


def cmd_setup(args: argparse.Namespace) -> int:
    inc_dir, lib_file = ensure_runtime_built()
    payload = {"ok": True, "language_version": LANGUAGE_VERSION, "runtime_lib": str(lib_file), "include_dir": str(inc_dir), "windows_toolchain": detect_windows_toolchain()}
    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        print(f"AIL v{LANGUAGE_VERSION} setup complete: runtime built at {lib_file}")
    return 0


def cmd_verify(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    files = _find_ail_files(target)
    issues = []
    for f in files:
        src = f.read_text(encoding="utf-8")
        if format_source(src) != src:
            issues.append({"stage": "fmt", "file": str(f), "message": "File is not canonically formatted"})
        for w in lint_source(src, str(f)):
            issues.append({"stage": "lint", **w.to_dict()})
        chk = check_source(src, str(f), search_paths=dependency_search_paths(f.parent))
        if not chk["ok"]:
            for d in chk["diagnostics"]:
                issues.append({"stage": "check", **d})
    ok = len(issues) == 0
    payload = {"ok": ok, "files_checked": len(files), "issue_count": len(issues), "issues": issues}
    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        print(f"verify: {'PASS' if ok else 'FAIL'} ({len(files)} files, {len(issues)} issue(s))")
    return 0 if ok else 1


def cmd_refactor(args: argparse.Namespace) -> int:
    target = Path(args.path).resolve()
    res = refactor_rename(target, args.old, args.new, apply=not args.dry_run)
    if args.json:
        print(json.dumps(res, indent=2))
    else:
        print(res["diff"] or "No occurrences found.")
    return 0


def cmd_agents(args: argparse.Namespace) -> int:
    mgr = AgentLockManager(Path.cwd())
    if args.action == "status":
        res = mgr.status()
    elif args.action == "lock":
        res = mgr.lock_file(args.agent_id, args.file)
    elif args.action == "unlock":
        res = mgr.unlock_file(args.agent_id, args.file)
    else:
        res = {"ok": False, "error": f"Unknown agents action '{args.action}'"}
    print(json.dumps(res, indent=2))
    return 0 if res.get("ok") else 1


def cmd_test(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    files = _find_ail_files(target)
    pipe = CompilerPipeline(search_paths=dependency_search_paths(target if target.is_dir() else target.parent))
    results = []
    seed = 20261220 if args.repro is None else args.repro
    for f in files:
        src = f.read_text(encoding="utf-8")
        if "@test" not in src and "@prop" not in src:
            continue
        t0 = time.perf_counter()
        with tempfile.TemporaryDirectory(prefix="ail_test_") as td:
            exe = Path(td) / (f.stem + "_test" + (".exe" if os.name == "nt" else ""))
            pipe.compile_source(src, str(f), target="native", mode="test", output_path=exe)
            env = dict(os.environ)
            env["AIL_TEST_SEED"] = str(seed)
            proc = subprocess.run([str(exe)], capture_output=True, text=True, env=env)
            dt_ms = round((time.perf_counter() - t0) * 1000.0, 2)
            entry = {"file": str(f), "ok": proc.returncode == 0, "duration_ms": dt_ms, "stdout": proc.stdout, "stderr": proc.stderr}
            for err_line in proc.stderr.splitlines():
                err_line = err_line.strip()
                if err_line.startswith("{") and err_line.endswith("}"):
                    try:
                        parsed = json.loads(err_line)
                        if "contract_failure" in parsed:
                            entry["contract_failure"] = parsed["contract_failure"]
                        if "prop_failure" in parsed:
                            entry["prop_failure"] = parsed["prop_failure"]
                    except Exception:
                        pass
            results.append(entry)

            if args.snapshot:
                snap_path = f.with_suffix(".snap")
                if args.check:
                    expected = snap_path.read_text(encoding="utf-8") if snap_path.exists() else ""
                    if expected != proc.stdout:
                        results[-1]["ok"] = False
                        results[-1]["stderr"] += f"\nSnapshot mismatch for {snap_path}"
                else:
                    snap_path.write_text(proc.stdout, encoding="utf-8")

    all_ok = all(r["ok"] for r in results)
    passed_cnt = sum(1 for r in results if r["ok"])
    failed_cnt = sum(1 for r in results if not r["ok"])
    total_ms = round(sum(r["duration_ms"] for r in results), 2)
    if args.format == "json" or args.json:
        print(json.dumps({"ok": all_ok, "passed": passed_cnt, "failed": failed_cnt, "duration_ms": total_ms, "seed": seed, "repro_cmd": f"ail test {args.path or '.'} --repro {seed}", "tests": results}, indent=2))
    elif args.format == "tap":
        print(f"TAP version 14\n1..{len(results)}")
        for idx, r in enumerate(results, 1):
            print(f"{'ok' if r['ok'] else 'not ok'} {idx} - {r['file']} ({r['duration_ms']} ms)")
    else:
        if not results:
            print("No @test functions found.")
        for r in results:
            print(r["stdout"], end="")
            if not r["ok"]:
                print(r["stderr"], file=sys.stderr)
    return 0 if all_ok else 1


def cmd_bench(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    files = _find_ail_files(target)
    pipe = CompilerPipeline(search_paths=dependency_search_paths(target if target.is_dir() else target.parent))
    ran = 0
    for f in files:
        src = f.read_text(encoding="utf-8")
        if "@bench" not in src:
            continue
        with tempfile.TemporaryDirectory(prefix="ail_bench_") as td:
            exe = Path(td) / (f.stem + "_bench" + (".exe" if os.name == "nt" else ""))
            pipe.compile_source(src, str(f), target="native", mode="bench", output_path=exe, release=True)
            proc = subprocess.run([str(exe)])
            if proc.returncode != 0:
                return proc.returncode
            ran += 1
    if ran == 0:
        print("No @bench functions found.")
    return 0


def cmd_fmt(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    files = _find_ail_files(target)
    dirty = 0
    for f in files:
        orig = f.read_text(encoding="utf-8")
        formatted = format_source(orig)
        if orig != formatted:
            dirty += 1
            if args.check:
                print(f"Needs formatting: {f}")
            else:
                f.write_text(formatted, encoding="utf-8")
                print(f"Formatted: {f}")
    return 1 if (args.check and dirty > 0) else 0


def cmd_lint(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    files = _find_ail_files(target)
    diags = []
    for f in files:
        diags.extend(lint_source(f.read_text(encoding="utf-8"), str(f)))
    if args.json:
        print(json.dumps({"ok": len(diags) == 0, "warnings": [d.to_dict() for d in diags]}, indent=2))
    else:
        for d in diags:
            print(d.format())
        if not diags:
            print(f"Linted {len(files)} file(s): 0 warnings.")
    return 0


def cmd_add(args: argparse.Namespace) -> int:
    dest = add_dependency(Path.cwd(), args.package, version=args.version, registry_dir=Path(args.registry) if args.registry else None)
    print(f"Added dependency '{args.package}' -> {dest}")
    return 0


def cmd_publish(args: argparse.Namespace) -> int:
    meta = publish_package(Path.cwd(), registry_dir=Path(args.registry) if args.registry else None)
    print(f"Published {meta['name']}@{meta['version']} (sha256: {meta['sha256'][:16]}...)")
    return 0


def cmd_doc(args: argparse.Namespace) -> int:
    target = Path(args.path or ".").resolve()
    idx = generate_docs(_find_ail_files(target), Path(args.output or "target/doc").resolve(), title=args.title or "AIL API Documentation")
    print(f"Generated documentation -> {idx}")
    return 0


def cmd_debug(args: argparse.Namespace) -> int:
    src_file, proj_dir = _resolve_entry(args.file)
    pipe = CompilerPipeline(search_paths=dependency_search_paths(proj_dir))
    out_path = proj_dir / "target" / (src_file.stem + "_debug" + (".exe" if os.name == "nt" else ""))
    pipe.compile_source(src_file.read_text(encoding="utf-8"), str(src_file), output_path=out_path, debug=True)
    print(f"Built debug binary with DWARF symbols (-g -O0): {out_path}")
    return 0


def cmd_profile(args: argparse.Namespace) -> int:
    src_file, proj_dir = _resolve_entry(args.file)
    pipe = CompilerPipeline(search_paths=dependency_search_paths(proj_dir))
    out_path = proj_dir / "target" / (src_file.stem + "_prof" + (".exe" if os.name == "nt" else ""))
    res = pipe.compile_source(src_file.read_text(encoding="utf-8"), str(src_file), output_path=out_path, release=True)
    t0 = time.perf_counter()
    proc = subprocess.run([str(out_path)], capture_output=True, text=True)
    wall_ms = (time.perf_counter() - t0) * 1000.0
    print("=== AIL Profile Report ===")
    print("Compile stages (ms):", {k: round(v, 3) for k, v in res.timings_ms.items()})
    print("MIR pass stats:", res.mir.pass_stats)
    print(f"Execution wall time: {wall_ms:.3f} ms (exit code {proc.returncode})")
    if proc.stdout:
        print(proc.stdout.rstrip())
    return proc.returncode


def cmd_info(args: argparse.Namespace) -> int:
    pipe = CompilerPipeline()
    if args.json:
        print(json.dumps({
            "language_version": LANGUAGE_VERSION,
            "api_version": API_VERSION,
            "passes": pipe.passes.list_passes(),
            "backends": pipe.backends.list_backends(),
            "macros": pipe.macros.list_macros(),
        }, indent=2))
    else:
        print(f"AIL Language Version: {LANGUAGE_VERSION}")
        print(f"Compiler API Version: {API_VERSION}")
        print(f"Registered MIR Passes: {', '.join(pipe.passes.list_passes())}")
        print(f"Registered Backends:   {', '.join(pipe.backends.list_backends())}")
        print(f"Registered Macros:     {', '.join(pipe.macros.list_macros())}")
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(prog="ail", description=f"AIL v{LANGUAGE_VERSION} Agent-Native Programming Language Toolchain")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("new"); p.add_argument("name"); p.add_argument("--lib", action="store_true"); p.set_defaults(func=cmd_new)

    p = sub.add_parser("build")
    p.add_argument("file", nargs="?")
    p.add_argument("--release", action="store_true")
    p.add_argument("--debug", action="store_true")
    p.add_argument("--shared", action="store_true")
    p.add_argument("--locked", action="store_true")
    p.add_argument("--json", action="store_true")
    p.add_argument("--target", default="native", choices=["native", "wasm", "cuda", "rocm", "llvm", "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc", "x86_64-pc-windows-gnu", "i686-pc-windows-msvc"])
    p.add_argument("--static-ucrt", action="store_true")
    p.add_argument("--link-c", action="append")
    p.add_argument("-o", "--output")
    p.set_defaults(func=cmd_build)

    p = sub.add_parser("run"); p.add_argument("file", nargs="?"); p.add_argument("--release", action="store_true"); p.add_argument("program_args", nargs=argparse.REMAINDER); p.set_defaults(func=cmd_run)
    p = sub.add_parser("check"); p.add_argument("file", nargs="?"); p.add_argument("--fix", action="store_true"); p.add_argument("--json", action="store_true"); p.add_argument("--compact", action="store_true"); p.set_defaults(func=cmd_check)
    p = sub.add_parser("fix"); p.add_argument("file"); p.add_argument("--all", action="store_true"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_fix)
    p = sub.add_parser("explain"); p.add_argument("code"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_explain)
    p = sub.add_parser("index"); p.add_argument("path", nargs="?"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_index)
    p = sub.add_parser("map"); p.add_argument("path", nargs="?"); p.add_argument("--compact", action="store_true"); p.set_defaults(func=cmd_map)
    p = sub.add_parser("query"); p.add_argument("symbol"); p.add_argument("path", nargs="?"); p.set_defaults(func=cmd_query)
    p = sub.add_parser("context"); p.add_argument("path", nargs="?"); p.add_argument("-o", "--output"); p.set_defaults(func=cmd_context)
    p = sub.add_parser("verify"); p.add_argument("path", nargs="?"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_verify)
    p = sub.add_parser("setup"); p.add_argument("--target", default="native"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_setup)

    p = sub.add_parser("package")
    p.add_argument("path", nargs="?")
    p.add_argument("--target", required=True, choices=["windows", "macos", "linux", "ios", "android", "web", "server"])
    p.add_argument("--out"); p.add_argument("--name"); p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_package)

    p = sub.add_parser("bindgen")
    p.add_argument("input")
    p.add_argument("--abi", default="auto", choices=["auto", "win32", "com", "winrt", "objc", "jni", "C"])
    p.add_argument("-o", "--output")
    p.set_defaults(func=cmd_bindgen)

    p = sub.add_parser("service")
    p.add_argument("action", choices=["install", "start", "stop", "uninstall"])
    p.add_argument("name"); p.add_argument("--bin"); p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_service)

    p = sub.add_parser("refactor")
    p.add_argument("action", choices=["rename"])
    p.add_argument("path"); p.add_argument("old"); p.add_argument("new")
    p.add_argument("--dry-run", action="store_true"); p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_refactor)

    p = sub.add_parser("agents")
    p.add_argument("action", choices=["status", "lock", "unlock"])
    p.add_argument("agent_id", nargs="?"); p.add_argument("file", nargs="?")
    p.set_defaults(func=cmd_agents)

    p = sub.add_parser("test")
    p.add_argument("path", nargs="?")
    p.add_argument("--format", default="text", choices=["text", "json", "tap"])
    p.add_argument("--json", action="store_true")
    p.add_argument("--snapshot", action="store_true")
    p.add_argument("--check", action="store_true")
    p.add_argument("--repro", type=int)
    p.set_defaults(func=cmd_test)

    p = sub.add_parser("bench"); p.add_argument("path", nargs="?"); p.set_defaults(func=cmd_bench)
    p = sub.add_parser("fmt"); p.add_argument("path", nargs="?"); p.add_argument("--check", action="store_true"); p.set_defaults(func=cmd_fmt)
    p = sub.add_parser("lint"); p.add_argument("path", nargs="?"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_lint)
    p = sub.add_parser("add"); p.add_argument("package"); p.add_argument("--version"); p.add_argument("--registry"); p.set_defaults(func=cmd_add)
    p = sub.add_parser("publish"); p.add_argument("--registry"); p.set_defaults(func=cmd_publish)
    p = sub.add_parser("doc"); p.add_argument("path", nargs="?"); p.add_argument("-o", "--output"); p.add_argument("--title"); p.set_defaults(func=cmd_doc)
    p = sub.add_parser("repl"); p.set_defaults(func=lambda _a: (run_repl() or 0))
    p = sub.add_parser("lsp"); p.set_defaults(func=lambda _a: (run_lsp_stdio() or 0))
    p = sub.add_parser("debug"); p.add_argument("file", nargs="?"); p.set_defaults(func=cmd_debug)
    p = sub.add_parser("profile"); p.add_argument("file", nargs="?"); p.set_defaults(func=cmd_profile)
    p = sub.add_parser("info"); p.add_argument("--json", action="store_true"); p.set_defaults(func=cmd_info)

    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except CompileError as e:
        if getattr(args, "json", False):
            print(json.dumps(e.to_json_dict(), indent=2))
        else:
            print(str(e), file=sys.stderr)
        return 1
    except Exception as e:
        if getattr(args, "json", False):
            print(json.dumps({"ok": False, "error": str(e)}, indent=2))
        else:
            print(f"error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
