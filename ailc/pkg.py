"""
AIL Package Manager (`ail new`, `ail add`, `ail publish`).

Manages `ail.toml` manifests, `ail.lock` lockfiles, and a local/file-based
package registry with SHA-256 integrity verification and source extraction.
"""
from __future__ import annotations

import hashlib
import json
import os
import tarfile
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List, Optional


def default_registry_dir() -> Path:
    env = os.environ.get("AIL_REGISTRY")
    if env:
        return Path(env)
    return Path.home() / ".ail" / "registry"


@dataclass
class PackageManifest:
    name: str
    version: str = "0.1.0"
    edition: str = "2026"
    description: str = ""
    entry: str = "src/main.ail"
    lib: Optional[str] = None
    dependencies: Dict[str, str] = field(default_factory=dict)


def load_manifest(project_dir: Path) -> PackageManifest:
    toml_path = project_dir / "ail.toml"
    if not toml_path.exists():
        raise FileNotFoundError(f"No ail.toml found in {project_dir}")
    data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
    pkg = data.get("package", {})
    deps = data.get("dependencies", {})
    return PackageManifest(
        name=pkg.get("name", project_dir.name),
        version=pkg.get("version", "0.1.0"),
        edition=pkg.get("edition", "2026"),
        description=pkg.get("description", ""),
        entry=pkg.get("entry", "src/main.ail"),
        lib=pkg.get("lib"),
        dependencies=dict(deps),
    )


def save_manifest(project_dir: Path, m: PackageManifest) -> Path:
    lines = [
        "[package]",
        f'name = "{m.name}"',
        f'version = "{m.version}"',
        f'edition = "{m.edition}"',
        f'description = "{m.description}"',
        f'entry = "{m.entry}"',
    ]
    if m.lib:
        lines.append(f'lib = "{m.lib}"')
    lines.append("")
    lines.append("[dependencies]")
    for k, v in sorted(m.dependencies.items()):
        lines.append(f'{k} = "{v}"')
    path = project_dir / "ail.toml"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


def create_project(target_dir: Path, name: str, *, is_lib: bool = False) -> Path:
    """Scaffold a new AIL package (`ail new`)."""
    target_dir.mkdir(parents=True, exist_ok=True)
    (target_dir / "src").mkdir(exist_ok=True)
    (target_dir / "tests").mkdir(exist_ok=True)

    if is_lib:
        m = PackageManifest(name=name, version="0.1.0", description=f"AIL library {name}", entry="src/lib.ail", lib="src/lib.ail")
        (target_dir / "src" / "lib.ail").write_text(
            f'/// Library {name}\npub fn greet_value(x: i64) -> i64 {{\n    return x * 2;\n}}\n',
            encoding="utf-8",
        )
    else:
        m = PackageManifest(name=name, version="0.1.0", description=f"AIL application {name}")
        (target_dir / "src" / "main.ail").write_text(
            'use std::io;\n\nfn main() -> i64 {\n    println("Hello from AIL!");\n    return 0;\n}\n',
            encoding="utf-8",
        )
    (target_dir / "tests" / "basic_test.ail").write_text(
        '@test\nfn test_basic() {\n    assert_eq(2 + 2, 4);\n}\n',
        encoding="utf-8",
    )
    save_manifest(target_dir, m)
    return target_dir


def publish_package(project_dir: Path, registry_dir: Optional[Path] = None) -> Dict[str, str]:
    """Package and publish a project to the AIL registry with SHA-256 checksum."""
    reg = registry_dir or default_registry_dir()
    reg.mkdir(parents=True, exist_ok=True)
    m = load_manifest(project_dir)

    pkg_dir = reg / m.name / m.version
    pkg_dir.mkdir(parents=True, exist_ok=True)
    tar_path = pkg_dir / f"{m.name}-{m.version}.tar.gz"

    with tarfile.open(tar_path, "w:gz") as tf:
        for rel in ["ail.toml", "src"]:
            full = project_dir / rel
            if full.exists():
                tf.add(full, arcname=rel)

    sha256 = hashlib.sha256(tar_path.read_bytes()).hexdigest()
    meta = {
        "name": m.name,
        "version": m.version,
        "description": m.description,
        "sha256": sha256,
        "tarball": str(tar_path),
    }
    (pkg_dir / "meta.json").write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")

    # Update registry index
    idx_path = reg / "index.json"
    index = json.loads(idx_path.read_text(encoding="utf-8")) if idx_path.exists() else {}
    index.setdefault(m.name, {})[m.version] = meta
    idx_path.write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")
    return meta


def add_dependency(project_dir: Path, pkg_name: str, version: Optional[str] = None, registry_dir: Optional[Path] = None) -> Path:
    """Resolve a published package from the registry, verify SHA-256, unpack into .ail_deps/, and update ail.toml & ail.lock."""
    reg = registry_dir or default_registry_dir()
    idx_path = reg / "index.json"
    if not idx_path.exists():
        raise FileNotFoundError(f"Registry index not found at {idx_path}")
    index = json.loads(idx_path.read_text(encoding="utf-8"))
    if pkg_name not in index:
        raise KeyError(f"Package '{pkg_name}' not found in registry {reg}")

    versions = sorted(index[pkg_name].keys())
    chosen_ver = version or versions[-1]
    if chosen_ver not in index[pkg_name]:
        raise KeyError(f"Version '{chosen_ver}' of '{pkg_name}' not found (available: {versions})")

    meta = index[pkg_name][chosen_ver]
    tar_path = Path(meta["tarball"])
    actual_sha = hashlib.sha256(tar_path.read_bytes()).hexdigest()
    if actual_sha != meta["sha256"]:
        raise ValueError(f"Checksum mismatch for {pkg_name}@{chosen_ver}")

    deps_root = project_dir / ".ail_deps" / pkg_name
    deps_root.mkdir(parents=True, exist_ok=True)
    with tarfile.open(tar_path, "r:gz") as tf:
        tf.extractall(deps_root, filter="data")

    m = load_manifest(project_dir)
    m.dependencies[pkg_name] = chosen_ver
    save_manifest(project_dir, m)

    lock_path = project_dir / "ail.lock"
    lock_data = json.loads(lock_path.read_text(encoding="utf-8")) if lock_path.exists() else {"packages": {}}
    lock_data["packages"][pkg_name] = {"version": chosen_ver, "sha256": actual_sha}
    lock_path.write_text(json.dumps(lock_data, indent=2) + "\n", encoding="utf-8")
    return deps_root


def dependency_search_paths(project_dir: Path) -> List[Path]:
    deps_dir = project_dir / ".ail_deps"
    if not deps_dir.exists():
        return []
    return [deps_dir]
