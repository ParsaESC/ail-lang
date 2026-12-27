//! AIL v4.14.0 Zero-Dependency Project Scaffolding, `ail.toml` Parser & Reproducible `ail.lock` (`ailc-pkg`).
//! Compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates.

extern crate ailc_hir;

use ailc_hir::Sha256;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DepSpec {
    pub name: String,
    pub path: String,
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub entry: String,
    pub release: bool,
    pub dependencies: BTreeMap<String, DepSpec>,
}

#[derive(Debug, Clone)]
pub struct LockEntry {
    pub name: String,
    pub version: String,
    pub path: String,
    pub sha256: String,
    pub files: usize,
}

#[derive(Debug, Clone)]
pub struct Lockfile {
    pub lock_version: u32,
    pub packages: Vec<LockEntry>,
}

#[derive(Debug, Clone)]
pub struct InitResult {
    pub project_dir: PathBuf,
    pub name: String,
    pub template: String,
    pub files_created: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct WorkspaceContext {
    pub project_dir: PathBuf,
    pub manifest: Manifest,
    pub entry_file: PathBuf,
    pub search_paths: Vec<PathBuf>,
}

fn esc_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

pub fn format_pkg_error_json(msg: &str, line: usize, fix: &str) -> String {
    format!(
        "{{\"ok\":false,\"e\":[{{\"c\":\"E0501\",\"l\":{},\"col\":1,\"m\":\"{}\",\"fix\":\"{}\"}}]}}",
        line.max(1),
        esc_json(msg),
        esc_json(fix)
    )
}

// ── Project Scaffolding (`ailc-rs init`) ────────────────────────────────

fn sanitize_ident(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if i == 0 && ch.is_ascii_digit() {
                out.push('_');
            }
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

pub fn init_project(target_dir: &Path, template: &str) -> Result<InitResult, String> {
    if template != "cli" && template != "lib" {
        return Err(format!(
            "unknown template '{}': expected 'cli' or 'lib'",
            template
        ));
    }

    if target_dir.exists() {
        if !target_dir.is_dir() {
            return Err(format!(
                "target path exists and is not a directory: {}",
                target_dir.display()
            ));
        }
        let mut rd = fs::read_dir(target_dir)
            .map_err(|e| format!("failed to inspect {}: {}", target_dir.display(), e))?;
        if rd.next().is_some() {
            return Err(format!(
                "refusing to initialize non-empty directory: {}",
                target_dir.display()
            ));
        }
    }

    let pkg_name = target_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("ail_project")
        .to_string();
    let ident = sanitize_ident(&pkg_name);

    let src_dir = target_dir.join("src");
    let tests_dir = target_dir.join("tests");
    fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create {}: {}", src_dir.display(), e))?;
    fs::create_dir_all(&tests_dir)
        .map_err(|e| format!("failed to create {}: {}", tests_dir.display(), e))?;

    let (entry_rel, entry_code, test_code) = if template == "cli" {
        (
            "src/main.ail",
            format!(
                "fn greet(n: i64) -> i64 = n + 1;\n\nfn main() {{\n    println(f\"Hello from {}! count={{greet(41)}}\");\n}}\n",
                pkg_name
            ),
            "fn main() {\n    assert_eq(2 + 2, 4);\n    println(\"basic test ok\");\n}\n".to_string(),
        )
    } else {
        (
            "src/lib.ail",
            format!(
                "pub fn {}_add(a: i64, b: i64) -> i64 = a + b;\n",
                ident
            ),
            format!(
                "use lib;\n\nfn main() {{\n    assert_eq({}_add(20, 22), 42);\n    println(\"lib test ok\");\n}}\n",
                ident
            ),
        )
    };

    let manifest_toml = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\n[build]\nentry = \"{}\"\nrelease = false\n",
        pkg_name, entry_rel
    );
    let gitignore = "/target/\n*.o\n*.out\n*.exe\n.ail_cache/\n";

    fs::write(target_dir.join("ail.toml"), &manifest_toml)
        .map_err(|e| format!("failed to write ail.toml: {}", e))?;
    fs::write(target_dir.join(entry_rel), &entry_code)
        .map_err(|e| format!("failed to write {}: {}", entry_rel, e))?;
    fs::write(target_dir.join("tests/basic.ail"), &test_code)
        .map_err(|e| format!("failed to write tests/basic.ail: {}", e))?;
    fs::write(target_dir.join(".gitignore"), gitignore)
        .map_err(|e| format!("failed to write .gitignore: {}", e))?;

    Ok(InitResult {
        project_dir: target_dir.to_path_buf(),
        name: pkg_name,
        template: template.to_string(),
        files_created: vec![
            "ail.toml".to_string(),
            entry_rel.to_string(),
            "tests/basic.ail".to_string(),
            ".gitignore".to_string(),
        ],
    })
}

// ── Strict Minimal TOML Parser (`ail.toml`) ─────────────────────────────

fn strip_toml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b'#' {
            return &line[..i];
        }
    }
    line
}

