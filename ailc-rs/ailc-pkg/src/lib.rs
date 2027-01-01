//! AIL v4.14.0 Zero-Dependency Project Scaffolding, `ail.toml` Parser & Reproducible `ail.lock` (`ailc-pkg`).
//! Compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates.

extern crate ailc_hir;

pub mod solver;

use ailc_hir::Sha256;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub enum DepSource {
    Path,
    Git { url: String, rev: String },
    Registry { package: String, index: String },
}

#[derive(Debug, Clone)]
pub struct DepSpec {
    pub name: String,
    pub path: String,
    pub version: String,
    /// False when `version` is the 0.1.0 default (field omitted): an
    /// omitted version is not a constraint and is never checked.
    pub version_explicit: bool,
    pub source: DepSource,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub entry: String,
    pub release: bool,
    pub registry_index: Option<String>,
    pub dependencies: BTreeMap<String, DepSpec>,
}

#[derive(Debug, Clone)]
pub struct LockEntry {
    pub name: String,
    pub version: String,
    pub path: String,
    pub source: String,
    pub sha256: String,
    pub files: usize,
}

#[derive(Debug, Clone)]
pub struct PublishReport {
    pub name: String,
    pub version: String,
    pub tarball: PathBuf,
    pub sha256: String,
    pub files: Vec<String>,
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
    format_pkg_error_json_code(msg, line, fix, pkg_error_code(msg))
}

/// Compact diagnostic code for a package error: E0502 for version
/// conflicts (diamond deps resolving one name two ways), E0501 otherwise.
pub fn pkg_error_code(msg: &str) -> &'static str {
    if msg.starts_with("version conflict") { "E0502" } else { "E0501" }
}

pub fn format_pkg_error_json_code(msg: &str, line: usize, fix: &str, code: &str) -> String {
    format!(
        "{{\"ok\":false,\"e\":[{{\"c\":\"{}\",\"l\":{},\"col\":1,\"m\":\"{}\",\"fix\":\"{}\"}}]}}",
        code,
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

/// A version string ends up in filesystem paths (registry cache dir
/// `name-version-sha`, publish tarball `name-version.tar.gz`), so it must
/// never carry path separators or traversal: charset `[A-Za-z0-9._+-]`
/// only (covers semver prerelease/build metadata), no `..`, and it must
/// start with an alphanumeric.
pub fn validate_version(version: &str) -> Result<(), String> {
    let ok = !version.is_empty()
        && version.len() <= 128
        && version
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        && !version.contains("..");
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid version '{}': use [A-Za-z0-9._+-] with no '..'",
            version
        ))
    }
}

/// Allowlist for git dependency URLs. Anything else — above all
/// `ext::command`, which makes git execute an arbitrary command, plus
/// `fd::`, plaintext `http://`/`git://`, and option-like `-...` values —
/// is rejected before git ever sees it. Allowed: `https://`, `ssh://`,
/// scp-like `git@host:path`, `file://`, and local filesystem paths
/// (absolute, `./`, `../`, `~/`, Windows drive, or a plain relative path
/// with no scheme-like `:` before the first `/`).
pub fn validate_git_url(url: &str) -> Result<(), String> {
    let reject = || {
        Err(format!(
            "unsafe git dependency url '{}': allowed forms are https://, ssh://, git@host:path, file://, or a local path",
            url
        ))
    };
    if url.is_empty()
        || url.starts_with('-')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return reject();
    }
    for scheme in ["https://", "ssh://", "file://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            // Require a non-empty authority/path and no option-like host.
            let authority = rest.split('/').next().unwrap_or("");
            if rest.is_empty()
                || authority.starts_with('-')
                || (scheme != "file://" && authority.is_empty())
            {
                return reject();
            }
            return Ok(());
        }
    }
    if let Some(rest) = url.strip_prefix("git@") {
        // scp-like syntax: git@host:path
        return match rest.split_once(':') {
            Some((host, path))
                if !host.is_empty()
                    && host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                    && !path.is_empty()
                    && !path.starts_with('-') =>
            {
                Ok(())
            }
            _ => reject(),
        };
    }
    // Windows drive path, e.g. C:\repos\lib or C:/repos/lib.
    let bytes = url.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return Ok(());
    }
    // Local paths: absolute, explicitly relative, or home-relative.
    if url.starts_with('/')
        || url.starts_with("./")
        || url.starts_with("../")
        || url.starts_with("~/")
        || url == "."
        || url == ".."
    {
        return Ok(());
    }
    // Plain relative path (e.g. `vendor/lib`, `lib.git`): allowed only
    // when no `:` appears before the first `/`, since `scheme:...`
    // (ext::, fd::, http:...) is how git transports are selected.
    let first_slash = url.find('/').unwrap_or(url.len());
    if !url[..first_slash].contains(':') {
        return Ok(());
    }
    reject()
}

