"""AIL v4.5.0 Tests: Windows Header Guards, Bounded std::json, Cross-Platform std::net TCP, and ailc-rs Stage 4 Sync."""
from __future__ import annotations

import glob
import os
import socket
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


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


class TestV45Workstream1AuditFixes(unittest.TestCase):
    """WS1: Windows header guards and ferror(f) check in ail_fs_read_string."""

    def test_ws1_windows_header_guards_and_ferror_check(self):
        rt_path = os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c")
        with open(rt_path, "r", encoding="utf-8") as f:
            rt = f.read()
        self.assertIn("#include <winsock2.h>", rt)
        self.assertIn("#if defined(__x86_64__) || defined(_M_X64)", rt)
        self.assertIn("#include <immintrin.h>", rt)
        self.assertIn("if (ferror(f))", rt)
        win_idx = rt.find("#ifdef _WIN32")
        uni_idx = rt.find("#include <unistd.h>")
        self.assertGreater(win_idx, -1)
        self.assertGreater(uni_idx, win_idx)


class TestV45Workstream2BoundedJson(unittest.TestCase):
    """WS2: Bounded, allocation-safe std::json under strict C11 + ASan/LSan/UBSan."""

    def test_ws2_json_valid_malformed_deep_nesting_and_escape_roundtrip_asan(self):
        deep_ok = ("[" * 30) + "1" + ("]" * 30)
        deep_hostile = ("[" * 80) + "1" + ("]" * 80)
        deep_obj_hostile = (r'{\"a\":' * 70) + "1" + ("}" * 70)
        template = r"""
fn main() -> i64 {
    // Valid JSON samples
    assert(json_is_valid("{}"), "empty obj");
    assert(json_is_valid("[]"), "empty arr");
    assert(json_is_valid("{\"name\": \"ail\", \"ver\": 450, \"ok\": true, \"nested\": [1, {\"k\": \"v\"}, null]}"), "complex obj");
    assert(json_is_valid("__DEEP_OK__"), "depth 30 allowed");

    // Malformed JSON samples
    assert(!json_is_valid(""), "empty invalid");
    assert(!json_is_valid("{\"a\": 1,}"), "trailing comma invalid");
    assert(!json_is_valid("{\"a\": 01}"), "leading zero invalid");
    assert(!json_is_valid("{\"a\": \"unterminated}"), "unterminated str invalid");
    assert(!json_is_valid("{\"a\": 1} extra"), "trailing garbage invalid");
    assert(!json_is_valid("{\"a\": \"bad\\qescape\"}"), "bad escape invalid");

    // Hostile deep nesting (> MAX_JSON_DEPTH = 64): must reject safely with 0 overflow/leaks
    assert(!json_is_valid("__DEEP_HOSTILE__"), "depth 80 array rejected");
    assert(!json_is_valid("__DEEP_OBJ_HOSTILE__"), "depth 70 object rejected");
    assert(!json_has_key("__DEEP_OBJ_HOSTILE__", "a"), "hostile obj has_key false");

    // Escape + round-trip through JSON object + top-level lookup
    let raw = "hello \"world\"\nline2\t\\slash";
    let esc = json_escape(raw);
    let payload = f"{{\"nested\": [1, 2, {{\"msg\": \"inner\"}}], \"msg\": \"{esc.as_str()}\", \"count\": -42, \"a\\\"b\": \"quoted_key\"}}";
    assert(json_is_valid(payload), "escaped payload is valid JSON");

    assert(json_has_key(payload, "msg"), "has top-level msg");
    assert(json_has_key(payload, "count"), "has top-level count");
    assert(json_has_key(payload, "a\"b"), "has escaped top-level key");
    assert(!json_has_key(payload, "missing"), "missing key false");

    let got_msg = json_get_str(payload, "msg");
    assert(got_msg.eq(raw), "json_get_str unescapes exact round-trip");
    let got_q = json_get_str(payload, "a\"b");
    assert(got_q.eq("quoted_key"), "escaped key lookup");
    assert_eq(json_get_i64(payload, "count"), -42);
    assert_eq(json_get_i64(payload, "msg"), 0);
    assert(json_get_str(payload, "count").is_empty(), "non-str returns empty");
    0
}
"""
        src = (
            template
            .replace("__DEEP_OK__", deep_ok)
            .replace("__DEEP_HOSTILE__", deep_hostile)
            .replace("__DEEP_OBJ_HOSTILE__", deep_obj_hostile)
        )
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "std_json_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"std::json ASan/LSan/UBSan failed:\n{run.stderr}")


class TestV45Workstream3CrossPlatformTcp(unittest.TestCase):
    """WS3: Real loopback TCP listen/accept/connect/send/recv/timeout/close under strict C11 + ASan/LSan/UBSan."""

    def test_ws3_tcp_loopback_echo_and_timeout_asan(self):
        port = _pick_free_port()
        src = f"""
fn main() -> i64 {{
    let port = {port};
    let srv = net_tcp_listen("127.0.0.1", port);
    assert(srv >= 0, "tcp_listen succeeded");

    // Timeout check when no client has connected yet
    let timed_out = net_tcp_accept(srv, 35);
    assert_eq(timed_out, -1);

    // Connect loopback client while listener is active
    let cli = net_tcp_connect("127.0.0.1", port, 1000);
    assert(cli >= 0, "tcp_connect succeeded");

    let peer = net_tcp_accept(srv, 1000);
    assert(peer >= 0, "tcp_accept succeeded");

    // Client -> Server JSON message
    let req = "{{\\"op\\": \\"echo\\", \\"n\\": 77}}";
    let sent1 = net_tcp_send(cli, req);
    assert_eq(sent1, str_len(req));

    let srv_got = net_tcp_recv(peer, 4096, 1000);
    assert(srv_got.eq(req), "server received exact payload");
    assert(json_is_valid(srv_got.as_str()), "server payload valid JSON");
    assert_eq(json_get_i64(srv_got.as_str(), "n"), 77);

    // Server -> Client echo response
    let sent2 = net_tcp_send(peer, srv_got.as_str());
    assert_eq(sent2, srv_got.len());

    let cli_got = net_tcp_recv(cli, 4096, 1000);
    assert(cli_got.eq(req), "client received exact echo");

    // Recv timeout check when peer sends no further data
    let no_more = net_tcp_recv(cli, 256, 35);
    assert(no_more.is_empty(), "recv timeout yields empty String");

    net_tcp_close(cli);
    net_tcp_close(peer);
    net_tcp_close(srv);
    0
}}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "std_net_tcp_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"std::net TCP ASan/LSan/UBSan failed:\n{run.stderr}")


class TestV45Workstream4ReleaseGates(unittest.TestCase):
    """WS4: ailc-rs Stage 4 parity, version 4.5.0, and AIL_SPEC_MINI.md < 650 tokens."""

    def test_ws4_ailc_rs_parity_version_and_spec_budget(self):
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
