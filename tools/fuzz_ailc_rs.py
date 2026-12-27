#!/usr/bin/env python3
"""
AIL v4.17.0 Deterministic Mutation & Structure-Aware Fuzz Suite (`tools/fuzz_ailc_rs.py`).

Exercises:
  1. Lexer & Parser hostile inputs (f-strings, malformed UTF-8, embedded NUL/control
     bytes, huge numeric literals, unterminated comments/strings, deep nesting).
  2. Full `ailc-rs` pipeline (lex -> parse -> arity -> typeck -> borrow -> codegen)
     on structure-aware and byte/token-mutated corpus from `examples/`, `apps/`, `stdlib/`,
     plus `ailc-rs fix` on mutated programs.
  3. `ailc-rs mcp` & `ailc-rs lsp` on truncated/corrupted JSON-RPC frames & deep JSON.
  4. `std::json` C11 runtime (`ail_runtime.c`) under ASan/LSan/UBSan on hostile/deep JSON.

Usage:
  python3 tools/fuzz_ailc_rs.py [--seed 4170] [--count 60000] [--json]
"""
from __future__ import annotations

import argparse
import json
import os
import random
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Dict, List, Tuple

ROOT = Path(__file__).resolve().parent.parent
AILC_RS = ROOT / "ailc-rs" / "target" / "ailc-rs"
RUNTIME_C = ROOT / "runtime" / "src" / "ail_runtime.c"
RUNTIME_INC = ROOT / "runtime" / "include"

KEYWORDS = [
    "fn", "let", "mut", "struct", "enum", "trait", "impl", "use", "pub",
    "return", "if", "else", "while", "for", "in", "loop", "match", "break",
    "continue", "true", "false", "async", "await", "spawn", "as", "const",
    "i64", "f64", "bool", "str", "VecI64", "MapI64", "Tensor", "Option", "Result",
]
OPS = [
    "(", ")", "{", "}", "[", "]", "<", ">", ";", ":", "::", ",", ".", "..",
    "..=", "->", "=>", "+", "-", "*", "/", "%", "=", "==", "!=", "<=", ">=",
    "&&", "||", "!", "&", "&mut", "?", "@", "<<<", ">>>", "|", "^", "~",
]


def load_seed_corpus() -> List[str]:
    corpus: List[str] = []
    for pat in ("examples/*.ail", "apps/*/src/*.ail", "stdlib/*.ail"):
        for p in sorted(ROOT.glob(pat)):
            try:
                txt = p.read_text(encoding="utf-8")
                if txt.strip():
                    corpus.append(txt)
            except OSError:
                pass
    if not corpus:
        corpus.append("fn main() -> i64 { return 0; }\n")
    return corpus


