#!/usr/bin/env python3
"""Agent repair-loop benchmark harness (skeleton, deterministic).

Measures, per seeded multi-file task: turns-to-green and the diagnostic
token budget an agent would spend reading compiler feedback each turn
(compact JSON vs diagnostics JSON v1), under three repairers:

  replay   (default) apply the task's step1/, step2/, ... snapshots in
           order. This is a *scripted baseline*, not an LLM result: it
           measures the harness + diagnostic cost of a known-good
           2-turn repair path, nothing about model ability.
  ail-fix  run `ailc-rs fix --all` on every .ail file each turn.
           Measures how far deterministic auto-fix alone gets.
  cmd      external repairer: --repairer-cmd '...' run with cwd=task
           dir and $AIL_DIAG_JSON pointing at the latest diagnostics
           v1 file; it must edit files in place. Use this to plug in
           a real agent. Non-zero exit = repairer gave up.

Also captures equivalent broken Rust/C diagnostic sizes (rustc/gcc if
present) for an honest token comparison on one matched error pair.

Usage (from a clean clone):
  sh ailc-rs/build.sh
  python3 benchmarks/agent_repair/run.py [--repairer replay|ail-fix|cmd]
      [--repairer-cmd '...'] [--max-turns 6] [--out results.json]

Token counts use the repo's BPE-proxy regex tokenizer
([A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\\sA-Za-z0-9_]+) plus chars/4.
They are estimates, labeled as such; no tiktoken dependency.
"""
import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
BIN = os.path.join(ROOT, "ailc-rs", "target", "ailc-rs")
TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+")


def tokens(text):
    return {"proxy_tokens": len(TOKEN_RE.findall(text)),
            "chars": len(text), "chars_div4": round(len(text) / 4, 1)}


def run_check(workdir):
    """One diagnostic round: compact + v1 forms of the same check."""
    main = os.path.join(workdir, "main.ail")
    compact = subprocess.run([BIN, "check", "--compact-json", main],
                             capture_output=True, text=True, timeout=120)
    v1 = subprocess.run([BIN, "check", "--diag-json", main],
                        capture_output=True, text=True, timeout=120)
    codes = []
    try:
        codes = [d["code"] for d in json.loads(v1.stdout)["diagnostics"]]
    except Exception:
        pass
    return {
        "green": compact.returncode == 0,
        "codes": codes,
        "compact": tokens(compact.stdout.strip()),
        "v1": tokens(v1.stdout.strip()),
        "v1_text": v1.stdout.strip(),
    }


def copy_tree(src, dst):
    for name in os.listdir(src):
        if name.endswith(".ail"):
            shutil.copy(os.path.join(src, name), os.path.join(dst, name))


def repair_turn(task_dir, workdir, turn, mode, cmd, diag_file):
    """Apply one repair turn; return False if the repairer gave up."""
    if mode == "replay":
        step = os.path.join(task_dir, f"step{turn}")
        if not os.path.isdir(step):
            return False
        copy_tree(step, workdir)
        return True
    if mode == "ail-fix":
        changed = False
        for name in sorted(os.listdir(workdir)):
            if name.endswith(".ail"):
                path = os.path.join(workdir, name)
                before = open(path).read()
                subprocess.run([BIN, "fix", "--all", path],
                               capture_output=True, text=True, timeout=120)
                changed = changed or open(path).read() != before
        return changed
    if mode == "cmd":
        env = dict(os.environ, AIL_DIAG_JSON=diag_file, AIL_TURN=str(turn))
        p = subprocess.run(cmd, shell=True, cwd=workdir, env=env,
                           capture_output=True, text=True, timeout=600)
        return p.returncode == 0
    raise ValueError(mode)


def run_task(task_dir, mode, cmd, max_turns):
    name = os.path.basename(task_dir)
    with tempfile.TemporaryDirectory() as workdir:
        copy_tree(os.path.join(task_dir, "broken"), workdir)
        diag_file = os.path.join(workdir, "diagnostics.json")
        turns = []
        green = False
        for turn in range(0, max_turns + 1):
            t0 = time.time()
            chk = run_check(workdir)
            entry = {"turn": turn, "green": chk["green"], "codes": chk["codes"],
                     "compact": chk["compact"], "v1": chk["v1"],
                     "check_ms": round((time.time() - t0) * 1000, 1)}
            turns.append(entry)
            with open(diag_file, "w") as f:
                f.write(chk["v1_text"])
            if chk["green"]:
                green = True
                break
            if turn == max_turns:
                break
            if not repair_turn(task_dir, workdir, turn + 1, mode, cmd, diag_file):
                break
        return {
            "task": name,
            "repairer": mode,
            "green": green,
            "turns_to_green": (len(turns) - 1) if green else None,
            "diagnostic_budget": {
                "compact_proxy_tokens": sum(t["compact"]["proxy_tokens"] for t in turns),
                "v1_proxy_tokens": sum(t["v1"]["proxy_tokens"] for t in turns),
                "compact_chars": sum(t["compact"]["chars"] for t in turns),
                "v1_chars": sum(t["v1"]["chars"] for t in turns),
            },
            "turns": turns,
        }


