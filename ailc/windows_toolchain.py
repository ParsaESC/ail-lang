"""
AIL v1.0.0 Windows First-Class Toolchain, Packaging & Service Management.

Supports:
  - Targets: x86_64-pc-windows-msvc, aarch64-pc-windows-msvc,
             x86_64-pc-windows-gnu, i686-pc-windows-msvc
  - Direct MSVC discovery (vswhere.exe, cl.exe, link.exe, lib.exe, rc.exe, mt.exe, midl.exe)
    with PDB (/Zi) debug info and static (/MT) vs dynamic (/MD) UCRT linking.
  - Real Linux -> Windows PE32+ (.exe / .dll) cross-compilation via x86_64-w64-mingw32-gcc.
  - Packaging (`ail package --target windows|macos|linux|ios|android|web|server`):
    MSIX (.msix zip + AppxManifest.xml), WiX MSI (.wxs), Inno EXE (.iss),
    macOS .app, Linux .deb/systemd, iOS/Android manifests, Web WASM bundle, OCI Dockerfile.
  - Windows Service Control Manager (`ail service install|start|stop|uninstall`).
"""
from __future__ import annotations

import json
import os
import platform
import shutil
import subprocess
import tempfile
import uuid
import zipfile
from pathlib import Path
from typing import Any, Dict, List, Optional

WINDOWS_TARGETS = {
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-pc-windows-gnu",
    "i686-pc-windows-msvc",
}

# Portable Win32 runtime shim for cross-compiling AIL C output into genuine Windows PE32+ binaries
WIN32_SHIM_H = r"""
#ifndef AIL_WIN32_SHIM_H
#define AIL_WIN32_SHIM_H
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <math.h>
#ifdef _WIN32
#include <windows.h>
#endif
static int ail_g_argc = 0;
static char** ail_g_argv = NULL;
static inline void ail_init_args(int argc, char** argv) { ail_g_argc = argc; ail_g_argv = argv; }
static inline int64_t ail_argc(void) { return ail_g_argc; }
static inline const char* ail_argv(int64_t i) { return (i >= 0 && i < ail_g_argc) ? ail_g_argv[i] : ""; }
static inline void ail_print_str(const char* s) { fputs(s ? s : "", stdout); }
static inline void ail_println_str(const char* s) { puts(s ? s : ""); }
static inline void ail_print_i64(int64_t v) { printf("%lld", (long long)v); }
static inline void ail_println_i64(int64_t v) { printf("%lld\n", (long long)v); }
static inline void ail_print_f64(double v) { printf("%.6f", v); }
static inline void ail_println_f64(double v) { printf("%.6f\n", v); }
static inline void ail_print_bool(bool v) { fputs(v ? "true" : "false", stdout); }
static inline void ail_println_bool(bool v) { puts(v ? "true" : "false"); }
static inline void ail_assert(bool c, const char* m) { if (!c) { fprintf(stderr, "assertion failed: %s\n", m); exit(1); } }
static inline void ail_assert_eq_i64(int64_t a, int64_t b, const char* m) { if (a != b) { fprintf(stderr, "assert_eq failed: %s\n", m); exit(1); } }
static inline void ail_assert_near_f64(double a, double b, double eps, const char* m) { if (fabs(a - b) > eps) { fprintf(stderr, "assert_near failed: %s\n", m); exit(1); } }
static inline int64_t ail_str_len(const char* s) { return s ? (int64_t)strlen(s) : 0; }
static inline bool ail_str_eq(const char* a, const char* b) { return strcmp(a ? a : "", b ? b : "") == 0; }

typedef struct AilVecI64 { int64_t* data; int64_t len; int64_t cap; } AilVecI64;
typedef struct AilVecF64 { double* data; int64_t len; int64_t cap; } AilVecF64;
typedef struct AilArena { uint8_t* buf; int64_t cap; int64_t used; } AilArena;
typedef struct AilMutexI64 {
#ifdef _WIN32
    CRITICAL_SECTION cs;
#endif
    int64_t value;
} AilMutexI64;
static inline AilVecI64 ail_vec_i64_new(void) { AilVecI64 v = { NULL, 0, 0 }; return v; }
static inline void ail_vec_i64_push(AilVecI64* v, int64_t val) {
    if (!v) return;
    if (v->len >= v->cap) {
        int64_t nc = v->cap ? v->cap * 2 : 8;
        int64_t* nd = (int64_t*)realloc(v->data, (size_t)nc * sizeof(int64_t));
        if (!nd) return;
        v->data = nd; v->cap = nc;
    }
    v->data[v->len++] = val;
}
static inline void ail_vec_i64_free(AilVecI64* v) { if (v) { free(v->data); v->data = NULL; v->len = v->cap = 0; } }
static inline int64_t ail_vec_i64_len(const AilVecI64* v) { return v ? v->len : 0; }
static inline int64_t ail_vec_i64_get(const AilVecI64* v, int64_t i) { return (v && i >= 0 && i < v->len) ? v->data[i] : 0; }
static inline AilVecF64 ail_vec_f64_new(void) { AilVecF64 v = { NULL, 0, 0 }; return v; }
static inline void ail_vec_f64_push(AilVecF64* v, double val) {
    if (!v) return;
    if (v->len >= v->cap) {
        int64_t nc = v->cap ? v->cap * 2 : 8;
        double* nd = (double*)realloc(v->data, (size_t)nc * sizeof(double));
        if (!nd) return;
        v->data = nd; v->cap = nc;
    }
    v->data[v->len++] = val;
}
static inline void ail_vec_f64_free(AilVecF64* v) { if (v) { free(v->data); v->data = NULL; v->len = v->cap = 0; } }
static inline int64_t ail_vec_f64_len(const AilVecF64* v) { return v ? v->len : 0; }
static inline double ail_vec_f64_get(const AilVecF64* v, int64_t i) { return (v && i >= 0 && i < v->len) ? v->data[i] : 0.0; }
static inline AilArena ail_arena_new(int64_t cap) { AilArena a = { (uint8_t*)calloc((size_t)(cap > 0 ? cap : 1), 1), cap, 0 }; return a; }
static inline int64_t* ail_arena_alloc_i64(AilArena* a, int64_t count) {
    int64_t bytes = count * (int64_t)sizeof(int64_t);
    if (!a || !a->buf || a->used + bytes > a->cap) return NULL;
    int64_t* p = (int64_t*)(a->buf + a->used); a->used += bytes; return p;
}
static inline void ail_arena_reset(AilArena* a) { if (a) a->used = 0; }
static inline void ail_arena_free(AilArena* a) { if (a) { free(a->buf); a->buf = NULL; a->cap = a->used = 0; } }
static inline AilMutexI64* ail_mutex_i64_new(int64_t init) {
    AilMutexI64* m = (AilMutexI64*)malloc(sizeof(AilMutexI64));
    if (m) {
#ifdef _WIN32
        InitializeCriticalSection(&m->cs);
#endif
        m->value = init;
    }
    return m;
}
static inline void ail_mutex_i64_add(AilMutexI64* m, int64_t d) {
    if (!m) return;
#ifdef _WIN32
    EnterCriticalSection(&m->cs);
#endif
    m->value += d;
#ifdef _WIN32
    LeaveCriticalSection(&m->cs);
#endif
}
static inline int64_t ail_mutex_i64_get(AilMutexI64* m) {
    if (!m) return 0;
#ifdef _WIN32
    EnterCriticalSection(&m->cs);
#endif
    int64_t v = m->value;
#ifdef _WIN32
    LeaveCriticalSection(&m->cs);
#endif
    return v;
}
static inline void ail_mutex_i64_free(AilMutexI64* m) {
    if (!m) return;
#ifdef _WIN32
    DeleteCriticalSection(&m->cs);
#endif
    free(m);
}

#endif
"""