def gen_hostile_lex_parse_cases(rng: random.Random, count: int) -> List[bytes]:
    cases: List[bytes] = [
        # Deterministic boundary & depth-cap attacks
        b"",
        b"\x00\x00\x00",
        b"\xef\xbb\xbffn main() -> i64 { return 0; }\n",
        b"\xff\xfe\xfd\x80\x81fn main() {}",
        b"fn main() -> i64 { let x = +\xf0\x9f\x9a\x80; return 0; }\n",
        b"fn main() -> i64 { let s = \"\xf0\x9f\x9a\x80\xe2\x82\xac\"; return 0; }\n",
        ("fn main() -> i64 { return " + "(" * 160 + "1" + ")" * 160 + "; }\n").encode(),
        ("fn main() -> i64 { " + "if true { " * 150 + "return 1; " + "} " * 150 + "return 0; }\n").encode(),
        ("fn main() -> i64 { return " + "-" * 160 + "1; }\n").encode(),
        ("fn main() -> i64 { let s = " + 'f"{' + 'f\\"{' * 20 + '1' + '}\\"' * 20 + '}"' + "; return 0; }\n").encode(),
        ("fn main() -> i64 { let x = " + "9" * 500 + "; return x; }\n").encode(),
        ("fn main() -> i64 { let x = 0x" + "F" * 400 + "; return x; }\n").encode(),
        ("fn main() -> f64 { let x = 1e9999999999; return x; }\n").encode(),
        b'fn main() { let s = "unterminated string\n',
        b'fn main() { let s = f"unterminated {x + 1\n',
        b'fn main() { /* unterminated block comment\n',
        b'fn main() { let x = 1;\x00 let y = 2; }\n',
        ("fn f(x: " + "fn(" * 150 + "i64" + ")" * 150 + ") {}\n").encode(),
    ]
    while len(cases) < count:
        kind = rng.randrange(8)
        if kind == 0:
            # Random token soup
            n = rng.randint(1, 35)
            toks = []
            for _ in range(n):
                r = rng.randrange(5)
                if r == 0:
                    toks.append(rng.choice(KEYWORDS))
                elif r == 1:
                    toks.append(rng.choice(OPS))
                elif r == 2:
                    toks.append(str(rng.randint(0, 10**18)))
                elif r == 3:
                    toks.append(f'"s{rng.randrange(100)}"')
                else:
                    toks.append(f'f"v={{{rng.choice(["x", "1+2", "a.b()", ""])}}}"')
            cases.append((" ".join(toks)).encode("utf-8"))
        elif kind == 1:
            # Deep random nesting
            d = rng.randint(5, 160)
            op, cl = rng.choice([("(", ")"), ("{", "}"), ("[", "]"), ("if true {", "}")])
            cases.append((f"fn main() {{ {op * d} 1 {cl * d} }}").encode("utf-8"))
        elif kind == 2:
            # Hostile f-strings
            d = rng.randint(1, 22)
            body = "{" * d + "x" + "}" * rng.randint(0, d + 2)
            cases.append(f'fn main() {{ let s = f"{body}"; }}'.encode("utf-8"))
        elif kind == 3:
            # Malformed UTF-8 / control / NUL bytes
            raw = bytearray(rng.getrandbits(8) for _ in range(rng.randint(1, 64)))
            cases.append(bytes(raw))
        elif kind == 4:
            # Huge/malformed numeric literals
            pref = rng.choice(["", "0x", "0X", "-", "0.", "1e", "1e+", "1e-"])
            digits = "".join(rng.choice("0123456789_abcdefg.") for _ in range(rng.randint(1, 80)))
            cases.append(f"fn main() {{ let n = {pref}{digits}; }}".encode("utf-8"))
        elif kind == 5:
            # Multi-byte UTF-8 mixed with operators
            u = rng.choice(["€", "🚀", "λ", "中", "é", "\u0000", "\u0007", "\u001b"])
            op = rng.choice(OPS)
            cases.append(f"fn main() {{ let x = {op}{u}{op}; }}".encode("utf-8"))
        elif kind == 6:
            # Unterminated strings / comments / escapes
            frag = rng.choice([
                '"abc\\', 'f"{a', '/* * / *', '/// doc\nfn ', '"\\0\\n\\x\\"', 'f"{{{{{{"',
            ])
            cases.append(f"fn main() {{ {frag}".encode("utf-8"))
        else:
            # Synthetic mini-program with random types/structs/match
            a = rng.choice(["i64", "f64", "str", "bool", "VecI64", "UnknownT"])
            b = rng.choice(["1", '"hi"', "true", "3.14", "x", "(1, 2)", "[1, 2]"])
            cases.append(
                f"struct S {{ a: {a} }}\nfn main() -> {a} {{ let mut x: {a} = {b}; return x; }}\n".encode("utf-8")
            )
    return cases[:count]


def mutate_program(rng: random.Random, src: str) -> bytes:
    lines = src.splitlines()
    if not lines:
        return src.encode("utf-8")
    mode = rng.randrange(6)
    if mode == 0:
        # Delete/duplicate/swap lines
        out = list(lines)
        for _ in range(rng.randint(1, 3)):
            if not out:
                break
            op = rng.randrange(3)
            idx = rng.randrange(len(out))
            if op == 0:
                out.pop(idx)
            elif op == 1:
                out.insert(idx, out[idx])
            else:
                j = rng.randrange(len(out))
                out[idx], out[j] = out[j], out[idx]
        return ("\n".join(out) + "\n").encode("utf-8")
    if mode == 1:
        # Token-level splice / substitution
        toks = src.split()
        if toks:
            for _ in range(rng.randint(1, 4)):
                i = rng.randrange(len(toks))
                toks[i] = rng.choice(KEYWORDS + OPS + ['"mut"', 'f"{x}"', "0", "9999999999999999999"])
            return (" ".join(toks) + "\n").encode("utf-8")
    if mode == 2:
        # Truncate at random offset
        cut = rng.randint(0, len(src))
        return src[:cut].encode("utf-8")
    if mode == 3:
        # Byte-level bitflip/insert on UTF-8 bytes
        b = bytearray(src.encode("utf-8"))
        for _ in range(rng.randint(1, 4)):
            if b:
                pos = rng.randrange(len(b))
                b[pos] ^= 1 << rng.randrange(8)
        return bytes(b)
    if mode == 4:
        # Inject f-string or match or borrow mutation
        idx = rng.randrange(len(lines))
        inj = rng.choice([
            '    let _z = f"{x}";',
            '    let _r = &mut x;',
            '    match x { 0 => 1, _ => 2 };',
            '    x = x + 1;',
            '    return (x, x);',
        ])
        out = lines[:idx] + [inj] + lines[idx:]
        return ("\n".join(out) + "\n").encode("utf-8")
    # Combine two random slices
    mid = rng.randint(0, len(lines))
    return ("\n".join(lines[mid:] + lines[:mid]) + "\n").encode("utf-8")