fn parse_toml_string(val: &str, line_no: usize) -> Result<String, (usize, String)> {
    let t = val.trim();
    if t.len() < 2 || !t.starts_with('"') || !t.ends_with('"') {
        return Err((
            line_no,
            format!("expected quoted string, got '{}'", t),
        ));
    }
    let inner = &t[1..t.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err((
                        line_no,
                        format!("unsupported escape '\\{}' in string", other),
                    ))
                }
                None => return Err((line_no, "unterminated escape in string".to_string())),
            }
        } else if c == '"' {
            return Err((line_no, "unescaped quote inside string".to_string()));
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn parse_inline_table(val: &str, line_no: usize) -> Result<BTreeMap<String, String>, (usize, String)> {
    let t = val.trim();
    if !t.starts_with('{') || !t.ends_with('}') {
        return Err((
            line_no,
            format!("expected inline table '{{ path = \"...\" }}', got '{}'", t),
        ));
    }
    let inner = t[1..t.len() - 1].trim();
    let mut map = BTreeMap::new();
    if inner.is_empty() {
        return Ok(map);
    }
    // Split on top-level commas (outside quotes)
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for (i, b) in inner.bytes().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b',' {
            parts.push(&inner[start..i]);
            start = i + 1;
        }
    }
    if in_str {
        return Err((line_no, "unterminated string in inline table".to_string()));
    }
    parts.push(&inner[start..]);

    for part in parts {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let (k, v) = p
            .split_once('=')
            .ok_or_else(|| (line_no, format!("expected 'key = value' in inline table, got '{}'", p)))?;
        let key = k.trim();
        if key.is_empty() {
            return Err((line_no, "empty key in inline table".to_string()));
        }
        let sval = parse_toml_string(v, line_no)?;
        map.insert(key.to_string(), sval);
    }
    Ok(map)
}

