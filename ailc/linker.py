"""
AIL v3.2.0 Compiler Stage 8: Deterministic Linker, Portable Host/Target Feature Detection,
Automatic Runtime Archive Maintenance, Real LLVM opt/llc Pipeline, and Cross-Compilation.
"""
from __future__ import annotations

import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import List, Optional, Tuple

from ailc.api import CodegenArtifact, CompileError, Diagnostic, LANGUAGE_VERSION, Span

HEAVY_RUNTIME_TOKENS = (
    b"ail_tensor", b"ail_parallel", b"ail_fft", b"ail_ad_", b"ail_scaled_",
    b"ail_lora_", b"ail_moe_", b"ail_elementwise_", b"ail_safetensors_",
    b"ail_gguf_", b"ail_kv_", b"ail_quantize_", b"ail_all_reduce",
    b"ail_grad_scalar", b"ail_jvp_scalar", b"ail_hessian_scalar",
    b"ail_tape_", b"ail_launch_kernel",
)


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def _is_linux() -> bool:
    return sys.platform.startswith("linux")


def _host_simd_flags() -> List[str]:
    """Detect host SIMD flags safely without assuming x86-64 AVX-512 on every host."""
    arch = platform.machine().lower()
    if arch not in ("x86_64", "amd64"):
        return []
    flags: List[str] = ["-march=native"]
    try:
        cpuinfo = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="ignore")
        if "avx512f" in cpuinfo:
            flags.append("-mavx512f")
        if "fma" in cpuinfo:
            flags.append("-mfma")
    except OSError:
        pass
    return flags


def _elf_linker_flags() -> List[str]:
    if _is_linux():
        return ["-Wl,--build-id=none"]
    return []


def _find_include_dir(header_name: str) -> Optional[Path]:
    """Locate a system header portably across multiarch Linux, macOS/Homebrew, and standard paths."""
    candidates: List[Path] = [
        Path("/usr/include"),
        Path("/usr/local/include"),
        Path("/opt/homebrew/include"),
    ]
    # Multiarch include dirs on Debian/Ubuntu (e.g. /usr/include/x86_64-linux-gnu, aarch64-linux-gnu)
    usr_inc = Path("/usr/include")
    if usr_inc.exists():
        for entry in sorted(usr_inc.iterdir()):
            if entry.is_dir() and "-linux-" in entry.name:
                candidates.append(entry)
    for d in candidates:
        if (d / header_name).exists():
            return d
    return None


def _has_openblas() -> bool:
    return _find_include_dir("cblas.h") is not None


def _has_fftw3() -> bool:
    return _find_include_dir("fftw3.h") is not None


def _runtime_source_fingerprint(root: Path) -> str:
    h = hashlib.sha256()
    for rel in ("runtime/include/ail_runtime.h", "runtime/src/ail_runtime.c", "runtime/src/ail_ai.c"):
        p = root / rel
        if p.exists():
            st = p.stat()
            h.update(f"{rel}:{st.st_mtime_ns}:{st.st_size};".encode())
    return h.hexdigest()[:16]


def _rebuild_archive(lib_file: Path, objs: List[Path]) -> None:
    if lib_file.exists():
        lib_file.unlink()
    subprocess.run(["ar", "rcs", str(lib_file), *[str(o) for o in objs]], check=True, capture_output=True, text=True)


