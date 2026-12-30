//! One shape for a finding, whichever command reports it (reference §15). `check`, `conform`,
//! `rules`, `coverage` and `test` all build [`Found`]s and print them with [`json`] or [`sarif`]
//! (`--format json|sarif`); only the text output is each command's own.
//!
//! Threat surface: the output names files only, never file contents beyond the one source line
//! `check` already prints, and every path in it is relative (see [`uri`]), so a SARIF file
//! uploaded to a code-scanning service doesn't reveal where the project sits on this machine.

use super::*;

// The same checker `tests/sarif.rs` runs on the commands' real output.
#[cfg(test)]
#[path = "../tests/support/sarif_check.rs"]
mod sarif_check;

/// How a command reports (`--format`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Text,
    Json,
    Sarif,
}

impl Format {
    /// The value after `--format`, or the message to print (exit 2) for a bad one.
    pub fn parse(arg: Option<&str>) -> Result<Format, String> {
        match arg {
            Some("text") => Ok(Format::Text),
            Some("json") => Ok(Format::Json),
            Some("sarif") => Ok(Format::Sarif),
            Some(other) => Err(format!("--format takes text, json or sarif, not `{other}`")),
            None => Err("--format takes text, json or sarif".to_string()),
        }
    }

    pub fn is_text(self) -> bool {
        self == Format::Text
    }
}

/// A second place a finding points at: the other side of what it compares (the spec for a
/// finding in the code, the code for one in the spec).
#[derive(Clone, Debug)]
pub struct Related {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub message: String,
}

/// One reported finding, located for output.
#[derive(Clone, Debug)]
pub struct Found {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub end: (usize, usize),
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    /// The line of source at `line`, for text output; empty if there is none.
    pub source: String,
    pub related: Vec<Related>,
    /// Set when an `except` in the spec accepts this finding: why, in a few words.
    pub excepted: Option<String>,
}

impl Found {
    pub fn new(
        path: PathBuf,
        line: usize,
        col: usize,
        severity: Severity,
        code: &'static str,
        message: String,
    ) -> Found {
        Found {
            path,
            line,
            col,
            end: (line, col),
            severity,
            code,
            message,
            source: String::new(),
            related: Vec::new(),
            excepted: None,
        }
    }

    pub fn related(mut self, path: PathBuf, line: usize, col: usize, message: &str) -> Found {
        self.related.push(Related { path, line, col, message: message.to_string() });
        self
    }

    pub fn sev_name(&self) -> &'static str {
        match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }

    /// SARIF's three levels: an informational finding (or a planned item) is a `note`.
    pub fn level(&self) -> &'static str {
        match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            _ => "note",
        }
    }

    /// The JSON object `check --format json` has always printed, plus `related` and `excepted`
    /// when there are any.
    pub fn json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "file": shown(&self.path),
            "line": self.line,
            "column": self.col,
            "end_line": self.end.0,
            "end_column": self.end.1,
            "severity": self.sev_name(),
            "code": self.code,
            "message": self.message,
        });
        if let Some(l) = lints::by_code(self.code) {
            v["lint"] = format!("assay::{}", l.name).into();
            v["category"] = l.category.name().into();
        }
        if !self.related.is_empty() {
            v["related"] = self
                .related
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "file": shown(&r.path), "line": r.line, "column": r.col, "message": r.message,
                    })
                })
                .collect();
        }
        if let Some(why) = &self.excepted {
            v["excepted"] = why.clone().into();
        }
        v
    }
}

/// What a code is: its name, a line saying what it reports, and what to do about it.
pub struct Code {
    pub code: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub help: &'static str,
}

const fn c(code: &'static str, name: &'static str, summary: &'static str, help: &'static str) -> Code {
    Code { code, name, summary, help }
}