pub fn parse_manifest_str(content: &str) -> Result<Manifest, (usize, String)> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version = "0.1.0".to_string();
    let mut edition = "2024".to_string();
    let mut entry = "src/main.ail".to_string();
    let mut release = false;
    let mut dependencies: BTreeMap<String, DepSpec> = BTreeMap::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') || line.starts_with("[[") {
                return Err((line_no, format!("malformed section header '{}'", line)));
            }
            let sec = line[1..line.len() - 1].trim();
            if sec != "package" && sec != "dependencies" && sec != "build" {
                return Err((
                    line_no,
                    format!(
                        "unknown section '[{}]': expected [package], [dependencies], or [build]",
                        sec
                    ),
                ));
            }
            section = sec.to_string();
            continue;
        }
        if section.is_empty() {
            return Err((
                line_no,
                "key-value pair outside any [section] header".to_string(),
            ));
        }
        let (k_raw, v_raw) = line
            .split_once('=')
            .ok_or_else(|| (line_no, format!("expected 'key = value', got '{}'", line)))?;
        let key = k_raw.trim();
        let val = v_raw.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err((line_no, format!("invalid key '{}'", key)));
        }
        let fq_key = format!("{}.{}", section, key);
        if !seen_keys.insert(fq_key) {
            return Err((line_no, format!("duplicate key '{}' in [{}]", key, section)));
        }

        match section.as_str() {
            "package" => match key {
                "name" => name = Some(parse_toml_string(val, line_no)?),
                "version" => version = parse_toml_string(val, line_no)?,
                "edition" => edition = parse_toml_string(val, line_no)?,
                _ => {
                    return Err((
                        line_no,
                        format!("unknown key '{}' in [package]", key),
                    ))
                }
            },
            "build" => match key {
                "entry" => entry = parse_toml_string(val, line_no)?,
                "release" => match val {
                    "true" => release = true,
                    "false" => release = false,
                    _ => {
                        return Err((
                            line_no,
                            format!("expected boolean true/false for build.release, got '{}'", val),
                        ))
                    }
                },
                _ => {
                    return Err((
                        line_no,
                        format!("unknown key '{}' in [build]", key),
                    ))
                }
            },
            "dependencies" => {
                let tbl = parse_inline_table(val, line_no)?;
                let dep_path = tbl
                    .get("path")
                    .cloned()
                    .ok_or_else(|| (line_no, format!("dependency '{}' requires a 'path' field", key)))?;
                let dep_ver = tbl
                    .get("version")
                    .cloned()
                    .unwrap_or_else(|| "0.1.0".to_string());
                for tk in tbl.keys() {
                    if tk != "path" && tk != "version" {
                        return Err((
                            line_no,
                            format!("unknown dependency field '{}' for '{}'", tk, key),
                        ));
                    }
                }
                dependencies.insert(
                    key.to_string(),
                    DepSpec {
                        name: key.to_string(),
                        path: dep_path,
                        version: dep_ver,
                    },
                );
            }
            _ => unreachable!(),
        }
    }

    let pkg_name = name.ok_or_else(|| (1usize, "missing required field 'package.name'".to_string()))?;
    if pkg_name.is_empty()
        || pkg_name.contains('\0')
        || !pkg_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err((1, format!("invalid 'package.name': '{}' (use [A-Za-z0-9_-])", pkg_name)));
    }
    if entry.contains('\0')
        || Path::new(&entry).is_absolute()
        || entry.split(|c| c == '/' || c == '\\').any(|seg| seg == "..")
    {
        return Err((1, format!("unsafe 'build.entry' path '{}': must stay inside project directory", entry)));
    }
    for (dep_k, dep_v) in &dependencies {
        if dep_v.path.contains('\0') || Path::new(&dep_v.path).is_absolute() {
            return Err((1, format!("unsafe dependency '{}' path '{}': absolute or NUL path rejected", dep_k, dep_v.path)));
        }
        let parent_hops = dep_v.path.split(|c| c == '/' || c == '\\').filter(|&seg| seg == "..").count();
        if parent_hops > 1 {
            return Err((1, format!("unsafe dependency '{}' path '{}': multi-level '..' traversal rejected", dep_k, dep_v.path)));
        }
    }

    Ok(Manifest {
        name: pkg_name,
        version,
        edition,
        entry,
        release,
        dependencies,
    })
}

pub fn parse_manifest(manifest_path: &Path) -> Result<Manifest, (usize, String)> {
    let content = fs::read_to_string(manifest_path)
        .map_err(|e| (1, format!("failed to read {}: {}", manifest_path.display(), e)))?;
    parse_manifest_str(&content)
}

// ── Reproducible `ail.lock` (Canonical Transitive SHA-256) ──────────────

fn collect_pkg_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = Vec::new();
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory {}: {}", dir.display(), e))?;
    for entry in rd.flatten() {
        entries.push(entry.path());
    }
    entries.sort();
    for p in entries {
        if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
            if matches!(
                fname,
                "target" | ".git" | ".ail_cache" | "node_modules" | "__pycache__" | "dist"
            ) {
                continue;
            }
        }
        if p.is_dir() {
            collect_pkg_files(root, &p, out)?;
        } else if p.is_file() {
            let is_ail = p.extension().and_then(|s| s.to_str()) == Some("ail");
            let is_manifest = p == root.join("ail.toml");
            if is_ail || is_manifest {
                out.push(p);
            }
        }
    }
    Ok(())
}

fn hash_package_dir(pkg_dir: &Path) -> Result<(String, usize), String> {
    let mut files = Vec::new();
    collect_pkg_files(pkg_dir, pkg_dir, &mut files)?;
    // Sort deterministically by normalized relative path
    let mut rel_files: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(pkg_dir)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, p)
        })
        .collect();
    rel_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (rel, full) in &rel_files {
        let bytes = fs::read(full)
            .map_err(|e| format!("failed to read {}: {}", full.display(), e))?;
        hasher.update(rel.as_bytes());
        hasher.update(&[0u8]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0xFFu8]);
    }
    Ok((hasher.finish_hex(), rel_files.len()))
}