def ensure_runtime_built(lite: bool = False, noblas: bool = False) -> Tuple[Path, Path]:
    """Ensure runtime archives (libailrt.a, libailrt_noblas.a, or libailrt_lite.a) are up-to-date."""
    root = repo_root()
    inc_dir = root / "runtime" / "include"
    hdr_rt = inc_dir / "ail_runtime.h"
    src_rt = root / "runtime" / "src" / "ail_runtime.c"
    src_ai = root / "runtime" / "src" / "ail_ai.c"
    newest_src = max(hdr_rt.stat().st_mtime, src_rt.stat().st_mtime, src_ai.stat().st_mtime)
    simd_flags = _host_simd_flags()

    if lite:
        obj_lite = root / "runtime" / "libailrt_lite.o"
        lib_lite = root / "runtime" / "libailrt_lite.a"
        if not lib_lite.exists() or newest_src > lib_lite.stat().st_mtime:
            flags = ["-std=c11", "-O3", *simd_flags, "-fPIC", "-Wno-unknown-pragmas", "-I", str(inc_dir)]
            subprocess.run(["gcc", *flags, "-c", str(src_rt), "-o", str(obj_lite)], check=True, capture_output=True, text=True)
            _rebuild_archive(lib_lite, [obj_lite])
        return inc_dir, lib_lite

    if noblas:
        obj_rt = root / "runtime" / "libailrt_nb.o"
        obj_ai = root / "runtime" / "libailai_nb.o"
        lib_nb = root / "runtime" / "libailrt_noblas.a"
        if not lib_nb.exists() or newest_src > lib_nb.stat().st_mtime:
            flags = ["-std=c11", "-O3", *simd_flags, "-fopenmp", "-fPIC", "-ffunction-sections", "-fdata-sections", "-I", str(inc_dir)]
            fftw_inc = _find_include_dir("fftw3.h")
            if fftw_inc is not None:
                flags.extend(["-DAIL_USE_FFTW3", "-I", str(fftw_inc)])
            subprocess.run(["gcc", *flags, "-c", str(src_rt), "-o", str(obj_rt)], check=True, capture_output=True, text=True)
            subprocess.run(["gcc", *flags, "-c", str(src_ai), "-o", str(obj_ai)], check=True, capture_output=True, text=True)
            _rebuild_archive(lib_nb, [obj_rt, obj_ai])
        return inc_dir, lib_nb

    obj_rt = root / "runtime" / "libailrt.o"
    obj_ai = root / "runtime" / "libailai.o"
    lib_file = root / "runtime" / "libailrt.a"
    if not lib_file.exists() or newest_src > lib_file.stat().st_mtime:
        flags = ["-std=c11", "-O3", *simd_flags, "-fopenmp", "-fPIC", "-ffunction-sections", "-fdata-sections", "-I", str(inc_dir)]
        cblas_inc = _find_include_dir("cblas.h")
        if cblas_inc is not None:
            flags.extend(["-DAIL_USE_OPENBLAS", "-I", str(cblas_inc)])
        fftw_inc = _find_include_dir("fftw3.h")
        if fftw_inc is not None:
            flags.extend(["-DAIL_USE_FFTW3", "-I", str(fftw_inc)])
        subprocess.run(["gcc", *flags, "-c", str(src_rt), "-o", str(obj_rt)], check=True, capture_output=True, text=True)
        subprocess.run(["gcc", *flags, "-c", str(src_ai), "-o", str(obj_ai)], check=True, capture_output=True, text=True)
        _rebuild_archive(lib_file, [obj_rt, obj_ai])
    return inc_dir, lib_file


def link_llvm_native(ll_content: bytes, output_path: Path, release: bool = True) -> Path:
    """Compile LLVM IR (.ll) through real `opt -O3` -> `llc -filetype=obj` -> native binary."""
    if not shutil.which("opt") or not shutil.which("llc"):
        raise CompileError([
            Diagnostic(
                "E0602", "error",
                "LLVM native compilation requires `opt` and `llc` on PATH",
                Span(str(output_path), 1, 1),
                root_cause="Missing LLVM toolchain binaries (opt/llc)",
                repair_hint="Install LLVM (e.g., `apt-get install llvm`) or emit .ll with `-o out.ll`",
            )
        ])
    inc_dir, lib_lite = ensure_runtime_built(lite=True)
    output_path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ail_llvm_") as tmpdir:
        tmp = Path(tmpdir)
        ll_in = tmp / "module.ll"
        bc_opt = tmp / "module.opt.bc"
        obj_out = tmp / "module.o"
        ll_in.write_bytes(ll_content)

        opt_level = "-O3" if release else "-O1"
        r1 = subprocess.run(["opt", opt_level, str(ll_in), "-o", str(bc_opt)], capture_output=True, text=True)
        if r1.returncode != 0:
            raise CompileError([Diagnostic("E0602", "error", f"LLVM opt failed:\n{r1.stderr}", Span(str(output_path), 1, 1))])

        r2 = subprocess.run(
            ["llc", "-filetype=obj", "-relocation-model=pic", str(bc_opt), "-o", str(obj_out)],
            capture_output=True, text=True,
        )
        if r2.returncode != 0:
            raise CompileError([Diagnostic("E0602", "error", f"LLVM llc failed:\n{r2.stderr}", Span(str(output_path), 1, 1))])

        link_cmd = ["gcc", *_elf_linker_flags(), str(obj_out), str(lib_lite), "-lm", "-pthread", "-o", str(output_path)]
        r3 = subprocess.run(link_cmd, capture_output=True, text=True)
        if r3.returncode != 0:
            raise CompileError([Diagnostic("E0602", "error", f"LLVM native link failed:\n{r3.stderr}", Span(str(output_path), 1, 1))])
    return output_path


