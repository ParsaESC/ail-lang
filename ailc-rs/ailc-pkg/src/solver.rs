//! Local registry version solver: semver + constraints + backtracking
//! resolution over a local index. No network. Bare versions are exact
//! (backward compatible with existing manifests); use ^, ~, >=, <=, >, <,
//! = and comma-separated ranges for constraints.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: String,
}

impl Version {
    pub fn parse(s: &str) -> Result<Version, String> {
        let s = s.trim();
        if s.is_empty() || s.len() > 128 || s.contains("..")
            || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')) {
            return Err(format!("invalid version '{}'", s));
        }
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, p.split('+').next().unwrap_or("").to_string()),
            None => (s.split('+').next().unwrap_or(s), String::new()),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return Err(format!("invalid version '{}'", s));
        }
        let mut n = [0u64; 3];
        for (i, part) in parts.iter().enumerate() {
            n[i] = part.parse::<u64>().map_err(|_| format!("invalid version '{}'", s))?;
        }
        Ok(Version { major: n[0], minor: n[1], patch: n[2], pre })
    }
    pub fn to_string(&self) -> String {
        if self.pre.is_empty() {
            format!("{}.{}.{}", self.major, self.minor, self.patch)
        } else {
            format!("{}.{}.{}-{}", self.major, self.minor, self.patch, self.pre)
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let c = (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if c != std::cmp::Ordering::Equal { return c; }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        }
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

#[derive(Debug, Clone, PartialEq)]
enum Clause { Exact(Version), Caret(Version), Tilde(Version), Ge(Version), Le(Version), Gt(Version), Lt(Version), Any }

#[derive(Debug, Clone)]
pub struct Constraint {
    pub raw: String,
    clauses: Vec<Clause>,
}

impl Constraint {
    pub fn parse(s: &str) -> Result<Constraint, String> {
        let raw = s.trim().to_string();
        if raw.is_empty() { return Err("empty version constraint".to_string()); }
        let mut clauses = Vec::new();
        for part in raw.split(',') {
            let p = part.trim();
            if p.is_empty() { return Err(format!("invalid constraint '{}'", s)); }
            if p == "*" { clauses.push(Clause::Any); continue; }
            let (clause, rest) = if let Some(r) = p.strip_prefix(">=") { (0, r) }
                else if let Some(r) = p.strip_prefix("<=") { (1, r) }
                else if let Some(r) = p.strip_prefix('^') { (2, r) }
                else if let Some(r) = p.strip_prefix('~') { (3, r) }
                else if let Some(r) = p.strip_prefix('>') { (4, r) }
                else if let Some(r) = p.strip_prefix('<') { (5, r) }
                else if let Some(r) = p.strip_prefix('=') { (6, r) }
                else { (6, p) };
            let ver = Version::parse(rest.trim())
                .map_err(|_| format!("invalid constraint '{}'", s))?;
            clauses.push(match clause {
                0 => Clause::Ge(ver), 1 => Clause::Le(ver), 2 => Clause::Caret(ver),
                3 => Clause::Tilde(ver), 4 => Clause::Gt(ver), 5 => Clause::Lt(ver),
                _ => Clause::Exact(ver),
            });
        }
        Ok(Constraint { raw, clauses })
    }
    pub fn satisfies(&self, v: &Version) -> bool {
        self.clauses.iter().all(|c| match c {
            Clause::Any => true,
            Clause::Exact(x) => v == x,
            Clause::Ge(x) => v >= x,
            Clause::Le(x) => v <= x,
            Clause::Gt(x) => v > x,
            Clause::Lt(x) => v < x,
            Clause::Tilde(x) => v >= x && v.major == x.major && v.minor == x.minor,
            Clause::Caret(x) => {
                if v < x { return false; }
                if x.major > 0 { v.major == x.major }
                else if x.minor > 0 { v.major == 0 && v.minor == x.minor }
                else { v.major == 0 && v.minor == 0 && v.patch == x.patch }
            }
        })
    }
    pub fn is_exact(&self) -> bool {
        self.clauses.len() == 1 && matches!(self.clauses[0], Clause::Exact(_))
    }
}

#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub version: Version,
    pub deps: Vec<(String, String)>,
}

pub fn solve(
    index: &BTreeMap<String, Vec<IndexEntry>>,
    roots: &[(String, String)],
) -> Result<BTreeMap<String, Version>, String> {
    // requirements: package -> list of (constraint, required_by)
    let mut reqs: BTreeMap<String, Vec<(Constraint, String)>> = BTreeMap::new();
    for (name, c) in roots {
        reqs.entry(name.clone()).or_default()
            .push((Constraint::parse(c)?, "root".to_string()));
    }
    fn rec(
        index: &BTreeMap<String, Vec<IndexEntry>>,
        reqs: &mut BTreeMap<String, Vec<(Constraint, String)>>,
        chosen: &mut BTreeMap<String, Version>,
    ) -> Result<(), String> {
        // find first required-but-unchosen package (deterministic order)
        let next = reqs.keys().find(|k| !chosen.contains_key(*k)).cloned();
        let pkg = match next { None => return Ok(()), Some(p) => p };
        let constraints = reqs.get(&pkg).cloned().unwrap_or_default();
        let mut candidates: Vec<&IndexEntry> = index.get(&pkg)
            .map(|es| es.iter().filter(|e| constraints.iter().all(|(c, _)| c.satisfies(&e.version))).collect())
            .unwrap_or_default();
        candidates.sort_by(|a, b| b.version.cmp(&a.version));
        if candidates.is_empty() {
            let why: Vec<String> = constraints.iter()
                .map(|(c, by)| format!("{} (required by {})", c.raw, by)).collect();
            let mut avail: Vec<String> = index.get(&pkg)
                .map(|es| es.iter().map(|e| e.version.to_string()).collect())
                .unwrap_or_default();
            avail.sort();
            avail.dedup();
            let avail = if avail.is_empty() { "none in index".to_string() } else { avail.join(", ") };
            return Err(format!(
                "version conflict for '{}': no version satisfies {}; available: {}",
                pkg, why.join(", "), avail
            ));
        }
        let mut last_err = String::new();
        for cand in candidates {
            chosen.insert(pkg.clone(), cand.version.clone());
            let mut added: Vec<String> = Vec::new();
            let mut ok = true;
            for (dn, dc) in &cand.deps {
                let parsed = match Constraint::parse(dc) {
                    Ok(p) => p,
                    Err(e) => { last_err = e; ok = false; break; }
                };
                if let Some(existing) = chosen.get(dn) {
                    if !parsed.satisfies(existing) {
                        last_err = format!(
                            "conflict: '{}' {} chosen, but {}@{} requires '{}' {}",
                            dn, existing.to_string(), pkg, cand.version.to_string(), dn, dc);
                        ok = false; break;
                    }
                }
                reqs.entry(dn.clone()).or_default()
                    .push((parsed, format!("{}@{}", pkg, cand.version.to_string())));
                added.push(dn.clone());
            }
            if ok {
                match rec(index, reqs, chosen) {
                    Ok(()) => return Ok(()),
                    Err(e) => last_err = e,
                }
            }
            for dn in added {
                if let Some(list) = reqs.get_mut(&dn) { list.pop(); }
                if reqs.get(&dn).map(|l| l.is_empty()).unwrap_or(false) { reqs.remove(&dn); }
            }
            chosen.remove(&pkg);
        }
        Err(last_err)
    }
    let mut chosen = BTreeMap::new();
    rec(index, &mut reqs, &mut chosen)?;
    Ok(chosen)
}

pub fn index_versions(index_text: &str, package: &str) -> Vec<Version> {
    let pkg_pat = format!("\"{}\"", package);
    let Some(pi) = index_text.find(&pkg_pat) else { return Vec::new() };
    let after = &index_text[pi + pkg_pat.len()..];
    let Some(vi) = after.find("\"versions\"") else { return Vec::new() };
    let after_v = &after[vi + "\"versions\"".len()..];
    let Some(open) = after_v.find('{') else { return Vec::new() };
    // keys at depth 1 inside the versions object
    let mut out = Vec::new();
    let bytes: Vec<char> = after_v[open..].chars().collect();
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            '{' => depth += 1,
            '}' => { depth -= 1; if depth == 0 { break; } }
            '"' if depth == 1 => {
                let mut j = i + 1;
                let mut key = String::new();
                while j < bytes.len() && bytes[j] != '"' { key.push(bytes[j]); j += 1; }
                // a version key is followed by ':' then '{'
                let rest: String = bytes[j..].iter().take(8).collect();
                if rest.contains(':') {
                    if let Ok(v) = Version::parse(&key) { out.push(v); }
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

pub fn resolve_in_index(
    index_text: &str,
    package: &str,
    constraint: &str,
) -> Result<Option<Version>, String> {
    let c = Constraint::parse(constraint)?;
    Ok(index_versions(index_text, package)
        .into_iter()
        .filter(|v| c.satisfies(v))
        .max())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }
    fn sat(c: &str, ver: &str) -> bool {
        Constraint::parse(c).unwrap().satisfies(&v(ver))
    }

    #[test]
    fn version_ordering_and_prerelease() {
        assert!(v("1.2.3") < v("1.2.10"));
        assert!(v("2.0.0") > v("1.9.9"));
        assert!(v("1.0.0-alpha") < v("1.0.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-beta"));
        assert!(Version::parse("1.2").is_ok());
        assert!(Version::parse("x.y.z").is_err());
        assert!(Version::parse("../evil").is_err());
    }

    #[test]
    fn constraints() {
        assert!(sat("0.2.0", "0.2.0") && !sat("0.2.0", "0.2.1")); // bare = exact
        assert!(sat("^1.2.3", "1.9.0") && !sat("^1.2.3", "2.0.0") && !sat("^1.2.3", "1.2.2"));
        assert!(sat("^0.2.3", "0.2.9") && !sat("^0.2.3", "0.3.0"));
        assert!(sat("~1.2.3", "1.2.9") && !sat("~1.2.3", "1.3.0"));
        assert!(sat(">=1.0.0, <2.0.0", "1.5.0") && !sat(">=1.0.0, <2.0.0", "2.0.0"));
        assert!(sat("*", "9.9.9"));
        assert!(Constraint::parse("^^1").is_err());
        assert!(Constraint::parse("").is_err());
    }

    fn entry(ver: &str, deps: &[(&str, &str)]) -> IndexEntry {
        IndexEntry {
            version: v(ver),
            deps: deps.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        }
    }

    #[test]
    fn solve_picks_highest_and_backtracks() {
        let mut idx: BTreeMap<String, Vec<IndexEntry>> = BTreeMap::new();
        // app -> a ^1, b ^1 ; a 1.2 needs c ^2, a 1.1 needs c ^1; b needs c ^1
        // Highest a (1.2) conflicts via c, solver must backtrack to a 1.1.
        idx.insert("a".into(), vec![entry("1.2.0", &[("c", "^2.0.0")]), entry("1.1.0", &[("c", "^1.0.0")])]);
        idx.insert("b".into(), vec![entry("1.0.0", &[("c", "^1.0.0")])]);
        idx.insert("c".into(), vec![entry("2.0.0", &[]), entry("1.5.0", &[])]);
        let roots = vec![("a".to_string(), "^1.0.0".to_string()), ("b".to_string(), "^1.0.0".to_string())];
        let sol = solve(&idx, &roots).unwrap();
        assert_eq!(sol["a"], v("1.1.0"));
        assert_eq!(sol["c"], v("1.5.0"));
    }

    #[test]
    fn solve_conflict_reports() {
        let mut idx: BTreeMap<String, Vec<IndexEntry>> = BTreeMap::new();
        idx.insert("a".into(), vec![entry("1.0.0", &[("c", "^2.0.0")])]);
        idx.insert("c".into(), vec![entry("1.0.0", &[])]);
        let roots = vec![("a".to_string(), "^1.0.0".to_string())];
        let err = solve(&idx, &roots).unwrap_err();
        assert!(err.contains('c'), "conflict should name package: {}", err);
        assert!(err.contains("a@1.0.0"), "conflict should name requirer: {}", err);
        assert!(err.contains("available: 1.0.0"), "conflict should list versions: {}", err);
    }

    #[test]
    fn index_versions_and_resolve() {
        let text = r#"{"packages":{"mathlib":{"versions":{"0.2.0":{"tarball":"m.tgz","sha256":"aa"},"0.3.1":{"tarball":"m2.tgz","sha256":"bb"},"1.0.0":{"tarball":"m3.tgz","sha256":"cc"}}},"other":{"versions":{"9.9.9":{}}}}}"#;
        let mut vs = index_versions(text, "mathlib");
        vs.sort();
        assert_eq!(vs, vec![v("0.2.0"), v("0.3.1"), v("1.0.0")]);
        assert_eq!(resolve_in_index(text, "mathlib", "^0.2.0").unwrap(), Some(v("0.2.0")));
        assert_eq!(resolve_in_index(text, "mathlib", ">=0.3.0, <1.0.0").unwrap(), Some(v("0.3.1")));
        assert_eq!(resolve_in_index(text, "nope", "*").unwrap(), None);
    }
}