fn collect_transitive_deps(
    base_dir: &Path,
    manifest: &Manifest,
    visited: &mut HashSet<PathBuf>,
    entries: &mut BTreeMap<String, LockEntry>,
    search_paths: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for (dep_name, dep) in &manifest.dependencies {
        let dep_dir = base_dir.join(&dep.path);
        if !dep_dir.is_dir() {
            return Err(format!(
                "dependency '{}' path not found: {}",
                dep_name,
                dep_dir.display()
            ));
        }
        let canon = fs::canonicalize(&dep_dir).unwrap_or_else(|_| dep_dir.clone());
        // Add dep_dir and dep_dir/src to search_paths
        if !search_paths.contains(&canon) {
            search_paths.push(canon.clone());
        }
        let src_sub = canon.join("src");
        if src_sub.is_dir() && !search_paths.contains(&src_sub) {
            search_paths.push(src_sub);
        }

        if !visited.insert(canon.clone()) {
            continue;
        }

        let dep_manifest_path = canon.join("ail.toml");
        let (eff_version, dep_manifest_opt) = if dep_manifest_path.is_file() {
            let dm = parse_manifest(&dep_manifest_path)
                .map_err(|(l, m)| format!("{}:{}: {}", dep_manifest_path.display(), l, m))?;
            (dm.version.clone(), Some(dm))
        } else {
            (dep.version.clone(), None)
        };

        let (sha256, files) = hash_package_dir(&canon)?;
        entries.insert(
            dep_name.clone(),
            LockEntry {
                name: dep_name.clone(),
                version: eff_version,
                path: dep.path.replace('\\', "/"),
                sha256,
                files,
            },
        );

        if let Some(dm) = dep_manifest_opt {
            collect_transitive_deps(&canon, &dm, visited, entries, search_paths)?;
        }
    }
    Ok(())
}

pub fn compute_lockfile(project_dir: &Path) -> Result<(Lockfile, Vec<PathBuf>), String> {
    let manifest_path = project_dir.join("ail.toml");
    let manifest = parse_manifest(&manifest_path)
        .map_err(|(l, m)| format!("{}:{}: {}", manifest_path.display(), l, m))?;

    let canon_root = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut visited = HashSet::new();
    visited.insert(canon_root.clone());

    let mut search_paths = Vec::new();
    search_paths.push(canon_root.clone());
    let root_src = canon_root.join("src");
    if root_src.is_dir() {
        search_paths.push(root_src);
    }

    let mut entries = BTreeMap::new();
    let (root_sha, root_files) = hash_package_dir(&canon_root)?;
    entries.insert(
        manifest.name.clone(),
        LockEntry {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            path: ".".to_string(),
            sha256: root_sha,
            files: root_files,
        },
    );

    collect_transitive_deps(
        &canon_root,
        &manifest,
        &mut visited,
        &mut entries,
        &mut search_paths,
    )?;

    Ok((
        Lockfile {
            lock_version: 1,
            packages: entries.into_values().collect(),
        },
        search_paths,
    ))
}

pub fn render_lockfile(lock: &Lockfile) -> String {
    let mut out = String::new();
    out.push_str("# Automatically generated by ailc-rs. Do not edit manually.\n");
    out.push_str(&format!("lock_version = {}\n", lock.lock_version));
    for pkg in &lock.packages {
        out.push_str("\n[[package]]\n");
        out.push_str(&format!("name = \"{}\"\n", pkg.name));
        out.push_str(&format!("version = \"{}\"\n", pkg.version));
        out.push_str(&format!("path = \"{}\"\n", pkg.path));
        out.push_str(&format!("sha256 = \"{}\"\n", pkg.sha256));
        out.push_str(&format!("files = {}\n", pkg.files));
    }
    out
}

