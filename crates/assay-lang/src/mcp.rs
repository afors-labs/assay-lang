//! `assay mcp [--root DIR]`: a Model Context Protocol server over stdio (reference §15.3).
//!
//! Newline-delimited JSON-RPC 2.0 on stdin and stdout, written by hand on `serde_json`. Each tool
//! runs the matching `assay` command as a child process (this same binary, `--format json`, in
//! the root), so a tool's report is byte for byte what the command prints and the command's own
//! limits (the conform timeout) apply.
//!
//! Threat surface: a client that can call tools can make assay read any file under the root and
//! build and run code in a crate inside it. Only `check` runs nothing: `conform`, `rules`,
//! `coverage`, `test` and `draft_from_code` build the crate (its build scripts and proc macros
//! run) or run rust-analyzer, `conform` and `test` also run test binaries, and they write the
//! crate's `target/` (and `test` its `tests/assay.rs` and `assay.regressions`). The tool
//! descriptions and annotations say so.
//!
//! Confinement: every path argument is resolved with `realpath` and refused if it leaves the
//! root. The children are confined too, through `ASSAY_CONFINE=<root>` (set here, never read from
//! the client): a directory walk doesn't enter symlinked directories and skips any file whose
//! real path leaves the root, and a spec's `bind … = rust("DIR")` outside the root is refused.
//! The only file a tool creates on request is the `out` of `draft_from_code`: a new `.assay`
//! file in a visible folder inside the root, never over an existing file (the parent is
//! canonicalized here and resolved again by the child, so a concurrent writer in the root could
//! swap it in between). There is no network listener, and stdout carries only protocol: the
//! children's stdout is captured, and logs go to stderr. A child runs in its own process group,
//! and the call limit kills the group.

use super::*;
use crate::conform::{run_in_group, GroupError};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::process::Command;
use std::time::Duration;

const REFERENCE: &str = include_str!("../../../spec/reference.md");
const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// The most a single tool call may take, over any `conform_timeout` inside it.
const CALL_LIMIT: Duration = Duration::from_secs(1800);
/// The longest request line read; a longer one is refused and skipped.
const MAX_LINE: usize = 16 << 20;
/// The variables a child keeps: the toolchain, its build settings and the temp dir. The AI
/// client's environment may hold API keys, so everything else is cleared before a child starts.
const KEEP_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_JOBS",
    "TMPDIR",
    "LANG",
];
/// Name prefixes a child keeps as well: the locale (`LC_*`) and assay's own settings (`ASSAY_*`).
const KEEP_PREFIXES: &[&str] = &["LC_", "ASSAY_"];