def link_artifact(
    artifact: CodegenArtifact,
    output_path: Path,
    *,
    release: bool = False,
    debug: bool = False,
    shared: bool = False,
    extra_c_files: Optional[List[str]] = None,
    use_cache: bool = True,
) -> Path:
    """Materialize and link a CodegenArtifact to `output_path` deterministically."""
    output_path.parent.mkdir(parents=True, exist_ok=True)

    # Real LLVM native execution if target is llvm and output is not .ll
    if artifact.target == "llvm" and output_path.suffix != ".ll":
        return link_llvm_native(artifact.content, output_path, release=release)

    if artifact.target != "native" or artifact.is_binary:
        output_path.write_bytes(artifact.content)
        return output_path

    needs_heavy = any(tok in artifact.content for tok in HEAVY_RUNTIME_TOKENS)
    needs_blas = (b"ail_tensor_matmul(" in artifact.content) or (b"ail_tensor_f32_matmul(" in artifact.content)
    needs_fftw = b"ail_fft_1d_bench" in artifact.content

    if not needs_heavy:
        inc_dir, lib_file = ensure_runtime_built(lite=True)
    elif not needs_blas:
        inc_dir, lib_file = ensure_runtime_built(lite=False, noblas=True)
    else:
        inc_dir, lib_file = ensure_runtime_built(lite=False, noblas=False)

    simd_flags = _host_simd_flags() if release else []
    elf_flags = _elf_linker_flags()

    # Deterministic SHA-256 incremental build cache (includes runtime fingerprint, compiler version & link flags)
    rt_fp = _runtime_source_fingerprint(repo_root())
    cache_key_hasher = hashlib.sha256()
    cache_key_hasher.update(artifact.content)
    cache_key_hasher.update(
        f"ver={LANGUAGE_VERSION};rt={rt_fp};heavy={needs_heavy};blas={needs_blas};fftw={needs_fftw};"
        f"rel={release};dbg={debug};sh={shared};simd={simd_flags};ec={extra_c_files or []}".encode()
    )
    if extra_c_files:
        for ec in extra_c_files:
            p = Path(ec)
            if p.exists():
                cache_key_hasher.update(p.read_bytes())
    cache_key = cache_key_hasher.hexdigest()[:24]
    cache_dir = repo_root() / ".ail_cache"
    cached_bin = cache_dir / f"{cache_key}.bin"

    if use_cache and cached_bin.exists():
        shutil.copy2(cached_bin, output_path)
        return output_path

    with tempfile.TemporaryDirectory(prefix="ail_link_") as tmpdir:
        c_path = Path(tmpdir) / "module.c"
        c_path.write_bytes(artifact.content)

        cmd = ["gcc", "-std=c11", "-frandom-seed=ail32", *elf_flags]
        if debug:
            cmd.extend(["-g", "-O0"])
        elif release:
            cmd.extend(["-O3", *simd_flags])
            if needs_heavy:
                cmd.append("-fopenmp")
        else:
            cmd.append("-O2")
            if needs_heavy:
                cmd.append("-fopenmp")

        if shared:
            cmd.extend(["-shared", "-fPIC"])

        cmd.extend(["-I", str(inc_dir), str(c_path)])
        if extra_c_files:
            cmd.extend(extra_c_files)
        cmd.append(str(lib_file))
        if needs_heavy:
            cmd.append("-fopenmp")
            if _is_linux():
                cmd.extend(["-Wl,--gc-sections", "-Wl,--as-needed"])
            if _has_openblas() and needs_blas:
                cmd.append("-lopenblas")
            if _has_fftw3():
                cmd.extend(["-lfftw3_omp", "-lfftw3"])
        cmd.extend(["-pthread", "-lm", "-o", str(output_path)])

        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            raise CompileError([
                Diagnostic(
                    "E0601", "error",
                    f"Native link failed:\n{res.stderr}",
                    Span(str(output_path), 1, 1),
                    root_cause="System C linker returned non-zero exit code",
                    repair_hint="Check extern C signatures or missing C source files (--link-c)",
                )
            ])

    if use_cache:
        cache_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(output_path, cached_bin)
    return output_path
