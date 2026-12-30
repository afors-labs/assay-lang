//! Projects: `assay.toml` decides which files analyse together (reference §2).
//!
//! A file belongs to the project of the nearest `assay.toml` above it, if one of the
//! manifest's `specs` globs matches it. Packages merge only within a project, so two
//! projects (or a project and a stray copy of its files) never collide.
//!
//! A file outside every project is *loose*: it is analysed on its own, and only when the
//! editor has it open (or the CLI is given it). Test corpora of invalid specs stay out of
//! the Problems panel this way.

use crate::analysis::{Analysis, FileId};
use crate::diagnostics::{diagnostics, Diagnostic, Severity};
use assay_syntax::Span;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "assay.toml";
/// The language is 0.1 until its first release: there is no versioning before then.
pub const EDITION: &str = "0.1";
/// Editions this tool checks.
pub const EDITIONS: &[&str] = &[EDITION];

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: Option<String>,
    pub edition: Option<String>,
    /// File globs relative to the project root. The default is every `.assay` file.
    pub specs: Option<Vec<String>>,
    /// `[lint]`: levels by category or lint (reference §15.1). Read into `lints`.
    pub lint: Option<toml::Value>,
    #[serde(skip)]
    pub lints: crate::lints::LintConfig,
    /// `[check]`: the conformance policy, applied by the binding. Validated here so typos show early.
    pub check: Option<CheckConfig>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct CheckConfig {
    /// How to report spec items with no code yet (`C001`). Default `info`.
    pub unimplemented: Option<Level>,
    /// The least percentage of public code the spec covers or reaches that `assay coverage` accepts
    /// (0 to 100). Absent: no gate.
    pub coverage_min: Option<CoverageMin>,
    /// Seconds `assay conform` lets each cargo build or run of its probe crate take (default 300).
    pub conform_timeout: Option<u64>,
}

/// A percentage, 0 to 100, written as an integer or a float.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverageMin(pub f64);

impl<'de> Deserialize<'de> for CoverageMin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = toml::Value::deserialize(d)?;
        let n = match v {
            toml::Value::Integer(i) => i as f64,
            toml::Value::Float(f) => f,
            other => {
                return Err(D::Error::custom(format!(
                    "coverage_min must be a number from 0 to 100, not {}",
                    other.type_str()
                )))
            }
        };
        if !(0.0..=100.0).contains(&n) {
            return Err(D::Error::custom(format!("coverage_min must be from 0 to 100, not {n}")));
        }
        Ok(CoverageMin(n))
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut m: Manifest = toml::from_str(text).map_err(|e| e.message().to_string())?;
        if let Some(v) = &m.lint {
            m.lints = crate::lints::LintConfig::from_toml(v)?;
        }
        Ok(m)
    }

    pub fn includes(&self, rel: &str) -> bool {
        match &self.specs {
            Some(globs) => globs.iter().any(|g| glob_match(g, rel)),
            None => rel.ends_with(".assay"),
        }
    }

    pub fn checked(&self) -> bool {
        self.edition.as_deref().is_none_or(|e| EDITIONS.contains(&e))
    }
}

/// Matches `/`-separated paths against a glob: `**` is any number of directories, `*` any
/// run of characters within one name, `?` one character.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p: Vec<&str> = pattern.trim_start_matches("./").split('/').filter(|s| !s.is_empty()).collect();
    let s: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match_segs(&p, &s)
}