pub fn mcp(args: &[String]) -> ExitCode {
    let mut root = ".".to_string();
    let mut pass_env: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => match it.next() {
                Some(v) if !v.starts_with("--") => root = v.clone(),
                _ => {
                    eprintln!("--root needs a directory\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--pass-env" => match it.next() {
                Some(v) if is_env_name(v) => pass_env.push(v.clone()),
                _ => {
                    eprintln!("--pass-env needs an environment variable name\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("unknown argument {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let root = match Path::new(&root).canonicalize() {
        Ok(r) if r.is_dir() => r,
        _ => {
            eprintln!("--root {root}: not a directory");
            return ExitCode::from(2);
        }
    };
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("assay mcp: can't find the assay binary: {e}");
            return ExitCode::from(2);
        }
    };
    eprintln!("assay mcp: serving {} on stdio", root.display());
    let inherited: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let server = Server { root, exe, limit: CALL_LIMIT, inherited, pass_env };
    let mut out = std::io::stdout().lock();
    let mut input = std::io::stdin().lock();
    loop {
        let mut line = Vec::new();
        match (&mut input).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let reply = if line.len() > MAX_LINE && !line.ends_with(b"\n") {
            // Too long: drop the rest of the line, then say so.
            let mut rest = Vec::new();
            while let Ok(n) = (&mut input).take(1 << 16).read_until(b'\n', &mut rest) {
                if n == 0 || rest.ends_with(b"\n") {
                    break;
                }
                rest.clear();
            }
            Some(error(Value::Null, -32600, "request line too long"))
        } else if line.trim_ascii().is_empty() {
            continue;
        } else {
            server.handle_line(&line)
        };
        if let Some(reply) = reply {
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    ExitCode::SUCCESS
}

struct Server {
    /// The canonical project directory every path must stay inside.
    root: PathBuf,
    exe: PathBuf,
    /// The most one tool call may run.
    limit: Duration,
    /// The environment `assay mcp` was started with; a child gets only the allowed part of it.
    inherited: Vec<(OsString, OsString)>,
    /// The extra names `--pass-env` lets through to a child.
    pass_env: Vec<String>,
}

/// Whether `v` can name an environment variable: non-empty, with no `=` or NUL.
fn is_env_name(v: &str) -> bool {
    !v.is_empty() && !v.starts_with("--") && !v.contains(['=', '\0'])
}

/// The part of `inherited` a child may see: the allow-list and the names `--pass-env` adds.
fn child_env(inherited: &[(OsString, OsString)], pass_env: &[String]) -> Vec<(OsString, OsString)> {
    inherited
        .iter()
        .filter(|(k, _)| {
            k.to_str().is_some_and(|name| {
                KEEP_ENV.contains(&name)
                    || KEEP_PREFIXES.iter().any(|p| name.starts_with(p))
                    || pass_env.iter().any(|p| p == name)
            })
        })
        .cloned()
        .collect()
}

/// A JSON-RPC error: code and message.
type Rpc = (i64, String);

fn bad_params(why: impl Into<String>) -> Rpc {
    (-32602, why.into())
}

impl Server {
    fn handle_line(&self, line: &[u8]) -> Option<Value> {
        let msg: Value = match serde_json::from_slice(line) {
            Ok(m) => m,
            Err(e) => return Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if msg.is_array() || !msg.is_object() {
            return Some(error(Value::Null, -32600, "expected one JSON-RPC request object per line"));
        }
        // An id is a string or a number (MCP forbids null); anything else can't be echoed.
        if msg.get("id").is_some_and(|id| !(id.is_string() || id.is_number())) {
            return Some(error(Value::Null, -32600, "id must be a string or a number"));
        }
        let Some(method) = msg["method"].as_str() else {
            // A response to something we never sent gets no answer; other junk gets an error.
            if msg.get("result").is_some() || msg.get("error").is_some() {
                return None;
            }
            return msg.get("id").map(|id| error(id.clone(), -32600, "no method"));
        };
        if msg["jsonrpc"] != "2.0" {
            return msg.get("id").map(|id| error(id.clone(), -32600, "jsonrpc must be \"2.0\""));
        }
        let id = msg.get("id").cloned();
        if id.is_some() && method.starts_with("notifications/") {
            return id.map(|id| error(id, -32601, &format!("{method} is a notification, not a request")));
        }
        let result = self.dispatch(method, &msg["params"]);
        // A notification (no id) gets no reply, even a failed one.
        let id = id?;
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, why)) => error(id, code, &why),
        })
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, Rpc> {
        match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str();
                let version = asked.filter(|v| VERSIONS.contains(v)).unwrap_or(VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {}, "resources": {} },
                    "serverInfo": { "name": "assay", "version": env!("CARGO_PKG_VERSION") },
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => self.call(params),
            "resources/list" => Ok(json!({ "resources": [
                { "uri": "assay://reference", "name": "reference", "title": "Assay language reference",
                  "description": "spec/reference.md: the whole language", "mimeType": "text/markdown" },
                { "uri": "assay://codes", "name": "codes", "title": "Diagnostic codes",
                  "description": "The catalogue of diagnostic codes and lints (reference §15)", "mimeType": "text/markdown" },
            ] })),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            "resources/read" => {
                let uri = params["uri"].as_str().ok_or_else(|| bad_params("uri is required"))?;
                let text = match uri {
                    "assay://reference" => REFERENCE.to_string(),
                    "assay://codes" => codes(),
                    other => return Err((-32002, format!("no resource {other}"))),
                };
                Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }))
            }
            m if m.starts_with("notifications/") => Ok(Value::Null),
            other => Err((-32601, format!("method not found: {other}"))),
        }
    }

    fn call(&self, params: &Value) -> Result<Value, Rpc> {
        let name = params["name"].as_str().ok_or_else(|| bad_params("name is required"))?;
        let empty = json!({});
        let args = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(a) if a.is_object() => a,
            Some(_) => return Err(bad_params("arguments must be an object")),
        };
        let spec =
            tools().into_iter().find(|t| t["name"] == name).ok_or_else(|| bad_params(format!("no tool {name}")))?;
        // Only the arguments the tool declares.
        let known: Vec<&str> =
            spec["inputSchema"]["properties"].as_object().unwrap().keys().map(|k| k.as_str()).collect();
        if let Some(k) = args.as_object().unwrap().keys().find(|k| !known.contains(&k.as_str())) {
            return Err(bad_params(format!("{name} has no argument `{k}`")));
        }
        let argv = self.argv(name, args)?;
        Ok(self.run(name, &argv))
    }

    /// The command line a tool call stands for, with every path checked.
    fn argv(&self, tool: &str, a: &Value) -> Result<Vec<String>, Rpc> {
        let mut v: Vec<String> = Vec::new();
        let command = if tool == "draft_from_code" { "draft" } else { tool };
        v.push(command.to_string());
        if tool == "draft_from_code" {
            let from = self.path(a, "from_code", true)?.ok_or_else(|| bad_params("from_code is required"))?;
            v.extend(["--from-code".into(), from]);
            if let Some(p) = self.string(a, "package")? {
                v.extend(["--package".into(), p]);
            }
            if let Some(out) = self.out_path(a)? {
                v.extend(["--out".into(), out]);
            }
            return Ok(v);
        }
        if matches!(tool, "check" | "conform" | "rules" | "coverage" | "test") {
            v.extend(["--format".into(), "json".into()]);
        }
        if tool != "check" {
            if let Some(d) = self.path(a, "crate_dir", true)? {
                v.extend(["--crate-dir".into(), d]);
            }
        }
        match tool {
            "coverage" => {
                if a["all"].as_bool() == Some(true) {
                    v.push("--all".into());
                }
                if let Some(m) = a.get("min").filter(|m| !m.is_null()) {
                    let m = m
                        .as_f64()
                        .filter(|m| (0.0..=100.0).contains(m))
                        .ok_or_else(|| bad_params("min is a number from 0 to 100"))?;
                    v.extend(["--min".into(), m.to_string()]);
                }
            }
            "test" => {
                for (key, flag) in [("seed", "--seed"), ("cases", "--cases")] {
                    if let Some(n) = a.get(key).filter(|n| !n.is_null()) {
                        let n = n.as_u64().ok_or_else(|| bad_params(format!("{key} is a whole number")))?;
                        v.extend([flag.into(), n.to_string()]);
                    }
                }
            }
            _ => {}
        }
        let paths = match a.get("paths").filter(|p| !p.is_null()) {
            None => vec![],
            Some(p) => p
                .as_array()
                .ok_or_else(|| bad_params("paths is a list of strings"))?
                .iter()
                .map(|p| p.as_str().ok_or_else(|| bad_params("paths is a list of strings")))
                .collect::<Result<Vec<_>, _>>()?,
        };
        if paths.is_empty() && matches!(tool, "check") {
            v.push(".".into());
        } else if paths.is_empty() {
            return Err(bad_params("paths needs at least one spec file or directory"));
        }
        for p in paths {
            v.push(self.resolve(p, true)?);
        }
        Ok(v)
    }

    fn string(&self, a: &Value, key: &str) -> Result<Option<String>, Rpc> {
        match a.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(Value::String(s)) if !s.starts_with('-') && !s.is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(bad_params(format!("{key} must be a non-empty string that doesn't start with `-`"))),
        }
    }

    fn path(&self, a: &Value, key: &str, must_exist: bool) -> Result<Option<String>, Rpc> {
        match a.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(Value::String(s)) => self.resolve(s, must_exist).map(Some),
            Some(_) => Err(bad_params(format!("{key} must be a string"))),
        }
    }

    /// `path` relative to the root (or absolute), made canonical and required to be inside it. The
    /// result is relative to the root (the children run there), `.` for the root itself.
    fn resolve(&self, path: &str, must_exist: bool) -> Result<String, Rpc> {
        if path.is_empty() || path.contains('\0') {
            return Err(bad_params("a path can't be empty or hold a NUL"));
        }
        let joined = self.root.join(path);
        let real = if must_exist {
            joined.canonicalize().map_err(|_| bad_params(format!("{path}: no such file or directory in the root")))?
        } else {
            // A file to create: its directory must exist inside the root, and the name is plain.
            let name = joined
                .file_name()
                .filter(|n| *n != ".." && *n != ".")
                .ok_or_else(|| bad_params(format!("{path}: not a file name")))?;
            let dir = joined
                .parent()
                .and_then(|d| d.canonicalize().ok())
                .ok_or_else(|| bad_params(format!("{path}: its directory doesn't exist")))?;
            let real = dir.join(name);
            // An existing symlink at the name would be followed by the write.
            if real.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(bad_params(format!("{path}: is a symlink")));
            }
            real
        };
        let rel = real.strip_prefix(&self.root).map_err(|_| bad_params(format!("{path}: outside the root")))?;
        let rel = if rel.as_os_str().is_empty() { ".".to_string() } else { rel.to_string_lossy().to_string() };
        if rel.starts_with('-') {
            return Ok(format!("./{rel}"));
        }
        Ok(rel)
    }

    fn out_path(&self, a: &Value) -> Result<Option<String>, Rpc> {
        let Some(Value::String(s)) = a.get("out").filter(|v| !v.is_null()) else {
            return if a.get("out").is_some_and(|v| !v.is_null()) {
                Err(bad_params("out must be a string"))
            } else {
                Ok(None)
            };
        };
        let rel = self.resolve(s, false)?;
        // A draft is a spec: a `.assay` file, not a hidden or build file such as `.envrc`,
        // `.cargo/config.toml` or `.git/hooks/…`.
        if Path::new(&rel).extension().is_none_or(|x| x != "assay")
            || Path::new(&rel)
                .components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.') && c.as_os_str() != ".")
        {
            return Err(bad_params(format!("{s}: out must be a `.assay` file in a visible folder")));
        }
        // The CLI refuses an existing file too; refusing here names the reason for the client.
        if self.root.join(&rel).exists() {
            return Err(bad_params(format!("{s} exists: draft_from_code never overwrites a file")));
        }
        Ok(Some(rel))
    }

    /// Runs the command and shapes its outcome as a tool result.
    fn run(&self, tool: &str, argv: &[String]) -> Value {
        let (code, stdout, stderr) = match self.spawn(argv) {
            Ok(r) => r,
            Err(why) => return tool_error(&why),
        };
        let stderr = stderr.trim().to_string();
        if tool == "draft_from_code" {
            return if code == Some(0) {
                let wrote = argv.iter().any(|a| a == "--out");
                let summary = if wrote {
                    format!("draft written: {}", stderr.lines().last().unwrap_or("done"))
                } else {
                    "draft spec".to_string()
                };
                json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": stdout }], "isError": false })
            } else {
                tool_error(&format!(
                    "assay draft exited {}: {stderr}",
                    code.map_or("by signal".into(), |c| c.to_string())
                ))
            };
        }
        // 0 is clean and 1 is findings; the report is on stdout either way.
        let report: Option<Value> = if matches!(code, Some(0 | 1)) { serde_json::from_str(&stdout).ok() } else { None };
        let Some(report) = report else {
            return tool_error(&format!(
                "assay {tool} exited {}: {stderr}",
                code.map_or("by signal".into(), |c| c.to_string())
            ));
        };
        let findings = match &report {
            Value::Array(a) => a.len(),
            r => r["findings"].as_array().map_or(0, |a| a.len()),
        };
        let summary = format!(
            "assay {tool}: {}, {findings} finding{}",
            if code == Some(0) { "ok" } else { "findings reported" },
            if findings == 1 { "" } else { "s" }
        );
        json!({
            "content": [
                { "type": "text", "text": summary },
                { "type": "text", "text": serde_json::to_string(&report).unwrap_or_default() },
            ],
            "structuredContent": { "exit_code": code, "report": report },
            "isError": false,
        })
    }

    /// Runs this binary with `argv` in the root, in its own process group: (exit code, stdout,
    /// stderr). Past the limit the whole group is killed, so cargo, test binaries and
    /// rust-analyzer don't outlive the call.
    fn spawn(&self, argv: &[String]) -> Result<(Option<i32>, String, String), String> {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .envs(child_env(&self.inherited, &self.pass_env))
            .args(argv)
            .current_dir(&self.root)
            .env("ASSAY_CONFINE", &self.root);
        match run_in_group(cmd, self.limit) {
            Ok(o) => Ok((
                o.status.code(),
                String::from_utf8_lossy(&o.stdout).to_string(),
                String::from_utf8_lossy(&o.stderr).to_string(),
            )),
            Err(GroupError::Spawn(e)) => Err(format!("can't run assay: {e}")),
            Err(GroupError::TimedOut) => Err(format!("stopped after {} seconds", self.limit.as_secs())),
        }
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tool_error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

/// §15 up to its JSON and SARIF subsection: the table of codes, then the lints.
fn codes() -> String {
    let after = REFERENCE.split("## 15. Diagnostics").nth(1).unwrap_or("");
    let section = after.split("### 15.2").next().unwrap_or(after);
    format!("## Diagnostics{section}")
}

fn tools() -> Vec<Value> {
    let paths = json!({ "type": "array", "items": { "type": "string" }, "description": "spec files or directories, relative to the root" });
    let crate_dir = json!({ "type": "string", "description": "the Rust crate, relative to the root, if no `bind … = rust(\"DIR\")` block names it" });
    // MCP tool annotations (2025-06-18). None of these reaches the network.
    let tool = |name: &str,
                description: &str,
                props: Value,
                required: Vec<&str>,
                read_only: bool,
                destructive: bool| {
        let mut annotations = json!({ "readOnlyHint": read_only, "openWorldHint": false });
        if !read_only {
            annotations["destructiveHint"] = json!(destructive);
        }
        json!({
            "name": name,
            "description": description,
            "annotations": annotations,
            "inputSchema": { "type": "object", "properties": props, "required": required, "additionalProperties": false },
        })
    };
    vec![
        tool("check", "Report errors and warnings in .assay files, as `assay check --format json`. Read-only: it reads the spec files under the root and runs no project code.",
            json!({ "paths": paths }), vec![], true, false),
        tool("conform", "Compare the spec with the Rust code its `bind` block names: what conforms, what is planned and what differs. RUNS PROJECT CODE: it builds the crate with cargo (which runs the crate's and its dependencies' build scripts and proc macros) and runs a probe test binary, under the conform timeout. Writes the crate's `target/` directory.",
            json!({ "paths": paths, "crate_dir": crate_dir }), vec!["paths"], false, false),
        tool("rules", "Check the spec's `rules` and `effects` against facts read from the Rust code (needs rust-analyzer). RUNS PROJECT CODE: rust-analyzer builds the crate, which runs its build scripts and proc macros. Writes a cache under the crate's `target/assay/facts`.",
            json!({ "paths": paths, "crate_dir": crate_dir }), vec!["paths"], false, false),
        tool("coverage", "How much of the Rust code the spec covers (needs rust-analyzer). RUNS PROJECT CODE: rust-analyzer builds the crate, which runs its build scripts and proc macros. Writes a cache under the crate's `target/assay/facts`.",
            json!({ "paths": paths, "crate_dir": crate_dir, "all": { "type": "boolean", "description": "list every item" },
                    "min": { "type": "number", "description": "exit status 1 if less than this percent of public items is covered (0-100)" } }), vec!["paths"], false, false),
        tool("test", "Emit the spec's checks as Rust tests into the crate's tests/assay.rs and RUN them with cargo: this builds and executes generated code and the crate's build scripts. Overwrites tests/assay.rs and writes assay.regressions and target/ in the crate. Reports each check: holds, violated, vacuous or unchecked.",
            json!({ "paths": paths, "crate_dir": crate_dir,
                    "seed": { "type": "integer", "minimum": 0, "description": "run seed" },
                    "cases": { "type": "integer", "minimum": 0, "description": "cases per check (default 256)" } }), vec!["paths"], false, true),
        tool("draft_from_code", "Write a first spec for a Rust crate from its public items and code facts. RUNS PROJECT CODE: it runs rust-analyzer (which builds the crate, running its build scripts and proc macros) and `git status` in the crate. Without `out` it returns the draft and writes nothing in the project but rust-analyzer's cache under the crate's `target/`; with `out` (a new `.assay` file inside the root) it also writes the draft there, and refuses to overwrite.",
            json!({ "from_code": { "type": "string", "description": "the crate directory, relative to the root" },
                    "package": { "type": "string", "description": "the package, if the directory holds several" },
                    "out": { "type": "string", "description": "a new `.assay` file to write the draft to, relative to the root" } }), vec!["from_code"], false, false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        let root = std::env::temp_dir().canonicalize().unwrap();
        Server { root, exe: PathBuf::from("assay"), limit: CALL_LIMIT, inherited: Vec::new(), pass_env: Vec::new() }
    }

    /// The `PATH` a test's child needs to find `sleep`, as the real server would have it.
    fn path_var() -> (OsString, OsString) {
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default())
    }

    #[test]
    fn a_child_sees_only_the_allow_list_and_the_passed_names() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("assay-mcp-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A "tool" that prints two inherited variables, and the root it was confined to.
        let script = dir.join("tool.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf '%s|%s' \"${SECRET_TOKEN-unset}\" \"${OTHER_KEY-unset}\"\n")
            .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = dir.canonicalize().unwrap();
        let inherited = vec![path_var(), ("SECRET_TOKEN".into(), "x".into()), ("OTHER_KEY".into(), "y".into())];
        let run = |pass: &[&str]| {
            let s = Server {
                root: root.clone(),
                exe: script.clone(),
                limit: Duration::from_secs(30),
                inherited: inherited.clone(),
                pass_env: pass.iter().map(|p| p.to_string()).collect(),
            };
            s.spawn(&[]).unwrap().1
        };
        // Without --pass-env, neither variable reaches the child.
        assert_eq!(run(&[]), "unset|unset");
        // --pass-env lets exactly the named one through.
        assert_eq!(run(&["SECRET_TOKEN"]), "x|unset");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_child_environment_is_the_allow_list_and_pass_env() {
        let inherited: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/bin".into()),
            ("LC_ALL".into(), "C".into()),
            ("ASSAY_X".into(), "1".into()),
            ("AWS_SECRET_ACCESS_KEY".into(), "k".into()),
            ("ANTHROPIC_API_KEY".into(), "k".into()),
        ];
        let names =
            |v: Vec<(OsString, OsString)>| v.into_iter().map(|(k, _)| k.into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(names(child_env(&inherited, &[])), ["PATH", "LC_ALL", "ASSAY_X"]);
        assert_eq!(
            names(child_env(&inherited, &["ANTHROPIC_API_KEY".into()])),
            ["PATH", "LC_ALL", "ASSAY_X", "ANTHROPIC_API_KEY"]
        );
        assert!(is_env_name("SECRET_TOKEN"));
        assert!(!is_env_name(""));
        assert!(!is_env_name("A=B"));
        assert!(!is_env_name("--root"));
    }

    #[test]
    fn every_tool_declares_its_arguments_and_has_a_description() {
        for t in tools() {
            assert!(t["description"].as_str().is_some_and(|d| d.len() > 20), "{t}");
            assert_eq!(t["inputSchema"]["additionalProperties"], false);
        }
        assert_eq!(tools().len(), 6);
    }

    #[test]
    fn the_codes_resource_is_the_table_and_the_lints() {
        let c = codes();
        assert!(c.contains("`N011`") && c.contains("15.1 Lints") && !c.contains("15.2 JSON"));
    }

    #[test]
    fn a_path_outside_the_root_is_refused() {
        let s = server();
        assert!(s.resolve("/etc/passwd", true).is_err());
        assert!(s.resolve("../../etc", true).is_err());
        assert!(s.resolve(".", true).is_ok());
    }

    #[test]
    fn a_notification_gets_no_reply_and_junk_gets_an_error() {
        let s = server();
        assert!(s.handle_line(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert_eq!(s.handle_line(b"{nope").unwrap()["error"]["code"], -32700);
        assert_eq!(s.handle_line(br#"{"jsonrpc":"2.0","id":1,"method":"zzz"}"#).unwrap()["error"]["code"], -32601);
    }

    #[test]
    fn the_call_limit_kills_the_whole_process_group() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("assay-mcp-group-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A "tool" that starts a grandchild, records its pid and waits.
        let script = dir.join("tool.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nsleep 600 &\necho $! > {d}/pid.tmp\nmv {d}/pid.tmp {d}/pid\nwait\n", d = dir.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s = Server {
            root: dir.canonicalize().unwrap(),
            exe: script,
            limit: Duration::from_secs(5), // not 500 ms: shell start-up races it under load
            inherited: vec![path_var()],
            pass_env: Vec::new(),
        };
        let r = s.spawn(&[]);
        assert!(r.is_err_and(|e| e.contains("stopped after")));
        let pid = std::fs::read_to_string(dir.join("pid")).unwrap().trim().to_string();
        // The grandchild is gone (killed with the group), not orphaned.
        let mut gone = false;
        for _ in 0..50 {
            if !Path::new(&format!("/proc/{pid}")).exists()
                || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|t| t.contains(") Z"))
            {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(gone, "grandchild {pid} survived the kill");
    }
}
