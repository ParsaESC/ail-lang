#!/usr/bin/env python3
"""
Deterministic SHA-256 checksum generator (`scripts/gen_checksums.py`).

Generates sorted `SHA256SUMS` lines (`<sha256>  <path>`) for one or more release
archives or directories, and supports `--verify` against an existing `SHA256SUMS`.

Usage:
  python3 scripts/gen_checksums.py <file_or_dir> [...] [-o SHA256SUMS]
  python3 scripts/gen_checksums.py --verify SHA256SUMS [--base-dir DIR]
"""
from __future__ import annotations

import argparse
import hashlib
import os
import sys
from pathlib import Path
from typing import List, Tuple


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def collect_targets(inputs: List[Path]) -> List[Tuple[str, Path]]:
    entries: List[Tuple[str, Path]] = []
    for raw in inputs:
        if raw.is_file():
            entries.append((raw.name, raw))
        elif raw.is_dir():
            base = raw.resolve()
            for dirpath, dirnames, filenames in os.walk(base):
                dirnames.sort()
                for fn in sorted(filenames):
                    fp = Path(dirpath) / fn
                    rel = fp.relative_to(base).as_posix()
                    entries.append((rel, fp))
        else:
            raise FileNotFoundError(f"Checksum target not found: {raw}")
    entries.sort(key=lambda pair: pair[0])
    return entries


def generate_sums(inputs: List[Path]) -> str:
    lines = [f"{sha256_file(fp)}  {label}" for label, fp in collect_targets(inputs)]
    return "\n".join(lines) + ("\n" if lines else "")


def verify_sums(sums_file: Path, base_dir: Path) -> Tuple[bool, int, List[str]]:
    errors: List[str] = []
    checked = 0
    for idx, line in enumerate(sums_file.read_text(encoding="utf-8").splitlines(), 1):
        s = line.strip()
        if not s:
            continue
        parts = s.split("  ", 1)
        if len(parts) != 2 or len(parts[0]) != 64:
            errors.append(f"line {idx}: malformed checksum entry")
            continue
        expected, rel = parts
        rel_path = Path(rel)
        if rel_path.is_absolute() or ".." in rel_path.parts:
            errors.append(f"line {idx}: unsafe path traversal in checksum entry '{rel}'")
            continue
        target = (base_dir / rel_path).resolve()
        try:
            target.relative_to(base_dir.resolve())
        except ValueError:
            errors.append(f"line {idx}: path escapes base directory '{rel}'")
            continue
        if not target.is_file():
            errors.append(f"{rel}: missing file")
            continue
        actual = sha256_file(target)
        checked += 1
        if actual != expected:
            errors.append(f"{rel}: expected {expected}, got {actual}")
    return (len(errors) == 0 and checked > 0), checked, errors


def main() -> int:
    ap = argparse.ArgumentParser(description="Deterministic SHA256SUMS generator & verifier")
    ap.add_argument("targets", nargs="*", type=Path, help="Files or directories to hash")
    ap.add_argument("-o", "--output", type=Path, default=None, help="Write SHA256SUMS to file")
    ap.add_argument("--verify", type=Path, default=None, help="Verify an existing SHA256SUMS file")
    ap.add_argument("--base-dir", type=Path, default=None, help="Base directory for --verify")
    args = ap.parse_args()

    if args.verify is not None:
        base = args.base_dir if args.base_dir is not None else args.verify.parent
        ok, checked, errors = verify_sums(args.verify, base)
        if ok:
            print(f"SHA256SUMS OK ({checked} verified)")
            return 0
        for e in errors:
            print(f"SHA256SUMS FAIL: {e}", file=sys.stderr)
        return 1

    if not args.targets:
        ap.error("provide at least one file/directory target or --verify")

    out = generate_sums(args.targets)
    if args.output is not None:
        args.output.write_text(out, encoding="utf-8")
    else:
        sys.stdout.write(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