pub fn parse_lockfile_str(content: &str) -> Result<Lockfile, String> {
    let mut lock_version = 1u32;
    let mut packages: Vec<LockEntry> = Vec::new();
    let mut cur: Option<(String, String, String, String, usize)> = None;

    for (idx, raw) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[package]]" {
            if let Some((name, version, path, sha256, files)) = cur.take() {
                packages.push(LockEntry {
                    name,
                    version,
                    path,
                    sha256,
                    files,
                });
            }
            cur = Some((
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                0,
            ));
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("ail.lock:{}: malformed line '{}'", line_no, line))?;
        let key = k.trim();
        let val = v.trim();
        if let Some(ref mut c) = cur {
            match key {
                "name" => c.0 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "version" => c.1 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "path" => c.2 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "sha256" => c.3 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "files" => {
                    c.4 = val
                        .parse::<usize>()
                        .map_err(|_| format!("ail.lock:{}: invalid files count", line_no))?
                }
                _ => return Err(format!("ail.lock:{}: unknown field '{}'", line_no, key)),
            }
        } else if key == "lock_version" {
            lock_version = val
                .parse::<u32>()
                .map_err(|_| format!("ail.lock:{}: invalid lock_version", line_no))?;
        }
    }
    if let Some((name, version, path, sha256, files)) = cur.take() {
        packages.push(LockEntry {
            name,
            version,
            path,
            sha256,
            files,
        });
    }
    Ok(Lockfile {
        lock_version,
        packages,
    })
}

pub fn write_lockfile(project_dir: &Path) -> Result<Lockfile, String> {
    let (lock, _) = compute_lockfile(project_dir)?;
    let rendered = render_lockfile(&lock);
    let lock_path = project_dir.join("ail.lock");
    fs::write(&lock_path, rendered)
        .map_err(|e| format!("failed to write {}: {}", lock_path.display(), e))?;
    Ok(lock)
}

pub fn verify_lockfile(project_dir: &Path) -> Result<(Lockfile, Vec<PathBuf>), String> {
    let lock_path = project_dir.join("ail.lock");
    if !lock_path.is_file() {
        return Err(format!(
            "--locked requires an existing ail.lock in {}",
            project_dir.display()
        ));
    }
    let existing_text = fs::read_to_string(&lock_path)
        .map_err(|e| format!("failed to read {}: {}", lock_path.display(), e))?;
    let existing = parse_lockfile_str(&existing_text)?;
    let (computed, search_paths) = compute_lockfile(project_dir)?;

    if existing.packages.len() != computed.packages.len() {
        return Err(format!(
            "ail.lock mismatch: locked {} package(s), found {} package(s)",
            existing.packages.len(),
            computed.packages.len()
        ));
    }

    for (a, b) in existing.packages.iter().zip(computed.packages.iter()) {
        if a.name != b.name || a.version != b.version || a.sha256 != b.sha256 || a.files != b.files
        {
            return Err(format!(
                "ail.lock verification failed for package '{}': expected sha256={} (files={}), actual sha256={} (files={})",
                b.name, a.sha256, a.files, b.sha256, b.files
            ));
        }
    }
    Ok((computed, search_paths))
}

// ── Workspace-Aware Resolution ──────────────────────────────────────────

pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    if start.is_file() {
        if start.file_name().and_then(|s| s.to_str()) == Some("ail.toml") {
            return start.parent().map(|p| p.to_path_buf());
        }
        // Check immediate parent or grandparent (e.g., src/main.ail -> project root)
        let mut cur = start.parent()?.to_path_buf();
        for _ in 0..3 {
            if cur.join("ail.toml").is_file() {
                return Some(cur);
            }
            if !cur.pop() {
                break;
            }
        }
        return None;
    }
    if start.is_dir() && start.join("ail.toml").is_file() {
        return Some(start.to_path_buf());
    }
    None
}

pub fn load_workspace(project_dir: &Path, locked: bool) -> Result<WorkspaceContext, String> {
    let manifest_path = project_dir.join("ail.toml");
    let manifest = parse_manifest(&manifest_path)
        .map_err(|(l, m)| format!("{}:{}: {}", manifest_path.display(), l, m))?;

    let search_paths = if locked {
        let (_, sp) = verify_lockfile(project_dir)?;
        sp
    } else {
        let (lock, sp) = compute_lockfile(project_dir)?;
        // Deterministically write/update ail.lock on unlocked project operations
        let lock_path = project_dir.join("ail.lock");
        let rendered = render_lockfile(&lock);
        let needs_write = fs::read_to_string(&lock_path)
            .map(|old| old != rendered)
            .unwrap_or(true);
        if needs_write {
            let _ = fs::write(&lock_path, rendered);
        }
        sp
    };

    let entry_file = project_dir.join(&manifest.entry);
    if !entry_file.is_file() {
        return Err(format!(
            "manifest build.entry not found: {}",
            entry_file.display()
        ));
    }

    Ok(WorkspaceContext {
        project_dir: project_dir.to_path_buf(),
        manifest,
        entry_file,
        search_paths,
    })
}
