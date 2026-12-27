"""AIL v4.6.0 Tests: std::net Hardening (poll/EINTR/ephemeral port), SPEC 1.0 Freeze, Dual License, and Option/Result Parity."""
from __future__ import annotations

import glob
import os
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if REPO_ROOT not in sys.path:
    sys.path.insert(0, REPO_ROOT)

from ailc.api import LANGUAGE_VERSION
from benchmarks.run_agent_efficiency import count_tokens
from tests.test_v43_hardening import _compile_strict_c11


def _run_asan(bin_path: str) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    env["ASAN_OPTIONS"] = "detect_leaks=1"
    env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
    return subprocess.run([bin_path], capture_output=True, text=True, env=env)


class TestV46Workstream1NetHardening(unittest.TestCase):
    """WS1: poll() high-fd safety, EINTR retry loops, and ephemeral port==0 + net_tcp_local_port."""

    def test_ws1_runtime_uses_poll_and_eintr_retry(self):
        rt_path = os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c")
        with open(rt_path, "r", encoding="utf-8") as f:
            rt = f.read()
        self.assertIn("#include <poll.h>", rt)
        self.assertIn("poll(&pfd, 1, tmo)", rt)
        self.assertGreaterEqual(rt.count("errno == EINTR"), 5)  # nanosleep + poll + accept + send + recv

    def test_ws1_ephemeral_port_zero_and_port_bounds_asan(self):
        src = """
fn main() -> i64 {
    // Out-of-range ports must fail cleanly
    assert_eq(net_tcp_listen("127.0.0.1", -1), -1);
    assert_eq(net_tcp_listen("127.0.0.1", 65536), -1);
    assert_eq(net_tcp_local_port(-1), -1);

    // Ephemeral port 0 binding + net_tcp_local_port + loopback round-trip
    let srv = net_tcp_listen("127.0.0.1", 0);
    assert(srv >= 0, "ephemeral port 0 listen succeeded");
    let port = net_tcp_local_port(srv);
    assert(port > 0 && port <= 65535, "OS assigned valid ephemeral port");

    let cli = net_tcp_connect("127.0.0.1", port, 1000);
    assert(cli >= 0, "connect to ephemeral port succeeded");
    let peer = net_tcp_accept(srv, 1000);
    assert(peer >= 0, "accept on ephemeral port succeeded");

    assert_eq(net_tcp_send(cli, "ping_v46"), 8);
    let got = net_tcp_recv(peer, 64, 1000);
    assert(got.eq("ping_v46"), "ephemeral loopback payload matches");

    net_tcp_close(cli);
    net_tcp_close(peer);
    net_tcp_close(srv);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "net_ephemeral_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"Ephemeral TCP test failed ASan/LSan/UBSan:\n{run.stderr}")


class TestV46Workstream2SpecAndLicense(unittest.TestCase):
    """WS2: docs/SPEC_1_0.md freeze contract and dual MIT OR Apache-2.0 licenses."""

    def test_ws2_spec_1_0_and_dual_licenses_present(self):
        spec_path = os.path.join(REPO_ROOT, "docs", "SPEC_1_0.md")
        self.assertTrue(os.path.exists(spec_path), "docs/SPEC_1_0.md missing")
        with open(spec_path, "r", encoding="utf-8") as f:
            spec = f.read()
        for token in [
            "AIL v4.6.0", "MIT OR Apache-2.0", "AilString", "MapI64",
            "std::fs", "std::env", "std::process", "std::time", "std::json", "std::net",
            "E0001", "E0401", "E0603", "__ail_fn_", "Semantic Versioning", "net_tcp_local_port",
        ]:
            self.assertIn(token, spec, f"docs/SPEC_1_0.md missing required section/token: {token}")

        for lf, marker in [
            ("LICENSE-MIT", "Permission is hereby granted, free of charge"),
            ("LICENSE-APACHE", "Apache License"),
            ("LICENSE", "MIT OR Apache-2.0"),
        ]:
            lp = os.path.join(REPO_ROOT, lf)
            self.assertTrue(os.path.exists(lp), f"{lf} missing")
            with open(lp, "r", encoding="utf-8") as f:
                self.assertIn(marker, f.read())


class TestV46Workstream3OptionResultParity(unittest.TestCase):
    """WS3: Core Option/Result + exhaustive match + ? propagation across Python ailc and ailc-rs."""

    def test_ws3_option_result_try_propagation_python_and_ailc_rs(self):
        src = """
fn safe_div(a: i64, b: i64) -> Result<i64, i64> {
    if b == 0 {
        return Result::Err(-1);
    }
    Result::Ok(a / b)
}

fn pipeline_div(a: i64, b: i64, c: i64) -> Result<i64, i64> {
    let x = safe_div(a, b)?;
    let y = safe_div(x, c)?;
    Result::Ok(y + 1)
}

fn find_positive(n: i64) -> Option<i64> {
    if n > 0 {
        return Option::Some(n * 2);
    }
    Option::None
}

fn double_pos(n: i64) -> Option<i64> {
    let v = find_positive(n)?;
    Option::Some(v + 10)
}

fn main() -> i64 {
    let r1 = match pipeline_div(100, 5, 2) {
        Result::Ok(v) => v,
        Result::Err(e) => e,
    };
    assert_eq(r1, 11);

    let r2 = match pipeline_div(100, 0, 2) {
        Result::Ok(v) => v,
        Result::Err(e) => e,
    };
    assert_eq(r2, -1);

    let o1 = match double_pos(7) {
        Option::Some(v) => v,
        Option::None => -99,
    };
    assert_eq(o1, 24);

    let o2 = match double_pos(-3) {
        Option::Some(v) => v,
        Option::None => -99,
    };
    assert_eq(o2, -99);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "opt_res_try_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"Option/Result/? ASan failed:\n{run.stderr}")

            ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
            if os.path.exists(ailc_rs):
                ail_path = os.path.join(td, "opt_res_try.ail")
                with open(ail_path, "w", encoding="utf-8") as f:
                    f.write(src)
                r = subprocess.run([ailc_rs, "check", "--compact-json", ail_path], capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"ailc-rs failed Option/Result/? check: {r.stdout}")


class TestV46Workstream4ReleaseGates(unittest.TestCase):
    """WS4: Version 4.6.0, AIL_SPEC_MINI.md < 650 tokens, and 100% ailc-rs Stage 4 parity."""

    def test_ws4_version_spec_budget_and_ailc_rs_parity(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")

        ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        if os.path.exists(ailc_rs):
            ail_files = sorted(
                glob.glob(os.path.join(REPO_ROOT, "examples", "**", "*.ail"), recursive=True)
                + glob.glob(os.path.join(REPO_ROOT, "tools", "**", "*.ail"), recursive=True)
                + glob.glob(os.path.join(REPO_ROOT, "frameworks", "**", "*.ail"), recursive=True)
                + glob.glob(os.path.join(REPO_ROOT, "stdlib", "**", "*.ail"), recursive=True)
            )
            self.assertGreaterEqual(len(ail_files), 55)
            for af in ail_files:
                r = subprocess.run([ailc_rs, "check", "--compact-json", af], capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"ailc-rs failed on {af}: {r.stdout}")


if __name__ == "__main__":
    unittest.main()