/// The codes that aren't lints (lints are in `assay_check::lints`): the table in reference §15.
pub const CODES: &[Code] = &[
    c(
        "S001",
        "unexpected_token",
        "an unexpected token",
        "Fix the syntax at the span; `assay explain` names the current form of a keyword from an earlier draft.",
    ),
    c("S002", "unclosed_delimiter", "an unclosed delimiter", "Close the bracket, brace or quote that the span opens."),
    c(
        "E001",
        "edition",
        "an edition this tool doesn't check",
        "Set `edition` in `assay.toml` to one this tool checks, or use a tool that checks that edition.",
    ),
    c("E002", "manifest", "a broken `assay.toml`", "Fix `assay.toml`: the message says what is wrong with it."),
    c(
        "N001",
        "unresolved_name",
        "an unresolved name or `use`",
        "Declare the name, `use` its package, or fix the spelling.",
    ),
    c("N002", "duplicate_name", "a duplicate name", "Rename one of the declarations."),
    c("N003", "ambiguous_variant", "an ambiguous enum variant", "Qualify the variant with its enum."),
    c(
        "N004",
        "member_not_component",
        "a subsystem member that isn't a component",
        "Name a component in the subsystem.",
    ),
    c(
        "N005",
        "member_not_declared",
        "a subsystem member that isn't declared",
        "Declare the component, or remove it from the subsystem.",
    ),
    c(
        "N006",
        "open_field",
        "a field an open (`..`) record or frame doesn't declare yet",
        "A hint: declare the field if the spec relies on it.",
    ),
    c(
        "N007",
        "misplaced_attribute",
        "an attribute after something it doesn't describe",
        "Move the attribute to the item it describes.",
    ),
    c("N008", "link_param", "a link that doesn't supply a param of the view it opens", "Supply the param in the link."),
    c("N009", "form_input", "a form that doesn't fill an input its operation requires", "Add a field for the input."),
    c(
        "N010",
        "attribute_value",
        "an attribute argument that isn't one of its values",
        "Use one of the values the attribute accepts (reference §14).",
    ),
    c("N011", "two_keys", "a store frame with two `@key` columns", "A table has one key: keep `@key` on one column."),
    c("T001", "type_mismatch", "a type mismatch", "Make the expression's type the one expected."),
    c("T002", "missing_field", "a record construction missing a field", "Give the missing field a value."),
    c("U001", "unit_mismatch", "incompatible units", "Convert one side so the units agree."),
    c("U002", "unit_argument", "a non-dimensionless argument", "Pass a dimensionless value."),
    c("U003", "unit_result", "a wrong result unit", "Make the result's unit the declared one."),
    c(
        "R001",
        "except_without_because",
        "an `except` without `because`",
        "Say why the exception is accepted: `except f because: \"…\"`.",
    ),
    c(
        "R002",
        "scope_unnamed",
        "a `not_inside` without its scope named",
        "Name the scope: `not_inside(await, scope: lock)`.",
    ),
    c("R003", "allow_without_because", "an `@allow` without `because:`", "Say why the lint is allowed here."),
    c("P001", "delivery", "a malformed `@delivery` or `@ordering`", "See reference §5.4 for what each takes."),
    c(
        "C001",
        "planned",
        "declared but not in the code yet (planned)",
        "Write the code, or leave it planned; `[check] unimplemented` sets how it is reported.",
    ),
    c(
        "C003",
        "binding",
        "a `bind` entry the language can't take",
        "Fix the bind entry so its kind exists in the language and suits what it names.",
    ),
    c(
        "C004",
        "differs",
        "the code has it, in a shape the tests can't use",
        "Change the code or the spec so the shapes agree; `assay conform` says which part differs.",
    ),
    c(
        "C005",
        "more_in_code",
        "the code has more than the spec declares",
        "A note: declare the rest if the spec should speak for it.",
    ),
    c(
        "V001",
        "rule_violated",
        "the code breaks a `rules` or `effects` entry",
        "Change the code at the site, or accept it with `except … because …` in the spec.",
    ),
    c(
        "V002",
        "check_violated",
        "a check fails when run",
        "The counterexample is in the run's output and in `assay.regressions`; fix the code or the check.",
    ),
    c(
        "V003",
        "check_vacuous",
        "a check that every case rejected, so it tested nothing",
        "Loosen the `where` or the `given`, so some cases reach the check.",
    ),
    c(
        "D001",
        "weakened_with_code",
        "a weakened or breaking entry whose governed code changed in the same diff",
        "Check the code change against the weaker spec: land the weakening on its own first, or restore the entry.",
    ),
    c("D002", "weakening", "an entry weakened", "A note for the reviewer: the spec promises less than before."),
    c("D003", "breaking", "a breaking change to an entry", "A note for the reviewer: users of the entry must change."),
    c(
        "D004",
        "unclassified_change",
        "a change `assay diff` can't classify yet",
        "Read the change: this slice doesn't guess a class for it.",
    ),
    c(
        "K001",
        "not_covered",
        "code the spec doesn't cover",
        "Name it in the spec, or leave it: coverage never fails the build below `--min`.",
    ),
];

