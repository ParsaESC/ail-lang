#!/usr/bin/env python3
"""
AIL Cross-Platform Release Gate Script (`scripts/verify_release.py`).

Zero-dependency verification of:
  1. Zero stray build artifacts (.a, .o, .exe, .rlib, .so, .dll, .dylib, .pyc,
     target/, dist/, .ail_cache/, __pycache__/, node_modules/).
  2. `AIL_SPEC_MINI.md` strictly < 650 tokens (`chars/4 < 650` and BPE-proxy < 650).
  3. `LANGUAGE_VERSION` matches `GAPS.md` header, `AIL_SPEC_MINI.md`, and CLI.
  4. All 3 `apps/` (`kv_server`, `log_analyzer`, `mlp_trainer`) compile cleanly
     under Python `ailc` (and `ailc-rs` when built).
  5. Full `unittest` discovery count reported accurately (and optionally executed).

Usage:
  PYTHONDONTWRITEBYTECODE=1 python3 scripts/verify_release.py [--allow-ailc-rs-target] [--skip-tests] [--tarball PATH] [--json]
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from typing import Dict, List

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

EXCLUDED_DIRS = {
    "target", "dist", ".ail_cache", "__pycache__", "node_modules",
    ".pytest_cache", ".mypy_cache",
}
EXCLUDED_EXTS = {
    ".a", ".o", ".exe", ".rlib", ".so", ".dll", ".dylib", ".pyc", ".pyo", ".d",
}
TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+")
APPS = ("kv_server", "log_analyzer", "mlp_trainer")


def check_artifacts(allow_ailc_rs_target: bool = False) -> List[str]:
    stray: List[str] = []
    for dirpath, dirnames, filenames in os.walk(ROOT):
        rel_dir = Path(dirpath).relative_to(ROOT)
        if ".git" in rel_dir.parts:
            dirnames[:] = []
            continue
        for d in list(dirnames):
            rel = (rel_dir / d).as_posix()
            if d in EXCLUDED_DIRS:
                if allow_ailc_rs_target and rel == "ailc-rs/target":
                    dirnames.remove(d)
                    continue
                stray.append(f"dir:{rel}")
                dirnames.remove(d)
        for f in filenames:
            p = Path(dirpath) / f
            rel = p.relative_to(ROOT).as_posix()
            if p.suffix.lower() in EXCLUDED_EXTS:
                stray.append(f"file:{rel}")
    return stray


def check_tarball(tar_path: Path, expected_version: str) -> List[str]:
    issues: List[str] = []
    root_prefix = f"ail-lang-v{expected_version}/"
    with tarfile.open(tar_path, "r:gz") as tf:
        for m in tf.getmembers():
            if not m.name.startswith(root_prefix):
                issues.append(f"bad_root:{m.name}")
            parts = set(m.name.split("/"))
            if parts & EXCLUDED_DIRS:
                issues.append(f"excluded_dir:{m.name}")
            if Path(m.name).suffix.lower() in EXCLUDED_EXTS:
                issues.append(f"excluded_ext:{m.name}")
            if m.isfile():
                fh = tf.extractfile(m)
                if fh is not None and fh.read(4) == b"\x7fELF":
                    issues.append(f"elf_binary:{m.name}")
    return issues


def check_spec_mini() -> Dict:
    text = (ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8")
    chars_div_4 = len(text) / 4.0
    bpe_proxy = len(TOKEN_RE.findall(text))
    return {
        "chars": len(text),
        "chars_div_4": round(chars_div_4, 2),
        "bpe_proxy_tokens": bpe_proxy,
        "ok": chars_div_4 < 650.0 and bpe_proxy < 650,
    }


def check_versions() -> Dict:
    from ailc.api import LANGUAGE_VERSION

    gaps_first = (ROOT / "GAPS.md").read_text(encoding="utf-8").splitlines()[0]
    mini_first = (ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8").splitlines()[0]

    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    cli_proc = subprocess.run(
        [sys.executable, "-B", "-m", "ailc.cli", "info"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        env=env,
    )
    cli_out = (cli_proc.stdout + cli_proc.stderr).strip()

    gaps_ok = f"v{LANGUAGE_VERSION}" in gaps_first
    mini_ok = LANGUAGE_VERSION in mini_first
    cli_ok = LANGUAGE_VERSION in cli_out
    return {
        "language_version": LANGUAGE_VERSION,
        "gaps_header": gaps_first,
        "gaps_ok": gaps_ok,
        "spec_mini_header": mini_first,
        "spec_mini_ok": mini_ok,
        "cli_output": cli_out,
        "cli_ok": cli_ok,
        "ok": gaps_ok and mini_ok and cli_ok,
    }


def check_apps_compile() -> Dict:
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    ailc_rs = ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")
    has_rs = ailc_rs.is_file()
    results: Dict[str, Dict] = {}
    all_ok = True
    with tempfile.TemporaryDirectory(prefix="ail_verify_apps_") as td:
        for app in APPS:
            src = ROOT / "apps" / app / "src" / "main.ail"
            py_out = Path(td) / f"{app}_py"
            r_py = subprocess.run(
                [sys.executable, "-B", "-m", "ailc.cli", "build", str(src), "-o", str(py_out)],
                cwd=ROOT,
                capture_output=True,
                text=True,
                env=env,
            )
            entry = {"py_build_ok": r_py.returncode == 0}
            if r_py.returncode != 0:
                entry["py_err"] = (r_py.stderr or r_py.stdout)[:240]
                all_ok = False
            if has_rs:
                rs_out = Path(td) / f"{app}_rs"
                r_rs = subprocess.run(
                    [str(ailc_rs), "build", str(src), "-o", str(rs_out)],
                    cwd=ROOT,
                    capture_output=True,
                    text=True,
                    env=env,
                )
                entry["rs_build_ok"] = r_rs.returncode == 0
                if r_rs.returncode != 0:
                    entry["rs_err"] = (r_rs.stderr or r_rs.stdout)[:240]
                    all_ok = False
            results[app] = entry
    return {"ok": all_ok, "ailc_rs_checked": has_rs, "apps": results}


def discover_and_optionally_run_tests(skip_run: bool) -> Dict:
    loader = unittest.TestLoader()
    suite = loader.discover(str(ROOT / "tests"))
    discovered = suite.countTestCases()
    if skip_run:
        return {"discovered": discovered, "ran": False, "ok": discovered > 0}
    env = dict(os.environ)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    proc = subprocess.run(
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        env=env,
    )
    return {
        "discovered": discovered,
        "ran": True,
        "returncode": proc.returncode,
        "ok": proc.returncode == 0,
        "tail": (proc.stderr or proc.stdout).strip().splitlines()[-3:],
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="AIL cross-platform release gate verifier")
    ap.add_argument("--allow-ailc-rs-target", action="store_true")
    ap.add_argument("--skip-tests", action="store_true")
    ap.add_argument("--tarball", type=Path, default=None)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    stray = check_artifacts(allow_ailc_rs_target=args.allow_ailc_rs_target)
    spec = check_spec_mini()
    ver = check_versions()
    apps = check_apps_compile()
    tests = discover_and_optionally_run_tests(skip_run=args.skip_tests)

    tar_issues: List[str] = []
    if args.tarball is not None:
        tar_issues = check_tarball(args.tarball, ver["language_version"])

    overall_ok = (
        len(stray) == 0
        and len(tar_issues) == 0
        and spec["ok"]
        and ver["ok"]
        and apps["ok"]
        and tests["ok"]
    )
    report = {
        "ok": overall_ok,
        "stray_artifacts": stray,
        "tarball_issues": tar_issues,
        "spec_mini": spec,
        "versions": ver,
        "apps": apps,
        "tests": tests,
    }
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(f"AIL Release Gate (v{ver['language_version']}): {'PASS' if overall_ok else 'FAIL'}")
        print(f"  stray_artifacts : {len(stray)}" + (f" ({stray[:5]})" if stray else ""))
        print(f"  spec_mini       : {spec['chars']} chars, chars/4={spec['chars_div_4']}, bpe={spec['bpe_proxy_tokens']} (< 650: {spec['ok']})")
        print(f"  version_sync    : {ver['ok']} (GAPS={ver['gaps_ok']}, SPEC_MINI={ver['spec_mini_ok']}, CLI={ver['cli_ok']})")
        print(f"  apps_compile    : {apps['ok']} (ailc_rs_checked={apps['ailc_rs_checked']})")
        if not apps["ok"]:
            for app_name, detail in apps["apps"].items():
                if not detail.get("py_build_ok", True) or not detail.get("rs_build_ok", True):
                    print(f"    app_error[{app_name}]: {detail}")
        print(f"  tests_discovered: {tests['discovered']} (ran={tests['ran']}, ok={tests['ok']})")
        if args.tarball is not None:
            print(f"  tarball_audit   : {len(tar_issues)} issues ({args.tarball.name})")
    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