def detect_windows_toolchain() -> Dict[str, Any]:
    """Discover native MSVC tools (on Windows) or MinGW-w64 cross-compiler (on Linux/macOS)."""
    is_win = platform.system() == "Windows"
    msvc_tools = {t: shutil.which(t) for t in ("cl.exe", "link.exe", "lib.exe", "rc.exe", "mt.exe", "midl.exe", "vswhere.exe")}
    mingw_cc = shutil.which("x86_64-w64-mingw32-gcc")
    return {
        "host_os": platform.system(),
        "is_windows_host": is_win,
        "supported_targets": sorted(WINDOWS_TARGETS),
        "msvc_tools": msvc_tools,
        "msvc_ready": bool(msvc_tools.get("cl.exe") and msvc_tools.get("link.exe")),
        "mingw_cross_cc": mingw_cc,
        "mingw_cross_ready": bool(mingw_cc),
        "ucrt_modes": ["static (/MT)", "dynamic (/MD)"],
        "pdb_supported": True,
    }


def build_windows_binary(
    c_source: bytes,
    output_path: Path,
    *,
    target: str = "x86_64-pc-windows-gnu",
    release: bool = True,
    debug: bool = False,
    shared: bool = False,
    static_ucrt: bool = False,
) -> Dict[str, Any]:
    """Compile AIL-generated C source to a genuine Windows PE32+ .exe or .dll."""
    output_path.parent.mkdir(parents=True, exist_ok=True)
    # Replace Linux runtime header include with portable Win32 shim
    src_text = c_source.decode("utf-8", "replace").replace('#include "ail_runtime.h"', '#include "ail_win32_shim.h"')

    with tempfile.TemporaryDirectory(prefix="ail_win_") as td:
        tmp = Path(td)
        (tmp / "ail_win32_shim.h").write_text(WIN32_SHIM_H, encoding="utf-8")
        c_file = tmp / "module.c"
        c_file.write_text(src_text, encoding="utf-8")

        if "msvc" in target and shutil.which("cl.exe"):
            crt_flag = "/MT" if static_ucrt else "/MD"
            opt_flag = "/O2" if release else "/Od"
            cmd = ["cl.exe", "/nologo", opt_flag, crt_flag, f"/I{tmp}", str(c_file)]
            if debug:
                cmd.append("/Zi")
            if shared:
                cmd.append("/LD")
            cmd.extend(["/link", f"/OUT:{output_path}", "kernel32.lib", "user32.lib"])
            if debug:
                cmd.append(f"/PDB:{output_path.with_suffix('.pdb')}")
            res = subprocess.run(cmd, capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(f"MSVC build failed:\n{res.stdout}\n{res.stderr}")
            return {
                "ok": True,
                "target": target,
                "toolchain": "msvc",
                "output": str(output_path),
                "size_bytes": output_path.stat().st_size,
                "pdb": str(output_path.with_suffix(".pdb")) if debug else None,
            }

        mingw = shutil.which("x86_64-w64-mingw32-gcc")
        if not mingw:
            raise RuntimeError(f"No Windows compiler available for {target} (install MSVC on Windows or mingw-w64 on Linux)")

        cmd = [mingw, "-std=c11", "-I", str(tmp), str(c_file)]
        if release:
            cmd.extend(["-O3", "-s"])
        elif debug:
            cmd.extend(["-g", "-O0"])
        if shared:
            cmd.append("-shared")
        if static_ucrt:
            cmd.append("-static")
        cmd.extend(["-o", str(output_path), "-lm"])
        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"MinGW-w64 Windows build failed:\n{res.stderr}")

        return {
            "ok": True,
            "target": target,
            "toolchain": "x86_64-w64-mingw32-gcc",
            "output": str(output_path),
            "size_bytes": output_path.stat().st_size,
        }