fn match_segs(p: &[&str], s: &[&str]) -> bool {
    let (mut pi, mut si) = (0, 0);
    let (mut star_p, mut star_s) = (None, 0);
    while si < s.len() {
        if pi < p.len() && p[pi] == "**" {
            star_p = Some(pi);
            star_s = si;
            pi += 1;
        } else if pi < p.len() && match_name(p[pi], s[si]) {
            pi += 1;
            si += 1;
        } else if let Some(sp) = star_p {
            star_s += 1;
            si = star_s;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == "**" {
        pi += 1;
    }
    pi == p.len()
}

fn match_name(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let s: Vec<char> = name.chars().collect();
    let (mut pi, mut si) = (0, 0);
    let (mut star_p, mut star_s) = (None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_s = si;
            pi += 1;
        } else if let Some(sp) = star_p {
            star_s += 1;
            si = star_s;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// A set of files that analyse together.
pub struct Project {
    /// The directory holding `assay.toml`, or `None` for a loose file.
    pub root: Option<PathBuf>,
    pub manifest: Manifest,
    /// Why `assay.toml` couldn't be read, if it couldn't.
    pub manifest_error: Option<String>,
    pub an: Analysis,
}

impl Project {
    pub fn checked(&self) -> bool {
        self.manifest.checked()
    }

    /// Diagnostics for one file. A project of another edition gets one note instead.
    pub fn diagnostics(&self, file: FileId) -> Vec<Diagnostic> {
        if self.checked() {
            let mut out = diagnostics(&self.an, file);
            out.extend(self.folder_lint(file));
            out.extend(crate::lint_rules::run(&self.an, file));
            return crate::lints::apply(&self.an, file, &self.manifest.lints, out);
        }
        let ed = self.manifest.edition.as_deref().unwrap_or("");
        let end = self.an.file(file).text.find('\n').unwrap_or(0) as u32;
        vec![Diagnostic {
            span: Span { start: 0, end },
            severity: Severity::Info,
            code: "E001",
            message: format!(
                "not checked: this project's assay.toml says edition {ed}, and this tool checks editions {}",
                EDITIONS.join(" and ")
            ),
            fixes: Vec::new(),
        }]
    }
}

impl Project {
    /// L005: the folder should say where a package is. Below the project's top package, a
    /// file's package matches its folders, or names one more level (`inventory/stock.assay`
    /// may be `p::inventory` or `p::inventory::stock`, and `api.assay` may be `p::api`).
    fn folder_lint(&self, file: FileId) -> Option<Diagnostic> {
        let root = self.root.as_ref()?;
        let fd = self.an.file(file);
        let pkg = fd.parse.file.package.as_ref()?;
        let rel = fd.path.parent()?.strip_prefix(root).ok()?;
        let dirs: Vec<String> = rel.iter().map(|c| c.to_string_lossy().to_string()).collect();
        let tail: Vec<&str> = pkg.segs.iter().skip(1).map(|n| n.text.as_str()).collect();
        let fits =
            tail.len() >= dirs.len() && tail.len() <= dirs.len() + 1 && tail.iter().zip(&dirs).all(|(a, b)| a == b);
        if fits {
            return None;
        }
        let folder =
            if dirs.is_empty() { "the project root".to_string() } else { format!("folder `{}/`", dirs.join("/")) };
        let want = if tail.is_empty() { "the project root".to_string() } else { format!("`{}/`", tail.join("/")) };
        Some(Diagnostic {
            span: pkg.span,
            severity: Severity::Warning,
            code: "L005",
            message: format!(
                "package `{}` is in {folder}: move the file to {want} so the package path says where to find it",
                pkg.text()
            ),
            fixes: Vec::new(),
        })
    }
}

/// Where a file belongs.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    /// The project rooted at this directory.
    Root(PathBuf),
    /// A loose file, analysed alone.
    Loose(PathBuf),
}

#[derive(Default)]
pub struct Workspace {
    pub projects: HashMap<Key, Project>,
    files: HashMap<PathBuf, Key>,
    /// Directory → the nearest `assay.toml` at or above it.
    manifest_cache: HashMap<PathBuf, Option<PathBuf>>,
}

impl Workspace {
    pub fn new() -> Self {
        Self::default()
    }

    fn nearest_manifest(&mut self, dir: &Path) -> Option<PathBuf> {
        if let Some(hit) = self.manifest_cache.get(dir) {
            return hit.clone();
        }
        let found = if dir.join(MANIFEST).is_file() {
            Some(dir.to_path_buf())
        } else {
            dir.parent().and_then(|p| self.nearest_manifest(p))
        };
        self.manifest_cache.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// The project a file belongs to, if any (`None` means loose).
    pub fn key_for(&mut self, path: &Path) -> Key {
        if let Some(root) = path.parent().and_then(|d| self.nearest_manifest(d)) {
            self.projects.entry(Key::Root(root.clone())).or_insert_with(|| {
                let (manifest, manifest_error) = match std::fs::read_to_string(root.join(MANIFEST)) {
                    Ok(t) => match Manifest::parse(&t) {
                        Ok(m) => (m, None),
                        Err(e) => (Manifest::default(), Some(e)),
                    },
                    Err(e) => (Manifest::default(), Some(e.to_string())),
                };
                Project { root: Some(root.clone()), an: Analysis::new(), manifest, manifest_error }
            });
            let p = &self.projects[&Key::Root(root.clone())];
            let rel = path.strip_prefix(&root).unwrap_or(path).to_string_lossy().replace('\\', "/");
            if p.manifest.includes(&rel) {
                return Key::Root(root);
            }
        }
        Key::Loose(path.to_path_buf())
    }

    /// Adds or updates a file. A loose file is kept only if `keep_loose` (the editor has it
    /// open, or the CLI was given it); otherwise it is dropped and `None` is returned.
    pub fn set_file(&mut self, path: PathBuf, text: String, keep_loose: bool) -> Option<(&Project, FileId)> {
        let key = self.key_for(&path);
        if let Some(old) = self.files.get(&path) {
            if *old != key {
                self.remove_file(&path);
            }
        }
        if matches!(key, Key::Loose(_)) && !keep_loose {
            self.remove_file(&path);
            return None;
        }
        let proj = self.projects.entry(key.clone()).or_insert_with(|| Project {
            root: None,
            manifest: Manifest::default(),
            manifest_error: None,
            an: Analysis::new(),
        });
        let id = proj.an.set_file(path.clone(), text);
        self.files.insert(path, key.clone());
        let proj = &self.projects[&key];
        Some((proj, id))
    }

    /// Adds or updates a batch of files, reindexing each affected project only once.
    pub fn set_files(&mut self, files: impl IntoIterator<Item = (PathBuf, String, bool)>) {
        let mut batches: HashMap<Key, Vec<(PathBuf, String)>> = HashMap::new();
        for (path, text, keep_loose) in files {
            let key = self.key_for(&path);
            if let Some(old) = self.files.get(&path) {
                if *old != key {
                    self.remove_file(&path);
                }
            }
            if matches!(key, Key::Loose(_)) && !keep_loose {
                self.remove_file(&path);
                batches.remove(&key);
                continue;
            }
            self.files.insert(path.clone(), key.clone());
            batches.entry(key).or_default().push((path, text));
        }
        for (key, batch) in batches {
            let proj = self.projects.entry(key).or_insert_with(|| Project {
                root: None,
                manifest: Manifest::default(),
                manifest_error: None,
                an: Analysis::new(),
            });
            proj.an.set_files(batch);
        }
    }

    pub fn remove_file(&mut self, path: &Path) {
        if let Some(key) = self.files.remove(path) {
            if matches!(key, Key::Loose(_)) {
                self.projects.remove(&key);
            } else if let Some(p) = self.projects.get_mut(&key) {
                p.an.remove_file(path);
            }
        }
    }

    pub fn file(&self, path: &Path) -> Option<(&Project, FileId)> {
        let p = self.projects.get(self.files.get(path)?)?;
        Some((p, p.an.file_id(path)?))
    }

    pub fn project_key_of(&self, path: &Path) -> Option<&Key> {
        self.files.get(path)
    }

    pub fn project_of(&self, path: &Path) -> Option<(&Key, &Project)> {
        let key = self.files.get(path)?;
        Some((key, self.projects.get(key)?))
    }

    /// Every tracked file with its project.
    pub fn all_files(&self) -> Vec<(&Project, FileId)> {
        let mut v: Vec<(&Project, FileId)> =
            self.projects.values().flat_map(|p| p.an.file_ids().into_iter().map(move |f| (p, f))).collect();
        v.sort_by(|a, b| a.0.an.file(a.1).path.cmp(&b.0.an.file(b.1).path));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("**/*.assay", "a.assay"));
        assert!(glob_match("**/*.assay", "x/y/a.assay"));
        assert!(glob_match("commerce/*.assay", "commerce/checkout.assay"));
        assert!(!glob_match("commerce/*.assay", "commerce/x/checkout.assay"));
        assert!(glob_match("./sys?em.assay", "system.assay"));
        assert!(!glob_match("*.assay", "full/system.assay"));
        assert!(glob_match("a/**/b", "a/b"));
        assert!(glob_match("a/**/b", "a/b/c/b"));
        assert!(glob_match("a/**", "a"));
    }

    #[test]
    fn globs_no_exponential_backtracking() {
        assert!(!glob_match("a*a*a*a*a*a*a*a*a*a*b", &"a".repeat(40)));
        assert!(!glob_match("**/**/**/**/**/**/b", &"a/".repeat(30)));
        assert!(glob_match("**/**/**/**/**/**/b", &format!("{}b", "a/".repeat(30))));
    }

    #[test]
    fn workspace_batch_and_project_lookup() {
        let mut ws = Workspace::new();
        let p1 = PathBuf::from("/nonexistent_ws_test/a.assay");
        let p2 = PathBuf::from("/nonexistent_ws_test/b.assay");
        ws.set_files([
            (p1.clone(), "package app\nrecord A {}\n".into(), true),
            (p2.clone(), "package app\nrecord B {}\n".into(), false),
        ]);
        assert_eq!(ws.project_key_of(&p1), Some(&Key::Loose(p1.clone())));
        assert!(ws.project_of(&p1).is_some());
        assert!(ws.project_key_of(&p2).is_none());
        assert!(ws.project_of(&p2).is_none());
    }

    #[test]
    fn manifest() {
        let m = Manifest::parse("name = \"shop\"\nedition = \"0.1\"\nspecs = [\"*.assay\"]\n").unwrap();
        assert!(m.checked() && m.includes("checkout.assay") && !m.includes("x/checkout.assay"));
        assert!(!Manifest::parse("edition = \"0.9\"").unwrap().checked());
        assert!(Manifest::parse("nmae = 1").is_err());
        let c = Manifest::parse("[check]\nunimplemented = \"error\"\n").unwrap();
        assert_eq!(c.check.unwrap().unimplemented, Some(Level::Error));
        assert!(Manifest::parse("[check]\nunimplemented = \"loud\"\n").is_err());
    }

    #[test]
    fn coverage_min_is_a_percentage() {
        let min =
            |t: &str| Manifest::parse(&format!("[check]\ncoverage_min = {t}\n")).map(|m| m.check.unwrap().coverage_min);
        assert_eq!(min("80").unwrap(), Some(CoverageMin(80.0)));
        assert_eq!(min("99.5").unwrap(), Some(CoverageMin(99.5)));
        assert_eq!(min("0").unwrap(), Some(CoverageMin(0.0)));
        assert_eq!(min("100").unwrap(), Some(CoverageMin(100.0)));
        for bad in ["101", "-1", "100.01", "\"80\"", "true", "nan"] {
            assert!(min(bad).is_err(), "{bad} should be refused");
        }
        assert!(Manifest::parse("[check]\nunimplmented = \"info\"\n").is_err());
    }
}