/// What `code` is, from the lints or [`CODES`].
pub fn code_info(code: &str) -> Option<(&'static str, &'static str, &'static str)> {
    if let Some(l) = lints::by_code(code) {
        return Some((l.name, l.summary, l.explain));
    }
    CODES.iter().find(|x| x.code == code).map(|x| (x.name, x.summary, x.help))
}

/// A path as the output shows it: relative to the working directory (the project root, where the
/// tool is run from), with `/` separators. A path outside it is written with `..` components, so
/// there is never an absolute path.
pub fn uri(p: &Path) -> String {
    let rel = relative(p);
    let s: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    s.join("/")
}

fn relative(p: &Path) -> PathBuf {
    use std::path::Component;
    if p.is_relative() {
        return p.components().filter(|c| *c != Component::CurDir).collect();
    }
    let cwd = std::env::current_dir().ok().map(|c| c.canonicalize().unwrap_or(c));
    let p = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let Some(cwd) = cwd else {
        // No working directory to be relative to: the file name alone says nothing untrue.
        return p.file_name().map(PathBuf::from).unwrap_or_default();
    };
    let (a, b): (Vec<Component>, Vec<Component>) = (cwd.components().collect(), p.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..a.len() {
        out.push("..");
    }
    for c in &b[common..] {
        out.push(c);
    }
    out
}

fn location(path: &Path, line: usize, col: usize, end: Option<(usize, usize)>) -> serde_json::Value {
    let mut region = serde_json::json!({ "startLine": line.max(1), "startColumn": col.max(1) });
    if let Some((l, c)) = end {
        region["endLine"] = l.max(1).into();
        region["endColumn"] = c.max(1).into();
    }
    serde_json::json!({ "physicalLocation": {
        "artifactLocation": { "uri": uri(path) },
        "region": region,
    }})
}

/// SARIF 2.1.0, for code-scanning tools: one run for `command`, a rule per code that was reported.
pub fn sarif(command: &str, found: &[Found]) -> serde_json::Value {
    let mut codes: Vec<&str> = found.iter().map(|f| f.code).collect();
    codes.sort();
    codes.dedup();
    let rules: Vec<serde_json::Value> = codes
        .iter()
        .map(|c| match code_info(c) {
            Some((name, summary, help)) => {
                let mut r = serde_json::json!({
                    "id": c,
                    "name": name,
                    "shortDescription": { "text": summary },
                    "fullDescription": { "text": help },
                    "help": { "text": help },
                });
                if let Some(l) = lints::by_code(c) {
                    r["properties"] = serde_json::json!({ "category": l.category.name() });
                }
                r
            }
            None => serde_json::json!({ "id": c, "shortDescription": { "text": *c } }),
        })
        .collect();
    let results: Vec<serde_json::Value> = found
        .iter()
        .map(|f| {
            let mut r = serde_json::json!({
                "ruleId": f.code,
                "level": f.level(),
                "message": { "text": f.message },
                "locations": [location(&f.path, f.line, f.col, Some(f.end))],
            });
            if !f.related.is_empty() {
                r["relatedLocations"] = f
                    .related
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let mut l = location(&x.path, x.line, x.col, None);
                        l["id"] = i.into();
                        l["message"] = serde_json::json!({ "text": x.message });
                        l
                    })
                    .collect();
            }
            if let Some(why) = &f.excepted {
                r["suppressions"] = serde_json::json!([{ "kind": "inSource", "justification": why }]);
            }
            r
        })
        .collect();
    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": { "driver": {
                "name": "assay",
                "version": env!("CARGO_PKG_VERSION"),
                "rules": rules,
            } },
            "properties": { "command": command },
            "results": results,
        }],
    })
}