pub fn parse_manifest_str(content: &str) -> Result<Manifest, (usize, String)> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version = "0.1.0".to_string();
    let mut edition = "2024".to_string();
    let mut entry = "src/main.ail".to_string();
    let mut release = false;
    let mut registry_index: Option<String> = None;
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
            if sec != "package" && sec != "dependencies" && sec != "build" && sec != "registry" {
                return Err((
                    line_no,
                    format!(
                        "unknown section '[{}]': expected [package], [dependencies], [build], or [registry]",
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
            "registry" => match key {
                "index" => registry_index = Some(parse_toml_string(val, line_no)?),
                _ => {
                    return Err((
                        line_no,
                        format!("unknown key '{}' in [registry]", key),
                    ))
                }
            },
            "dependencies" => {
                // Shorthand: dep = "1.2.3" means registry package of same name.
                let tbl = if val.starts_with('"') {
                    let mut m = BTreeMap::new();
                    m.insert("version".to_string(), parse_toml_string(val, line_no)?);
                    m.insert("registry".to_string(), key.to_string());
                    m
                } else {
                    parse_inline_table(val, line_no)?
                };
                for tk in tbl.keys() {
                    if !matches!(
                        tk.as_str(),
                        "path" | "version" | "git" | "rev" | "tag" | "registry" | "index"
                    ) {
                        return Err((
                            line_no,
                            format!("unknown dependency field '{}' for '{}'", tk, key),
                        ));
                    }
                }
                let dep_ver_explicit = tbl.contains_key("version");
                let dep_ver = tbl
                    .get("version")
                    .cloned()
                    .unwrap_or_else(|| "0.1.0".to_string());
                let kinds = ["path", "git", "registry"]
                    .iter()
                    .filter(|k| tbl.contains_key(**k))
                    .count();
                if kinds != 1 {
                    return Err((
                        line_no,
                        format!(
                            "dependency '{}' needs exactly one of 'path', 'git', or 'registry'",
                            key
                        ),
                    ));
                }
                let (dep_path, source) = if let Some(p) = tbl.get("path") {
                    (p.clone(), DepSource::Path)
                } else if let Some(url) = tbl.get("git") {
                    let rev = match (tbl.get("rev"), tbl.get("tag")) {
                        (Some(r), None) | (None, Some(r)) => r.clone(),
                        _ => {
                            return Err((
                                line_no,
                                format!(
                                    "git dependency '{}' requires exactly one of 'rev' or 'tag'",
                                    key
                                ),
                            ))
                        }
                    };
                    (
                        String::new(),
                        DepSource::Git {
                            url: url.clone(),
                            rev,
                        },
                    )
                } else {
                    let reg = tbl.get("registry").unwrap().clone();
                    // registry = "name" + index from dep or [registry];
                    // registry = "<url-or-path>" is the index itself.
                    let looks_like_index = reg.contains("://")
                        || reg.contains('/')
                        || reg.contains('\\')
                        || reg.ends_with(".json");
                    let (package, index) = if looks_like_index {
                        (key.to_string(), Some(reg))
                    } else {
                        (reg, tbl.get("index").cloned())
                    };
                    // Index may come from [registry] section parsed later;
                    // resolved after the whole manifest is read.
                    (
                        String::new(),
                        DepSource::Registry {
                            package,
                            index: index.unwrap_or_default(),
                        },
                    )
                };
                dependencies.insert(
                    key.to_string(),
                    DepSpec {
                        name: key.to_string(),
                        path: dep_path,
                        version: dep_ver,
                        version_explicit: dep_ver_explicit,
                        source,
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
    validate_version(&version)
        .map_err(|m| (1, format!("invalid 'package.version': {}", m)))?;
    if entry.contains('\0')
        || Path::new(&entry).is_absolute()
        || entry.split(|c| c == '/' || c == '\\').any(|seg| seg == "..")
    {
        return Err((1, format!("unsafe 'build.entry' path '{}': must stay inside project directory", entry)));
    }
    for (dep_k, dep_v) in dependencies.iter_mut() {
        // Every source kind accepts a semver constraint (bare = exact);
        // it is checked against the resolved package version at lock
        // time, so a path/git dep can no longer drift silently.
        solver::Constraint::parse(&dep_v.version)
            .map_err(|m| (1, format!("dependency '{}': {}", dep_k, m)))?;
        match &mut dep_v.source {
            DepSource::Path => {
                if dep_v.path.contains('\0') || Path::new(&dep_v.path).is_absolute() {
                    return Err((1, format!("unsafe dependency '{}' path '{}': absolute or NUL path rejected", dep_k, dep_v.path)));
                }
                let parent_hops = dep_v.path.split(|c| c == '/' || c == '\\').filter(|&seg| seg == "..").count();
                if parent_hops > 1 {
                    return Err((1, format!("unsafe dependency '{}' path '{}': multi-level '..' traversal rejected", dep_k, dep_v.path)));
                }
            }
            DepSource::Git { url, rev } => {
                validate_git_url(url)
                    .map_err(|m| (1, format!("dependency '{}': {}", dep_k, m)))?;
                if rev.is_empty()
                    || rev.starts_with('-')
                    || rev.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return Err((1, format!("unsafe git dependency '{}': rev must be non-empty and not start with '-'", dep_k)));
                }
            }
            DepSource::Registry { package, index } => {
                if index.is_empty() {
                    match &registry_index {
                        Some(idx) => *index = idx.clone(),
                        None => {
                            return Err((1, format!(
                                "registry dependency '{}' needs an index: set [registry] index or dep 'index' field",
                                dep_k
                            )))
                        }
                    }
                }
                if package.is_empty()
                    || !package.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    return Err((1, format!("invalid registry package name '{}'", package)));
                }
            }
        }
    }

    Ok(Manifest {
        name: pkg_name,
        version,
        edition,
        entry,
        release,
        registry_index,
        dependencies,
    })
}

pub fn parse_manifest(manifest_path: &Path) -> Result<Manifest, (usize, String)> {
    let content = fs::read_to_string(manifest_path)
        .map_err(|e| (1, format!("failed to read {}: {}", manifest_path.display(), e)))?;
    parse_manifest_str(&content)
}

// ── Reproducible `ail.lock` (Canonical Transitive SHA-256) ──────────────

const MAX_COLLECT_DEPTH: usize = 32;

fn collect_pkg_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    collect_pkg_files_depth(root, dir, out, 0)
}

fn collect_pkg_files_depth(
    root: &Path,
    dir: &Path,
    out: &mut Vec<PathBuf>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_COLLECT_DEPTH {
        return Err(format!(
            "directory nesting deeper than {} levels at {} (symlink cycle?)",
            MAX_COLLECT_DEPTH,
            dir.display()
        ));
    }
    // file_type() does not follow symlinks: symlinked directories are
    // never descended into, so a cycle back to an ancestor cannot make
    // hashing/publishing walk (and hash) the tree over and over.
    let mut entries: Vec<(PathBuf, bool, bool)> = Vec::new();
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory {}: {}", dir.display(), e))?;
    for entry in rd.flatten() {
        let ft = entry.file_type().ok();
        entries.push((
            entry.path(),
            ft.map(|f| f.is_dir()).unwrap_or(false),
            ft.map(|f| f.is_symlink()).unwrap_or(false),
        ));
    }
    entries.sort();
    for (p, is_dir, is_symlink) in entries {
        if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
            if matches!(
                fname,
                "target" | ".git" | ".ail_cache" | "node_modules" | "__pycache__" | "dist"
            ) {
                continue;
            }
        }
        if is_dir {
            collect_pkg_files_depth(root, &p, out, depth + 1)?;
        } else if is_symlink && p.is_dir() {
            continue;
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

// ── Remote sources: git + static registry index ─────────────────────────

fn cache_root() -> PathBuf {
    if let Ok(d) = std::env::var("AIL_CACHE_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(d) = std::env::var("XDG_CACHE_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join("ail");
        }
    }
    if let Ok(d) = std::env::var("LOCALAPPDATA") {
        if !d.is_empty() {
            return PathBuf::from(d).join("ail").join("cache");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".cache").join("ail")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finish_hex()
}

fn run_cmd(prog: &str, args: &[&str], what: &str) -> Result<String, String> {
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{}: failed to run '{}' (is it installed?): {}", what, prog, e))?;
    if !out.status.success() {
        return Err(format!(
            "{}: '{} {}' failed: {}",
            what,
            prog,
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Resolve a git dependency into the cache. Returns (dir, lock source).
/// The checked-out tree is exported with `git archive`, so the cache copy
/// has no `.git` and content hashing covers exactly the locked tree.
fn fetch_git_dep(url: &str, rev: &str) -> Result<(PathBuf, String), String> {
    // Defense in depth: the manifest parser already allowlists the URL,
    // but never hand git an unvalidated transport (`ext::` = command
    // execution) even if a caller bypasses manifest parsing.
    validate_git_url(url)?;
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("unsafe git dependency rev '{}'", rev));
    }
    let key = &sha256_hex(url.as_bytes())[..16];
    let root = cache_root().join("git");
    let repo = root.join(format!("{}.git", key));
    fs::create_dir_all(&root).map_err(|e| format!("failed to create {}: {}", root.display(), e))?;
    if !repo.is_dir() {
        run_cmd(
            "git",
            &[
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "protocol.fd.allow=never",
                "clone",
                "--bare",
                "--quiet",
                "--",
                url,
                &repo.to_string_lossy(),
            ],
            "git dependency clone",
        )?;
    }
    let repo_s = repo.to_string_lossy().to_string();
    let resolve = |repo_s: &str| -> Result<String, String> {
        run_cmd(
            "git",
            &["-C", repo_s, "rev-parse", &format!("{}^{{commit}}", rev)],
            "git dependency rev resolve",
        )
    };
    let commit = match resolve(&repo_s) {
        Ok(c) => c,
        Err(_) => {
            // Unknown rev locally: fetch once, then resolve or fail loudly.
            run_cmd(
                "git",
                &[
                    "-c",
                    "protocol.ext.allow=never",
                    "-c",
                    "protocol.fd.allow=never",
                    "-C",
                    &repo_s,
                    "fetch",
                    "--quiet",
                    "--tags",
                    "origin",
                ],
                "git dependency fetch",
            )?;
            resolve(&repo_s).map_err(|e| format!("git dependency rev '{}' not found in {}: {}", rev, url, e))?
        }
    };
    let tree = run_cmd(
        "git",
        &["-C", &repo_s, "rev-parse", &format!("{}^{{tree}}", commit)],
        "git dependency tree hash",
    )?;
    let dest = root.join(format!("{}-{}", key, &commit[..12.min(commit.len())]));
    if !dest.is_dir() {
        let tmp = root.join(format!(".tmp-{}-{}", key, std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp)
            .map_err(|e| format!("failed to create {}: {}", tmp.display(), e))?;
        let archive = Command::new("git")
            .args(["-C", &repo_s, "archive", &commit])
            .output()
            .map_err(|e| format!("git archive failed to run: {}", e))?;
        if !archive.status.success() {
            let _ = fs::remove_dir_all(&tmp);
            return Err(format!(
                "git archive {} failed: {}",
                commit,
                String::from_utf8_lossy(&archive.stderr).trim()
            ));
        }
        let tar_path = root.join(format!(".tmp-{}-{}.tar", key, std::process::id()));
        fs::write(&tar_path, &archive.stdout)
            .map_err(|e| format!("failed to write {}: {}", tar_path.display(), e))?;
        let untar = run_cmd(
            "tar",
            &["-xf", &tar_path.to_string_lossy(), "-C", &tmp.to_string_lossy()],
            "git dependency unpack",
        );
        let _ = fs::remove_file(&tar_path);
        if let Err(e) = untar {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        if fs::rename(&tmp, &dest).is_err() {
            // Another process won the race; keep theirs.
            let _ = fs::remove_dir_all(&tmp);
        }
    }
    Ok((
        dest,
        format!("git+{}#{} tree:{}", url, commit, tree),
    ))
}

fn fetch_bytes(location: &str, what: &str) -> Result<Vec<u8>, String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        let out = Command::new("curl")
            .args(["-fsSL", "--max-time", "60", "--", location])
            .output()
            .map_err(|e| {
                format!(
                    "{}: failed to run 'curl' (required for http(s) registry): {}",
                    what, e
                )
            })?;
        if !out.status.success() {
            return Err(format!(
                "{}: curl {} failed: {}",
                what,
                location,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(out.stdout)
    } else {
        let p = location.strip_prefix("file://").unwrap_or(location);
        let path = if Path::new(p).is_dir() {
            Path::new(p).join("index.json")
        } else {
            PathBuf::from(p)
        };
        fs::read(&path).map_err(|e| format!("{}: failed to read {}: {}", what, path.display(), e))
    }
}

/// Minimal JSON string-field extractor for the registry index. The index is
/// a flat, documented shape; this avoids a general JSON parser in ailc-pkg.
fn json_str_field<'a>(text: &'a str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let mut search = text;
    loop {
        let i = search.find(&pat)?;
        let rest = search[i + pat.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => match chars.next() {
                            Some('n') => out.push('\n'),
                            Some('t') => out.push('\t'),
                            Some(other) => out.push(other),
                            None => return None,
                        },
                        '"' => return Some(out),
                        _ => out.push(c),
                    }
                }
                return None;
            }
        }
        search = &search[i + pat.len()..];
    }
}

/// Slice of index JSON covering one package+version entry:
/// "name": { "versions": { "1.0.0": { ... } } }
fn index_entry<'a>(index: &'a str, package: &str, version: &str) -> Option<&'a str> {
    let pkg_pat = format!("\"{}\"", package);
    let pi = index.find(&pkg_pat)?;
    let after_pkg = &index[pi + pkg_pat.len()..];
    let ver_pat = format!("\"{}\"", version);
    let vi = after_pkg.find(&ver_pat)?;
    let after_ver = &after_pkg[vi + ver_pat.len()..];
    let open = after_ver.find('{')?;
    let mut depth = 0i32;
    for (i, c) in after_ver[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&after_ver[open..open + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

fn resolve_relative(index: &str, rel: &str) -> String {
    if rel.contains("://") || Path::new(rel).is_absolute() {
        return rel.to_string();
    }
    let base = index.strip_suffix('/').unwrap_or(index);
    if base.ends_with(".json") {
        match base.rfind('/') {
            Some(pos) => format!("{}/{}", &base[..pos], rel),
            None => rel.to_string(),
        }
    } else {
        // Index given as a directory (local) or base URL.
        format!("{}/{}", base, rel)
    }
}

/// Reject absolute paths, `..` traversal, and link entries before unpacking.
fn validate_tarball_entries(tarball: &Path) -> Result<Vec<String>, String> {
    let listing = run_cmd(
        "tar",
        &["-tzf", &tarball.to_string_lossy()],
        "registry tarball list",
    )?;
    let verbose = run_cmd(
        "tar",
        &["-tvzf", &tarball.to_string_lossy()],
        "registry tarball list",
    )?;
    for line in verbose.lines() {
        let kind = line.chars().next().unwrap_or('-');
        if kind == 'l' || kind == 'h' {
            return Err(format!(
                "registry tarball {} contains a link entry, refusing to unpack: {}",
                tarball.display(),
                line
            ));
        }
    }
    let mut names = Vec::new();
    for name in listing.lines() {
        let n = name.trim();
        if n.is_empty() {
            continue;
        }
        if n.starts_with('/') || n.starts_with('\\') || n.split('/').any(|seg| seg == "..") {
            return Err(format!(
                "registry tarball {} contains unsafe path '{}', refusing to unpack",
                tarball.display(),
                n
            ));
        }
        names.push(n.to_string());
    }
    Ok(names)
}

fn fetch_registry_dep(
    package: &str,
    version: &str,
    index: &str,
) -> Result<(PathBuf, String), String> {
    // Package and version become path components under the registry
    // cache (`name-version-sha`); validate before any join so a version
    // like `../../../pwned` cannot escape the cache directory.
    if package.is_empty()
        || !package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("invalid registry package name '{}'", package));
    }
    let index_bytes = fetch_bytes(index, "registry index")?;
    let index_text = String::from_utf8_lossy(&index_bytes).to_string();
    // `version` may be a constraint (^1.2, >=1.0, <2.0, *); resolve it
    // against the local index to the highest satisfying concrete version.
    let resolved;
    let version = if solver::Constraint::parse(version).map(|c| c.is_exact()).unwrap_or(false) {
        validate_version(version)?;
        version
    } else {
        resolved = solver::resolve_in_index(&index_text, package, version)?
            .ok_or_else(|| format!(
                "registry index {} has no version of '{}' satisfying '{}'",
                index, package, version))?
            .to_string();
        validate_version(&resolved)?;
        &resolved
    };
    let entry = index_entry(&index_text, package, version).ok_or_else(|| {
        format!(
            "registry index {} has no package '{}' version '{}'",
            index, package, version
        )
    })?;
    let tarball_rel = json_str_field(entry, "tarball")
        .ok_or_else(|| format!("registry entry {}@{} missing 'tarball'", package, version))?;
    let expected_sha = json_str_field(entry, "sha256")
        .ok_or_else(|| format!("registry entry {}@{} missing 'sha256'", package, version))?;
    let tarball_loc = resolve_relative(index, &tarball_rel);
    let bytes = fetch_bytes(&tarball_loc, "registry tarball")?;
    let actual_sha = sha256_hex(&bytes);
    if actual_sha != expected_sha.to_lowercase() {
        return Err(format!(
            "registry tarball sha256 mismatch for {}@{}: index says {}, downloaded {} (refusing to unpack)",
            package, version, expected_sha, actual_sha
        ));
    }
    let root = cache_root().join("registry");
    fs::create_dir_all(&root).map_err(|e| format!("failed to create {}: {}", root.display(), e))?;
    let dest = root.join(format!("{}-{}-{}", package, version, &actual_sha[..12]));
    let marker = dest.join(".ail-tarball-sha256");
    let cached_ok = fs::read_to_string(&marker)
        .map(|s| s.trim() == actual_sha)
        .unwrap_or(false);
    if !cached_ok {
        let tmp_tar = root.join(format!(".tmp-{}-{}.tar.gz", package, std::process::id()));
        fs::write(&tmp_tar, &bytes)
            .map_err(|e| format!("failed to write {}: {}", tmp_tar.display(), e))?;
        let validated = validate_tarball_entries(&tmp_tar);
        if let Err(e) = validated {
            let _ = fs::remove_file(&tmp_tar);
            return Err(e);
        }
        let tmp_dir = root.join(format!(".tmp-{}-{}-dir", package, std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir)
            .map_err(|e| format!("failed to create {}: {}", tmp_dir.display(), e))?;
        let untar = run_cmd(
            "tar",
            &[
                "-xzf",
                &tmp_tar.to_string_lossy(),
                "-C",
                &tmp_dir.to_string_lossy(),
            ],
            "registry tarball unpack",
        );
        let _ = fs::remove_file(&tmp_tar);
        if let Err(e) = untar {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(e);
        }
        // Flatten a single top-level directory (name-version/) if present.
        let mut inner = tmp_dir.clone();
        if !tmp_dir.join("ail.toml").is_file() {
            if let Ok(rd) = fs::read_dir(&tmp_dir) {
                let dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                if dirs.len() == 1 && dirs[0].join("ail.toml").is_file() {
                    inner = dirs[0].clone();
                }
            }
        }
        let _ = fs::remove_dir_all(&dest);
        fs::create_dir_all(&dest)
            .map_err(|e| format!("failed to create {}: {}", dest.display(), e))?;
        copy_dir_recursive(&inner, &dest)?;
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::write(&marker, format!("{}\n", actual_sha))
            .map_err(|e| format!("failed to write {}: {}", marker.display(), e))?;
    }
    Ok((
        dest,
        format!(
            "registry+{}#{}@{} sha256:{}",
            index, package, version, actual_sha
        ),
    ))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    copy_dir_recursive_depth(src, dst, 0)
}

fn copy_dir_recursive_depth(src: &Path, dst: &Path, depth: usize) -> Result<(), String> {
    if depth > MAX_COLLECT_DEPTH {
        return Err(format!(
            "directory nesting deeper than {} levels at {} (symlink cycle?)",
            MAX_COLLECT_DEPTH,
            src.display()
        ));
    }
    for entry in fs::read_dir(src)
        .map_err(|e| format!("failed to read {}: {}", src.display(), e))?
        .flatten()
    {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type().ok();
        if ft.map(|f| f.is_symlink()).unwrap_or(false) {
            // Registry tarballs with link entries are already rejected;
            // never follow a symlink out of the unpack tree regardless.
            continue;
        }
        if ft.map(|f| f.is_dir()).unwrap_or(false) {
            fs::create_dir_all(&to)
                .map_err(|e| format!("failed to create {}: {}", to.display(), e))?;
            copy_dir_recursive_depth(&from, &to, depth + 1)?;
        } else if ft.map(|f| f.is_file()).unwrap_or(false) {
            fs::copy(&from, &to)
                .map_err(|e| format!("failed to copy {}: {}", from.display(), e))?;
        }
    }
    Ok(())
}

fn resolve_dep_dir(base_dir: &Path, dep: &DepSpec) -> Result<(PathBuf, String), String> {
    match &dep.source {
        DepSource::Path => Ok((base_dir.join(&dep.path), String::new())),
        DepSource::Git { url, rev } => fetch_git_dep(url, rev),
        DepSource::Registry { package, index } => {
            fetch_registry_dep(package, &dep.version, index)
        }
    }
}

/// `ailc-rs publish --dry-run`: validate manifest, build the release
/// tarball locally, report its sha256. No server exists to upload to.
pub fn publish_dry_run(project_dir: &Path) -> Result<PublishReport, String> {
    let manifest_path = project_dir.join("ail.toml");
    let manifest = parse_manifest(&manifest_path)
        .map_err(|(l, m)| format!("{}:{}: {}", manifest_path.display(), l, m))?;
    let canon = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut files = Vec::new();
    collect_pkg_files(&canon, &canon, &mut files)?;
    let readme = canon.join("README.md");
    if readme.is_file() {
        files.push(readme);
    }
    let mut rel: Vec<String> = files
        .iter()
        .map(|p| {
            p.strip_prefix(&canon)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    rel.sort();
    rel.dedup();
    if !rel.iter().any(|f| f == "ail.toml") {
        return Err("publish: ail.toml missing from package files".to_string());
    }
    let target = canon.join("target");
    fs::create_dir_all(&target)
        .map_err(|e| format!("failed to create {}: {}", target.display(), e))?;
    let tarball = target.join(format!("{}-{}.tar.gz", manifest.name, manifest.version));
    let prefix = format!("{}-{}/", manifest.name, manifest.version);
    let mut args: Vec<String> = vec![
        "--sort=name".into(),
        "--owner=0".into(),
        "--group=0".into(),
        "--numeric-owner".into(),
        "--mtime=@0".into(),
        "-czf".into(),
        tarball.to_string_lossy().to_string(),
        "-C".into(),
        canon.to_string_lossy().to_string(),
        format!("--transform=s,^,{},", prefix),
    ];
    args.extend(rel.iter().cloned());
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if run_cmd("tar", &arg_refs, "publish tarball").is_err() {
        // Non-GNU tar (macOS bsdtar): retry without GNU-only flags.
        let mut args2: Vec<String> = vec![
            "-czf".into(),
            tarball.to_string_lossy().to_string(),
            "-C".into(),
            canon.to_string_lossy().to_string(),
            "-s".into(),
            format!(",^,{},", prefix),
        ];
        args2.extend(rel.iter().cloned());
        let arg_refs2: Vec<&str> = args2.iter().map(|s| s.as_str()).collect();
        run_cmd("tar", &arg_refs2, "publish tarball")?;
    }
    validate_tarball_entries(&tarball)?;
    let bytes = fs::read(&tarball)
        .map_err(|e| format!("failed to read {}: {}", tarball.display(), e))?;
    Ok(PublishReport {
        name: manifest.name,
        version: manifest.version,
        tarball,
        sha256: sha256_hex(&bytes),
        files: rel,
    })
}

/// Who resolved a package name, and to what. One name = one version =
/// one source tree in a lockfile; a second, different resolution is a
/// version conflict (E0502), never a silent overwrite.
#[derive(Clone)]
struct Provenance {
    version: String,
    source: String,
    canon: PathBuf,
    requirer: String,
    constraint: String,
}

fn check_constraint(dep_name: &str, dep: &DepSpec, eff_version: &str, requirer: &str) -> Result<(), String> {
    if !dep.version_explicit {
        return Ok(());
    }
    let c = solver::Constraint::parse(&dep.version)?;
    let v = solver::Version::parse(eff_version)
        .map_err(|_| format!("dependency '{}' has unparseable version '{}'", dep_name, eff_version))?;
    if c.satisfies(&v) {
        Ok(())
    } else {
        Err(format!(
            "version conflict for '{}': {} requires {} {}, but resolved version is {}",
            dep_name, requirer, dep_name, dep.version, eff_version
        ))
    }
}

fn check_provenance(
    provenance: &mut BTreeMap<String, Provenance>,
    dep_name: &str,
    prov: Provenance,
) -> Result<bool, String> {
    match provenance.get(dep_name) {
        None => {
            provenance.insert(dep_name.to_string(), prov);
            Ok(true)
        }
        Some(prev) if prev.version == prov.version && prev.source == prov.source && prev.canon == prov.canon => {
            Ok(false)
        }
        Some(prev) => Err(format!(
            "version conflict for '{}': {} requires {} {} (resolved {}), but {} requires {} {} (resolved {}); one version per package, align the constraints",
            dep_name, prev.requirer, dep_name, prev.constraint, prev.version,
            prov.requirer, dep_name, prov.constraint, prov.version
        )),
    }
}

fn collect_transitive_deps(
    base_dir: &Path,
    manifest: &Manifest,
    requirer: &str,
    visited: &mut HashSet<PathBuf>,
    entries: &mut BTreeMap<String, LockEntry>,
    provenance: &mut BTreeMap<String, Provenance>,
    search_paths: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for (dep_name, dep) in &manifest.dependencies {
        let (dep_dir, dep_source) = resolve_dep_dir(base_dir, dep)
            .map_err(|e| format!("dependency '{}': {}", dep_name, e))?;
        if !dep_dir.is_dir() {
            return Err(format!(
                "dependency '{}' path not found: {}",
                dep_name,
                dep_dir.display()
            ));
        }
        let canon = fs::canonicalize(&dep_dir).unwrap_or_else(|_| dep_dir.clone());
        if !search_paths.contains(&canon) {
            search_paths.push(canon.clone());
        }
        let src_sub = canon.join("src");
        if src_sub.is_dir() && !search_paths.contains(&src_sub) {
            search_paths.push(src_sub);
        }

        let dep_manifest_path = canon.join("ail.toml");
        let (eff_version, dep_manifest_opt) = if dep_manifest_path.is_file() {
            let dm = parse_manifest(&dep_manifest_path)
                .map_err(|(l, m)| format!("{}:{}: {}", dep_manifest_path.display(), l, m))?;
            (dm.version.clone(), Some(dm))
        } else if dep.version_explicit
            && !solver::Constraint::parse(&dep.version).map(|c| c.is_exact()).unwrap_or(false)
        {
            return Err(format!(
                "dependency '{}': constraint '{}' cannot be verified, {} has no ail.toml",
                dep_name,
                dep.version,
                canon.display()
            ));
        } else {
            (dep.version.clone(), None)
        };
        check_constraint(dep_name, dep, &eff_version, requirer)?;
        let is_new = check_provenance(
            provenance,
            dep_name,
            Provenance {
                version: eff_version.clone(),
                source: dep_source.clone(),
                canon: canon.clone(),
                requirer: requirer.to_string(),
                constraint: if dep.version_explicit { dep.version.clone() } else { "*".to_string() },
            },
        )?;

        if !is_new || !visited.insert(canon.clone()) {
            continue;
        }

        let (sha256, files) = hash_package_dir(&canon)?;
        entries.insert(
            dep_name.clone(),
            LockEntry {
                name: dep_name.clone(),
                version: eff_version.clone(),
                path: if dep_source.is_empty() {
                    dep.path.replace('\\', "/")
                } else {
                    canon.to_string_lossy().replace('\\', "/")
                },
                source: dep_source,
                sha256,
                files,
            },
        );

        if let Some(dm) = dep_manifest_opt {
            let child_requirer = format!("{}@{}", dep_name, eff_version);
            collect_transitive_deps(&canon, &dm, &child_requirer, visited, entries, provenance, search_paths)?;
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
            source: String::new(),
            sha256: root_sha,
            files: root_files,
        },
    );

    let mut provenance: BTreeMap<String, Provenance> = BTreeMap::new();
    provenance.insert(
        manifest.name.clone(),
        Provenance {
            version: manifest.version.clone(),
            source: String::new(),
            canon: canon_root.clone(),
            requirer: "root".to_string(),
            constraint: manifest.version.clone(),
        },
    );
    let root_requirer = format!("{}@{}", manifest.name, manifest.version);
    collect_transitive_deps(
        &canon_root,
        &manifest,
        &root_requirer,
        &mut visited,
        &mut entries,
        &mut provenance,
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
        if !pkg.source.is_empty() {
            out.push_str(&format!("source = \"{}\"\n", pkg.source));
        }
        out.push_str(&format!("sha256 = \"{}\"\n", pkg.sha256));
        out.push_str(&format!("files = {}\n", pkg.files));
    }
    out
}

pub fn parse_lockfile_str(content: &str) -> Result<Lockfile, String> {
    let mut lock_version = 1u32;
    let mut packages: Vec<LockEntry> = Vec::new();
    let mut cur: Option<(String, String, String, String, String, usize)> = None;

    for (idx, raw) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[package]]" {
            if let Some((name, version, path, source, sha256, files)) = cur.take() {
                packages.push(LockEntry {
                    name,
                    version,
                    path,
                    source,
                    sha256,
                    files,
                });
            }
            cur = Some((
                String::new(),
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
                "source" => c.3 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "sha256" => c.4 = parse_toml_string(val, line_no).map_err(|(_, m)| m)?,
                "files" => {
                    c.5 = val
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
    if let Some((name, version, path, source, sha256, files)) = cur.take() {
        packages.push(LockEntry {
            name,
            version,
            path,
            source,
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
        if a.name != b.name || a.version != b.version || a.source != b.source || a.sha256 != b.sha256 || a.files != b.files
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

// ── `ailc-rs pkg tree` / `ailc-rs pkg audit` ─────────────────────────────

#[derive(Debug, Clone)]
pub struct PkgNode {
    pub name: String,
    pub version: String,
    pub constraint: String,
    pub source: String, // "root" | "path" | "git" | "registry"
    pub deduped: bool,
    pub children: Vec<PkgNode>,
}

fn dep_source_kind(dep: &DepSpec) -> &'static str {
    match dep.source {
        DepSource::Path => "path",
        DepSource::Git { .. } => "git",
        DepSource::Registry { .. } => "registry",
    }
}

fn build_tree_node(
    base_dir: &Path,
    manifest: &Manifest,
    name: &str,
    constraint: &str,
    source: &str,
    expanded: &mut HashSet<PathBuf>,
    provenance: &mut BTreeMap<String, Provenance>,
) -> Result<PkgNode, String> {
    let requirer = format!("{}@{}", name, manifest.version);
    let mut children = Vec::new();
    for (dep_name, dep) in &manifest.dependencies {
        let (dep_dir, dep_source) = resolve_dep_dir(base_dir, dep)
            .map_err(|e| format!("dependency '{}': {}", dep_name, e))?;
        if !dep_dir.is_dir() {
            return Err(format!(
                "dependency '{}' path not found: {}",
                dep_name,
                dep_dir.display()
            ));
        }
        let canon = fs::canonicalize(&dep_dir).unwrap_or_else(|_| dep_dir.clone());
        let dep_manifest_path = canon.join("ail.toml");
        let (eff_version, dep_manifest) = if dep_manifest_path.is_file() {
            let dm = parse_manifest(&dep_manifest_path)
                .map_err(|(l, m)| format!("{}:{}: {}", dep_manifest_path.display(), l, m))?;
            (dm.version.clone(), dm)
        } else {
            (
                dep.version.clone(),
                Manifest {
                    name: dep_name.clone(),
                    version: dep.version.clone(),
                    edition: String::new(),
                    entry: String::new(),
                    release: false,
                    registry_index: None,
                    dependencies: BTreeMap::new(),
                },
            )
        };
        check_constraint(dep_name, dep, &eff_version, &requirer)?;
        let is_new = check_provenance(
            provenance,
            dep_name,
            Provenance {
                version: eff_version.clone(),
                source: dep_source,
                canon: canon.clone(),
                requirer: requirer.clone(),
                constraint: if dep.version_explicit { dep.version.clone() } else { "*".to_string() },
            },
        )?;
        let dep_constraint = if dep.version_explicit { dep.version.clone() } else { "*".to_string() };
        if !is_new || !expanded.insert(canon.clone()) {
            children.push(PkgNode {
                name: dep_name.clone(),
                version: eff_version,
                constraint: dep_constraint,
                source: dep_source_kind(dep).to_string(),
                deduped: true,
                children: Vec::new(),
            });
            continue;
        }
        children.push(build_tree_node(
            &canon,
            &dep_manifest,
            dep_name,
            &dep_constraint,
            dep_source_kind(dep),
            expanded,
            provenance,
        )?);
    }
    Ok(PkgNode {
        name: name.to_string(),
        version: manifest.version.clone(),
        constraint: constraint.to_string(),
        source: source.to_string(),
        deduped: false,
        children,
    })
}

/// Resolved dependency tree. Fails (E0502) on a diamond conflict instead
/// of printing a tree that quietly picked one side.
pub fn pkg_tree(project_dir: &Path) -> Result<PkgNode, String> {
    let manifest_path = project_dir.join("ail.toml");
    let manifest = parse_manifest(&manifest_path)
        .map_err(|(l, m)| format!("{}:{}: {}", manifest_path.display(), l, m))?;
    let canon_root = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut expanded = HashSet::new();
    expanded.insert(canon_root.clone());
    let mut provenance: BTreeMap<String, Provenance> = BTreeMap::new();
    provenance.insert(
        manifest.name.clone(),
        Provenance {
            version: manifest.version.clone(),
            source: String::new(),
            canon: canon_root,
            requirer: "root".to_string(),
            constraint: manifest.version.clone(),
        },
    );
    build_tree_node(
        project_dir,
        &manifest,
        &manifest.name.clone(),
        &manifest.version.clone(),
        "root",
        &mut expanded,
        &mut provenance,
    )
}

pub fn render_pkg_tree_text(node: &PkgNode) -> String {
    fn walk(node: &PkgNode, prefix: &str, is_last: bool, is_root: bool, out: &mut String) {
        let branch = if is_root { "" } else if is_last { "└── " } else { "├── " };
        let mut line = format!("{}{}{} {}", prefix, branch, node.name, node.version);
        if !is_root && node.constraint != node.version {
            line.push_str(&format!(" ({})", node.constraint));
        }
        if node.source != "root" && node.source != "path" {
            line.push_str(&format!(" [{}]", node.source));
        }
        if node.deduped {
            line.push_str(" (*)");
        }
        out.push_str(&line);
        out.push('\n');
        let child_prefix = if is_root {
            String::new()
        } else if is_last {
            format!("{}    ", prefix)
        } else {
            format!("{}│   ", prefix)
        };
        let n = node.children.len();
        for (i, child) in node.children.iter().enumerate() {
            walk(child, &child_prefix, i + 1 == n, false, out);
        }
    }
    let mut out = String::new();
    walk(node, "", true, true, &mut out);
    out
}

pub fn render_pkg_tree_json(node: &PkgNode) -> String {
    fn node_json(node: &PkgNode) -> String {
        let kids: Vec<String> = node.children.iter().map(node_json).collect();
        format!(
            "{{\"name\":\"{}\",\"version\":\"{}\",\"constraint\":\"{}\",\"source\":\"{}\",\"deduped\":{},\"children\":[{}]}}",
            esc_json(&node.name),
            esc_json(&node.version),
            esc_json(&node.constraint),
            esc_json(&node.source),
            node.deduped,
            kids.join(",")
        )
    }
    format!("{{\"ok\":true,\"tree\":{}}}", node_json(node))
}

#[derive(Debug, Clone)]
pub struct AuditFinding {
    pub code: &'static str,
    pub package: String,
    pub message: String,
}

/// Fails-closed audit: a missing/unparseable lockfile, lock drift
/// (including a tampered dependency), an unpinned remote source, or a
/// version conflict are findings, never a pass. Never writes ail.lock.
pub fn pkg_audit(project_dir: &Path) -> Vec<AuditFinding> {
    let mut findings: Vec<AuditFinding> = Vec::new();
    let mut push = |code: &'static str, package: &str, message: String| {
        findings.push(AuditFinding { code, package: package.to_string(), message });
    };
    let computed = match compute_lockfile(project_dir) {
        Ok((lock, _)) => Some(lock),
        Err(e) => {
            push(pkg_error_code(&e), "", e);
            None
        }
    };
    let lock_path = project_dir.join("ail.lock");
    if !lock_path.is_file() {
        push("E0503", "", format!("ail.lock missing in {}: run `ailc-rs lock`", project_dir.display()));
        return findings;
    }
    let existing = match fs::read_to_string(&lock_path)
        .map_err(|e| e.to_string())
        .and_then(|t| parse_lockfile_str(&t))
    {
        Ok(l) => l,
        Err(e) => {
            push("E0503", "", format!("ail.lock unparseable: {}", e));
            return findings;
        }
    };
    // Duplicate names at different versions inside the lockfile itself.
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for pkg in &existing.packages {
        if let Some(prev) = seen.insert(pkg.name.as_str(), pkg.version.as_str()) {
            if prev != pkg.version {
                push("E0502", &pkg.name, format!(
                    "version conflict for '{}' in ail.lock: {} and {}",
                    pkg.name, prev, pkg.version
                ));
            }
        }
        // Remote sources must carry their pin, or drift is undetectable.
        if pkg.source.starts_with("registry+") && !pkg.source.contains(" sha256:") {
            push("E0503", &pkg.name, format!("registry source for '{}' has no sha256 pin", pkg.name));
        }
        if pkg.source.starts_with("git+") && !pkg.source.contains(" tree:") {
            push("E0503", &pkg.name, format!("git source for '{}' has no tree pin", pkg.name));
        }
        if pkg.sha256.len() != 64 || !pkg.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            push("E0503", &pkg.name, format!("lock entry '{}' has a malformed sha256", pkg.name));
        }
    }
    if let Some(computed) = computed {
        let locked: BTreeMap<&str, &LockEntry> =
            existing.packages.iter().map(|p| (p.name.as_str(), p)).collect();
        let actual: BTreeMap<&str, &LockEntry> =
            computed.packages.iter().map(|p| (p.name.as_str(), p)).collect();
        for (name, want) in &locked {
            match actual.get(name) {
                None => push("E0503", name, format!(
                    "locked package '{}' {} no longer resolves", name, want.version
                )),
                Some(got) if got.version != want.version || got.source != want.source
                    || got.sha256 != want.sha256 || got.files != want.files =>
                {
                    push("E0503", name, format!(
                        "lock drift for '{}': locked {} sha256={} files={}, actual {} sha256={} files={} (tampered or stale; re-run `ailc-rs lock` only if intended)",
                        name, want.version, want.sha256, want.files, got.version, got.sha256, got.files
                    ))
                }
                _ => {}
            }
        }
        for name in actual.keys() {
            if !locked.contains_key(name) {
                push("E0503", name, format!("package '{}' resolves but is not in ail.lock", name));
            }
        }
    }
    findings
}

pub fn render_pkg_audit_json(findings: &[AuditFinding]) -> String {
    let items: Vec<String> = findings
        .iter()
        .map(|f| format!(
            "{{\"code\":\"{}\",\"package\":\"{}\",\"m\":\"{}\"}}",
            f.code,
            esc_json(&f.package),
            esc_json(&f.message)
        ))
        .collect();
    format!(
        "{{\"ok\":{},\"findings\":[{}]}}",
        findings.is_empty(),
        items.join(",")
    )
}