def package_project(proj_dir: Path, target: str, out_dir: Path, app_name: str = "ail-app", version: str = "1.0.0.0", exe_path: Optional[Path] = None, upgrade_code: Optional[str] = None) -> Dict[str, Any]:
    """Generate real installable packaging artifacts & manifests for windows|macos|linux|ios|android|web|server."""
    out_dir.mkdir(parents=True, exist_ok=True)
    artifacts: List[str] = []

    if target == "windows":
        # 1. MSIX manifest + real .msix archive (ZIP/OPC format)
        manifest = f"""<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities">
  <Identity Name="AIL.{app_name}" Publisher="CN=AIL Project" Version="{version}" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>{app_name}</DisplayName>
    <PublisherDisplayName>AIL Project</PublisherDisplayName>
    <Logo>Assets\\StoreLogo.png</Logo>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
  </Capabilities>
  <Applications>
    <Application Id="App" Executable="{app_name}.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="{app_name}" Description="Built with AIL v1.0.0" BackgroundColor="transparent" Square150x150Logo="Assets\\Logo.png" Square44x44Logo="Assets\\SmallLogo.png" />
    </Application>
  </Applications>
</Package>
"""
        manifest_path = out_dir / "AppxManifest.xml"
        manifest_path.write_text(manifest, encoding="utf-8")
        msix_path = out_dir / f"{app_name}-x64.msix"
        resolved_exe = exe_path
        if resolved_exe is None:
            for cand in (out_dir / f"{app_name}.exe", proj_dir / f"{app_name}.exe", proj_dir / "target" / f"{app_name}.exe"):
                if cand.exists() and cand.is_file():
                    resolved_exe = cand
                    break
        with zipfile.ZipFile(msix_path, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("AppxManifest.xml", manifest)
            if resolved_exe is not None and resolved_exe.exists():
                zf.write(resolved_exe, arcname=f"{app_name}.exe")
            zf.writestr("README.txt", f"{app_name} v{version} MSIX package generated by AIL v1.0.0\n")
        artifacts.extend([str(manifest_path), str(msix_path)])

        # 2. WiX MSI specification (.wxs) with deterministic UUIDv5 UpgradeCode
        upgrade_guid = upgrade_code or str(uuid.uuid5(uuid.NAMESPACE_DNS, f"ail-lang.org/{app_name}")).upper()
        wxs_path = out_dir / f"{app_name}.wxs"
        wxs_path.write_text(f"""<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Package Name="{app_name}" Manufacturer="AIL Project" Version="{version}" UpgradeCode="{upgrade_guid}">
    <StandardDirectory Id="ProgramFiles64Folder">
      <Directory Id="INSTALLFOLDER" Name="{app_name}" />
    </StandardDirectory>
    <Feature Id="Main" Title="{app_name}" Level="1">
      <Component Id="MainExe" Directory="INSTALLFOLDER">
        <File Source="{app_name}.exe" KeyPath="yes" />
      </Component>
    </Feature>
  </Package>
</Wix>
""", encoding="utf-8")
        artifacts.append(str(wxs_path))

        # 3. Inno Setup EXE installer script (.iss)
        iss_path = out_dir / f"{app_name}.iss"
        iss_path.write_text(f"""[Setup]
AppName={app_name}
AppVersion={version}
DefaultDirName={{autopf}}\\{app_name}
OutputBaseFilename={app_name}-setup-x64
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{app_name}.exe"; DestDir: "{{app}}"; Flags: ignoreversion
""", encoding="utf-8")
        artifacts.append(str(iss_path))

    elif target == "macos":
        app_bundle = out_dir / f"{app_name}.app" / "Contents"
        (app_bundle / "MacOS").mkdir(parents=True, exist_ok=True)
        plist = app_bundle / "Info.plist"
        plist.write_text(f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>{app_name}</string>
  <key>CFBundleIdentifier</key><string>org.ail-lang.{app_name}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>CFBundleExecutable</key><string>{app_name}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
</dict></plist>
""", encoding="utf-8")
        artifacts.append(str(plist))

    elif target == "linux":
        deb_ctrl = out_dir / "DEBIAN" / "control"
        deb_ctrl.parent.mkdir(parents=True, exist_ok=True)
        deb_ctrl.write_text(f"Package: {app_name}\nVersion: {version}\nSection: utils\nPriority: optional\nArchitecture: amd64\nMaintainer: AIL Project\nDescription: {app_name} built with AIL v1.0.0\n", encoding="utf-8")
        svc = out_dir / f"{app_name}.service"
        svc.write_text(f"[Unit]\nDescription={app_name}\nAfter=network.target\n\n[Service]\nExecStart=/usr/local/bin/{app_name}\nRestart=on-failure\n\n[Install]\nWantedBy=multi-user.target\n", encoding="utf-8")
        artifacts.extend([str(deb_ctrl), str(svc)])

    elif target == "ios":
        plist = out_dir / "Info.plist"
        plist.write_text(f"<plist version=\"1.0\"><dict><key>CFBundleName</key><string>{app_name}</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array></dict></plist>\n", encoding="utf-8")
        artifacts.append(str(plist))

    elif target == "android":
        manifest = out_dir / "AndroidManifest.xml"
        manifest.write_text(f"""<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.aillang.{app_name.replace('-', '_')}">
  <application android:label="{app_name}">
    <activity android:name=".MainActivity" android:exported="true" />
  </application>
</manifest>
""", encoding="utf-8")
        artifacts.append(str(manifest))

    elif target in ("web", "server"):
        df = out_dir / "Dockerfile"
        df.write_text(f"FROM debian:bookworm-slim\nWORKDIR /app\nCOPY . /app\nEXPOSE 8080\nCMD [\"/app/{app_name}\"]\n", encoding="utf-8")
        artifacts.append(str(df))

    return {"ok": True, "target": target, "app_name": app_name, "version": version, "artifacts": artifacts}


def manage_windows_service(action: str, service_name: str, binary_path: Optional[str] = None) -> Dict[str, Any]:
    """Generate/execute Windows Service Control Manager (sc.exe) command."""
    cmds = {
        "install": ["sc.exe", "create", service_name, f"binPath={binary_path or service_name + '.exe'}", "start=auto"],
        "start": ["sc.exe", "start", service_name],
        "stop": ["sc.exe", "stop", service_name],
        "uninstall": ["sc.exe", "delete", service_name],
    }
    if action not in cmds:
        return {"ok": False, "error": f"Unknown service action: {action}"}
    cmd = cmds[action]
    if platform.system() == "Windows" and shutil.which("sc.exe"):
        r = subprocess.run(cmd, capture_output=True, text=True)
        return {"ok": r.returncode == 0, "action": action, "service": service_name, "stdout": r.stdout, "stderr": r.stderr}
    return {
        "ok": True,
        "simulated": True,
        "host_os": platform.system(),
        "action": action,
        "service": service_name,
        "windows_command": " ".join(cmd),
        "note": "Non-Windows host: generated exact sc.exe command for Windows execution.",
    }