def diag_comparison():
    """Matched undefined-fn + type errors in AIL vs Rust vs C."""
    out = {}
    snippets = {
        "ail": ("main.ail",
                "fn main() -> i64 {\n    let n: i64 = \"42\";\n"
                "    println(missing_fn(n));\n    return 0;\n}\n",
                [BIN, "check", "--compact-json", "{f}"]),
        "ail_v1": ("main.ail",
                   "fn main() -> i64 {\n    let n: i64 = \"42\";\n"
                   "    println(missing_fn(n));\n    return 0;\n}\n",
                   [BIN, "check", "--diag-json", "{f}"]),
        "rust": ("main.rs",
                 "fn main() {\n    let n: i64 = \"42\";\n"
                 "    println!(\"{}\", missing_fn(n));\n}\n",
                 ["rustc", "--edition=2021", "{f}", "-o", "{o}"]),
        "c": ("main.c",
              "#include <stdio.h>\nint main(void) {\n    long n = \"42\";\n"
              "    printf(\"%ld\\n\", missing_fn(n));\n    return 0;\n}\n",
              ["cc", "-std=c11", "-Wall", "-Wextra", "{f}", "-o", "{o}"]),
    }
    with tempfile.TemporaryDirectory() as tmp:
        for lang, (fname, src, argv) in snippets.items():
            if shutil.which(argv[0]) is None and not os.path.exists(argv[0]):
                out[lang] = {"available": False}
                continue
            path = os.path.join(tmp, fname)
            with open(path, "w") as f:
                f.write(src)
            cmd = [a.format(f=path, o=os.path.join(tmp, "out")) for a in argv]
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
            text = (p.stdout + p.stderr).strip()
            out[lang] = {"available": True, "exit": p.returncode,
                         **tokens(text)}
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repairer", choices=["replay", "ail-fix", "cmd"],
                    default="replay")
    ap.add_argument("--repairer-cmd", default="")
    ap.add_argument("--max-turns", type=int, default=6)
    ap.add_argument("--out", default=os.path.join(HERE, "results.json"))
    args = ap.parse_args()
    if args.repairer == "cmd" and not args.repairer_cmd:
        ap.error("--repairer cmd requires --repairer-cmd")
    if not os.path.exists(BIN):
        print("build first: sh ailc-rs/build.sh", file=sys.stderr)
        return 2
    tasks = sorted(
        os.path.join(HERE, "tasks", d)
        for d in os.listdir(os.path.join(HERE, "tasks"))
        if os.path.isdir(os.path.join(HERE, "tasks", d, "broken")))
    results = [run_task(t, args.repairer, args.repairer_cmd, args.max_turns)
               for t in tasks]
    report = {
        "schema": "ail-agent-repair-benchmark",
        "version": 1,
        "generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "environment": {"platform": platform.platform(),
                        "python": platform.python_version()},
        "repairer": args.repairer,
        "honesty": [
            "replay is a scripted known-good repair path, not an LLM result",
            "token counts are BPE-proxy estimates, not tiktoken",
            "green = `ailc-rs check` passes; programs are not executed",
            "diagnostics v1 costs more tokens than compact by design "
            "(stable schema + example); compact remains the agent default",
            "AIL also costs one AIL_SPEC_MINI.md injection (~650 proxy "
            "tokens) that Rust/C do not; amortized only over a session",
        ],
        "tasks": results,
        "summary": {
            "tasks": len(results),
            "green": sum(1 for r in results if r["green"]),
            "mean_turns_to_green": (
                round(sum(r["turns_to_green"] for r in results if r["green"])
                      / max(1, sum(1 for r in results if r["green"])), 2)),
        },
        "diagnostic_comparison": diag_comparison(),
    }
    with open(args.out, "w") as f:
        json.dump(report, f, indent=2)
        f.write("\n")
    for r in results:
        print(f"{r['task']}: green={r['green']} "
              f"turns_to_green={r['turns_to_green']} "
              f"diag_tokens compact={r['diagnostic_budget']['compact_proxy_tokens']} "
              f"v1={r['diagnostic_budget']['v1_proxy_tokens']}")
    print("diagnostic comparison:",
          {k: v.get("proxy_tokens", "unavailable")
           for k, v in report["diagnostic_comparison"].items()})
    print(f"wrote {args.out}")
    return 0 if report["summary"]["green"] == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