def run_ailc_rs_batch(payloads: List[bytes], timeout_s: float = 60.0) -> Tuple[bool, Dict]:
    chunks = []
    for p in payloads:
        chunks.append(struct.pack("<I", len(p)))
        chunks.append(p)
    stream = b"".join(chunks)
    proc = subprocess.run(
        [str(AILC_RS), "fuzz-batch"],
        input=stream,
        capture_output=True,
        timeout=timeout_s,
    )
    if proc.returncode != 0:
        return False, {
            "returncode": proc.returncode,
            "stderr": proc.stderr.decode("utf-8", errors="replace")[:500],
        }
    return True, json.loads(proc.stdout.decode("utf-8"))


def run_fix_fuzz(rng: random.Random, corpus: List[str], count: int) -> Tuple[int, int]:
    crashes = 0
    with tempfile.TemporaryDirectory(prefix="ail_fuzz_fix_") as td:
        for i in range(count):
            mut = mutate_program(rng, rng.choice(corpus))
            p = Path(td) / f"m_{i}.ail"
            p.write_bytes(mut)
            r = subprocess.run(
                [str(AILC_RS), "fix", "--json", str(p)],
                capture_output=True,
                timeout=5.0,
            )
            if r.returncode not in (0, 1):
                crashes += 1
    return count, crashes