/// Prints `doc` as pretty JSON.
pub fn print(doc: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(doc).expect("json"));
}

/// The document `--format json|sarif` prints for a command whose JSON is `{ …, "findings": [...] }`:
/// `extra`'s keys, then the findings in the shared shape. (`check`'s JSON is the bare array, as it
/// always was.)
pub fn json_with(extra: serde_json::Value, found: &[Found]) -> serde_json::Value {
    let mut v = extra;
    v["findings"] = found.iter().map(Found::json).collect();
    v
}

#[cfg(test)]
mod tests {
    use super::sarif_check::sarif_problems;
    use super::*;

    fn sample() -> Vec<Found> {
        let mut a = Found::new(PathBuf::from("src/lib.rs"), 3, 5, Severity::Error, "V001", "breaks it".into()).related(
            PathBuf::from("spec.assay"),
            9,
            1,
            "the rule",
        );
        a.excepted = Some("excepted in the spec".into());
        vec![a, Found::new(PathBuf::from("spec.assay"), 2, 1, Severity::Info, "C001", "planned".into())]
    }

    #[test]
    fn every_code_in_the_reference_table_has_an_entry() {
        let text = include_str!("../../../spec/reference.md");
        let table = text.split("## 15. Diagnostics").nth(1).and_then(|t| t.split("### 15.1").next()).unwrap();
        let mut seen = 0;
        for cell in table.lines().filter(|l| l.starts_with("| `")).filter_map(|l| l.split('|').nth(1)) {
            for code in
                cell.split('`').filter(|s| s.len() == 4 && s.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
            {
                // Lints have their own catalogue (L020 is listed there as planned).
                if !code.starts_with('L') {
                    assert!(CODES.iter().any(|x| x.code == code), "{code} is in §15 but not in report::CODES");
                }
                seen += 1;
            }
        }
        assert!(seen > 40, "read only {seen} codes from the table");
        for x in CODES {
            assert!(table.contains(&format!("`{}`", x.code)), "{} is in report::CODES but not in §15", x.code);
        }
    }

    #[test]
    fn sarif_has_the_required_properties_and_relative_paths_only() {
        let doc = sarif("conform", &sample());
        assert_eq!(sarif_problems(&doc), Vec::<String>::new());
        let text = doc.to_string();
        assert!(!text.contains("\"/") || !text.contains("uri\":\"/"), "{text}");
        let r = &doc["runs"][0]["results"][0];
        assert_eq!(r["level"], "error");
        assert_eq!(r["suppressions"][0]["kind"], "inSource");
        assert_eq!(r["relatedLocations"][0]["physicalLocation"]["artifactLocation"]["uri"], "spec.assay");
        assert_eq!(doc["runs"][0]["results"][1]["level"], "note");
    }

    #[test]
    fn the_validator_catches_what_it_checks() {
        let mut doc = sarif("conform", &sample());
        doc["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"] = "/etc/x".into();
        doc["runs"][0]["results"][1]["level"] = "fatal".into();
        doc["runs"][0]["tool"]["driver"].as_object_mut().unwrap().remove("name");
        let bad = sarif_problems(&doc).join("\n");
        assert!(
            bad.contains("isn't a relative path") && bad.contains("level") && bad.contains("missing `name`"),
            "{bad}"
        );
    }

    #[test]
    fn an_absolute_path_is_shown_relative() {
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(uri(&cwd.join("a").join("b.assay")), "a/b.assay");
        let outside = cwd.parent().unwrap().join("other").join("x.rs");
        assert_eq!(uri(&outside), "../other/x.rs");
        assert_eq!(uri(Path::new("./src/lib.rs")), "src/lib.rs");
    }

    #[test]
    fn format_parse_names_the_bad_value() {
        assert_eq!(Format::parse(Some("sarif")), Ok(Format::Sarif));
        assert!(Format::parse(Some("xml")).unwrap_err().contains("`xml`"));
        assert!(Format::parse(None).is_err());
    }
}