def run_mcp_lsp_fuzz(rng: random.Random, count: int) -> Dict[str, int]:
    # 1. MCP newline-delimited hostile JSON-RPC frames
    mcp_frames: List[bytes] = [
        b"",
        b"{not json",
        b'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}',
        ("[" * 90 + "0" + "]" * 90).encode(),
        ("{\"a\":" * 90 + "1" + "}" * 90).encode(),
        b'{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ail_check","arguments":{"source":"fn main(){}"}}}',
        b'{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nonexistent"}}',
        b'{"jsonrpc":"2.0","id":null,"method":123}',
    ]
    half = max(10, count // 2)
    while len(mcp_frames) < half:
        k = rng.randrange(5)
        if k == 0:
            d = rng.randint(1, 90)
            mcp_frames.append(("[" * d + "1" + "]" * d).encode())
        elif k == 1:
            mcp_frames.append(bytes(rng.getrandbits(8) for _ in range(rng.randint(1, 60))).replace(b"\n", b" "))
        elif k == 2:
            mcp_frames.append(json.dumps({
                "jsonrpc": "2.0",
                "id": rng.randint(1, 9999),
                "method": rng.choice(["ping", "tools/list", "tools/call", "bogus", ""]),
                "params": {"name": rng.choice(["ail_check", "ail_fix", "ail_map", "bad"]), "arguments": {"source": "fn main() { (" * rng.randint(1, 5)}},
            }).encode())
        elif k == 3:
            mcp_frames.append(b'{"jsonrpc":"2.0","id":1,"method":"tools/call","params":'[:rng.randint(5, 50)])
        else:
            mcp_frames.append(b'{"a":"' + b'\\"' * rng.randint(1, 30) + b'"}')

    mcp_proc = subprocess.run(
        [str(AILC_RS), "mcp"],
        input=b"\n".join(mcp_frames) + b"\n",
        capture_output=True,
        timeout=30.0,
    )
    mcp_crashes = 0 if mcp_proc.returncode == 0 else 1

    # 2. LSP Content-Length framed hostile inputs
    lsp_chunks: List[bytes] = []
    lsp_count = count - half
    for i in range(lsp_count):
        k = i % 6
        if k == 0:
            body = ('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}').encode()
            lsp_chunks.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        elif k == 1:
            body = ("[" * 85 + "1" + "]" * 85).encode()
            lsp_chunks.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        elif k == 2:
            body = b'{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///f.ail","text":"' + b'(' * 150 + b'"}}}'
            lsp_chunks.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        elif k == 3:
            body = b"{broken json"
            lsp_chunks.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        elif k == 4:
            # Header with bogus/negative/huge Content-Length (handled safely without OOM)
            lsp_chunks.append(b"Content-Length: 999999999999\r\n\r\n")
            break
        else:
            body = b'{"jsonrpc":"2.0","id":9,"method":"unknown/req","params":null}'
            lsp_chunks.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    # Also test a clean LSP fuzz batch with valid Content-Length framing and clean shutdown/exit
    lsp_valid_frames: List[bytes] = []
    for i in range(lsp_count):
        if i % 3 == 0:
            body = ("{\"k\":" * rng.randint(1, 80) + "0" + "}" * rng.randint(1, 80)).encode()
        elif i % 3 == 1:
            body = json.dumps({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {"textDocument": {"uri": "file:///fuzz.ail"}, "contentChanges": [{"text": "fn main() { " + "(" * rng.randint(1, 140)}]},
            }).encode()
        else:
            body = b"{bad" + bytes([rng.randint(32, 126) for _ in range(rng.randint(1, 20))])
        lsp_valid_frames.append(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    shut = b'{"jsonrpc":"2.0","id":99999,"method":"shutdown","params":null}'
    ex = b'{"jsonrpc":"2.0","method":"exit","params":null}'
    lsp_valid_frames.append(f"Content-Length: {len(shut)}\r\n\r\n".encode() + shut)
    lsp_valid_frames.append(f"Content-Length: {len(ex)}\r\n\r\n".encode() + ex)

    lsp_crashes = 0
    for stream in (b"".join(lsp_chunks), b"".join(lsp_valid_frames)):
        p = subprocess.run([str(AILC_RS), "lsp"], input=stream, capture_output=True, timeout=30.0)
        if p.returncode not in (0, 1):
            lsp_crashes += 1

    return {
        "mcp_frames": len(mcp_frames),
        "lsp_frames": lsp_count,
        "crashes": mcp_crashes + lsp_crashes,
    }


def run_c11_json_asan_fuzz(seed: int, count: int) -> Dict[str, int]:
    harness_c = r'''
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include "ail_runtime.h"

static uint64_t rng_state = 1;
static uint64_t xorshift64(void) {
    uint64_t x = rng_state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    rng_state = x;
    return x;
}

static void exercise_one(const char *s) {
    bool valid = ail_json_is_valid(s);
    (void)valid;
    bool hk = ail_json_has_key(s, "k");
    (void)hk;
    AilString v = ail_json_get_str(s, "k");
    ail_string_free(&v);
    int64_t iv = ail_json_get_i64(s, "n");
    (void)iv;
    AilString esc = ail_json_escape(s);
    ail_string_free(&esc);
    int64_t cnt = ail_json_count_objects(s, (int64_t)strlen(s));
    (void)cnt;
}

int main(int argc, char **argv) {
    int count = (argc > 1) ? atoi(argv[1]) : 10000;
    rng_state = (argc > 2) ? (uint64_t)strtoull(argv[2], NULL, 10) : 4170ULL;
    if (rng_state == 0) rng_state = 1;

    /* Explicit hostile cases: empty, deep nesting > 64, bad escapes, huge numbers */
    exercise_one("");
    exercise_one("{");
    exercise_one("[");
    exercise_one("\"unterminated");
    exercise_one("{\"k\":\"\\uD800\\u0000\\x\\q\"}");
    exercise_one("{\"n\":9999999999999999999999999999999999}");
    exercise_one("{\"n\":-9999999999999999999999999999999999}");
    exercise_one("{\"k\":\"ok\",\"n\":42}");

    char deep[512];
    memset(deep, '[', 100);
    deep[100] = '1';
    memset(deep + 101, ']', 100);
    deep[201] = '\0';
    if (ail_json_is_valid(deep) != 0) {
        fprintf(stderr, "FAIL: deep JSON (>64) accepted!\n");
        return 2;
    }
    exercise_one(deep);

    const char *alphabet = "{}[]\":,0123456789-+.eEtruefalsn\\u/ \t\n\rk\"";
    size_t alen = strlen(alphabet);
    char buf[256];
    for (int i = 0; i < count; i++) {
        size_t len = (size_t)(xorshift64() % 200);
        if ((i & 7) == 0) {
            /* Nested object/array stress */
            size_t d = (size_t)(xorshift64() % 90) + 1;
            if (d * 2 + 2 >= sizeof(buf)) d = 90;
            for (size_t j = 0; j < d; j++) buf[j] = (i & 8) ? '[' : '{';
            buf[d] = '0';
            for (size_t j = 0; j < d; j++) buf[d + 1 + j] = (i & 8) ? ']' : '}';
            buf[2 * d + 1] = '\0';
        } else if ((i & 7) == 1) {
            /* Structured object with mutated value */
            int n = snprintf(buf, sizeof(buf), "{\"k\":\"");
            for (size_t j = 0; j < len && (size_t)n + 4 < sizeof(buf); j++) {
                buf[n++] = alphabet[xorshift64() % alen];
            }
            buf[n++] = '"';
            buf[n++] = '}';
            buf[n] = '\0';
        } else {
            for (size_t j = 0; j < len; j++) {
                buf[j] = alphabet[xorshift64() % alen];
            }
            buf[len] = '\0';
        }
        exercise_one(buf);
    }
    printf("{\"ok\":true,\"cases\":%d}\n", count + 9);
    return 0;
}
'''
    with tempfile.TemporaryDirectory(prefix="ail_json_asan_") as td:
        c_path = Path(td) / "fuzz_json.c"
        bin_path = Path(td) / "fuzz_json"
        c_path.write_text(harness_c, encoding="utf-8")
        cc = subprocess.run(
            [
                "gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unknown-pragmas", "-O1", "-g",
                "-fsanitize=address,undefined",
                f"-I{RUNTIME_INC}",
                str(c_path), str(RUNTIME_C),
                "-o", str(bin_path),
                "-lm", "-lpthread",
            ],
            capture_output=True,
            text=True,
        )
        if cc.returncode != 0:
            return {"cases": 0, "crashes": 1, "error": cc.stderr[:400]}
        env = dict(os.environ)
        env["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
        env["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"
        run = subprocess.run(
            [str(bin_path), str(count), str(seed)],
            capture_output=True,
            text=True,
            env=env,
            timeout=30.0,
        )
        if run.returncode != 0:
            return {"cases": count, "crashes": 1, "error": (run.stderr or run.stdout)[:400]}
        res = json.loads(run.stdout.strip())
        return {"cases": res["cases"], "crashes": 0}


def run_campaign(seed: int = 4170, total_target: int = 60000) -> Dict:
    t0 = time.perf_counter()
    rng = random.Random(seed)
    corpus = load_seed_corpus()

    lex_n = int(total_target * 0.40)
    mut_n = int(total_target * 0.45)
    fix_n = max(20, min(100, total_target // 600))
    rpc_n = max(40, int(total_target * 0.03))
    json_n = max(200, total_target - lex_n - mut_n - fix_n - rpc_n)

    # 1. Hostile lex/parse batch
    hostile_cases = gen_hostile_lex_parse_cases(rng, lex_n)
    ok1, res1 = run_ailc_rs_batch(hostile_cases)

    # 2. Mutated corpus batch (full frontend + typeck + borrow + codegen)
    mut_cases = [mutate_program(rng, rng.choice(corpus)) for _ in range(mut_n)]
    ok2, res2 = run_ailc_rs_batch(mut_cases)

    # 3. `ailc-rs fix` on mutated files
    fix_ran, fix_crashes = run_fix_fuzz(rng, corpus, fix_n)

    # 4. `ailc-rs mcp` & `ailc-rs lsp` JSON-RPC framing fuzz
    rpc_res = run_mcp_lsp_fuzz(rng, rpc_n)

    # 5. C11 `std::json` ASan/LSan/UBSan fuzz
    json_res = run_c11_json_asan_fuzz(seed, json_n)

    elapsed = round(time.perf_counter() - t0, 3)
    crashes = (0 if ok1 else 1) + (0 if ok2 else 1) + fix_crashes + rpc_res["crashes"] + json_res["crashes"]
    total_cases = (
        res1.get("cases", 0)
        + res2.get("cases", 0)
        + fix_ran
        + rpc_res["mcp_frames"]
        + rpc_res["lsp_frames"]
        + json_res["cases"]
    )
    return {
        "ok": crashes == 0,
        "seed": seed,
        "total_inputs": total_cases,
        "crashes": crashes,
        "elapsed_s": elapsed,
        "stages": {
            "hostile_lex_parse": res1,
            "mutated_corpus_pipeline": res2,
            "fix_mutations": {"cases": fix_ran, "crashes": fix_crashes},
            "mcp_lsp_rpc": rpc_res,
            "c11_json_asan_ubsan": json_res,
        },
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="AIL v4.17.0 deterministic fuzz suite")
    ap.add_argument("--seed", type=int, default=4170)
    ap.add_argument("--count", type=int, default=60000)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    report = run_campaign(seed=args.seed, total_target=args.count)
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(
            f"AIL v4.17.0 Fuzz Campaign (seed={report['seed']}): "
            f"{report['total_inputs']:,} inputs in {report['elapsed_s']}s | "
            f"crashes={report['crashes']} | ok={report['ok']}"
        )
        for k, v in report["stages"].items():
            print(f"  - {k}: {v}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
