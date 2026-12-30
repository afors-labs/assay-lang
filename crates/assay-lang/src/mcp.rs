//! `assay mcp [--root DIR]`: a Model Context Protocol server over stdio (reference §15.3).
//!
//! Newline-delimited JSON-RPC 2.0 on stdin and stdout, written by hand on `serde_json`. Each tool
//! runs the matching `assay` command as a child process (this same binary, `--format json`, in
//! the root), so a tool's report is byte for byte what the command prints and the command's own
//! limits (the conform timeout) apply.
//!
//! Threat surface: a client that can call tools can make assay read any file under the root and,
//! for `test`, build and run generated code against the crate it names, as `assay test` does.
//! Every path argument is resolved with `realpath` and refused if it leaves the root, so neither
//! `..` nor a symlink gets out. The only file a tool writes is the `out` of `draft_from_code`,
//! inside the root, and never over an existing file. There is no network listener, and stdout
//! carries only protocol: the children's stdout is captured, and logs go to stderr. A spec's
//! `bind … = rust("DIR")` block is the spec author's own and is followed as `assay` follows it.

use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const REFERENCE: &str = include_str!("../../../spec/reference.md");
const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// The most a single tool call may take, over any `conform_timeout` inside it.
const CALL_LIMIT: Duration = Duration::from_secs(1800);

pub fn mcp(args: &[String]) -> ExitCode {
    let mut root = ".".to_string();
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
    let server = Server { root, exe };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = server.handle_line(&line) {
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
}

/// A JSON-RPC error: code and message.
type Rpc = (i64, String);

fn bad_params(why: impl Into<String>) -> Rpc {
    (-32602, why.into())
}

impl Server {
    fn handle_line(&self, line: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(e) => return Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if msg.is_array() || !msg.is_object() {
            return Some(error(Value::Null, -32600, "expected one JSON-RPC request object per line"));
        }
        let Some(method) = msg["method"].as_str() else {
            // A response to something we never sent, or junk: nothing to answer.
            return msg.get("id").map(|id| error(id.clone(), -32600, "no method"));
        };
        let id = msg.get("id").cloned();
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

    /// Runs this binary with `argv` in the root: (exit code, stdout, stderr).
    fn spawn(&self, argv: &[String]) -> Result<(Option<i32>, String, String), String> {
        let mut child = Command::new(&self.exe)
            .args(argv)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("can't run assay: {e}"))?;
        let drain = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut s);
                }
                String::from_utf8_lossy(&s).to_string()
            })
        };
        let out = drain(child.stdout.take().map(|s| Box::new(s) as _));
        let err = drain(child.stderr.take().map(|s| Box::new(s) as _));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if start.elapsed() > CALL_LIMIT => {
                    // Our own child, by the handle we hold.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("stopped after {} seconds", CALL_LIMIT.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("waiting for assay: {e}")),
            }
        };
        Ok((status.code(), out.join().unwrap_or_default(), err.join().unwrap_or_default()))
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
    let tool = |name: &str, description: &str, props: Value, required: Vec<&str>| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": props, "required": required, "additionalProperties": false },
        })
    };
    vec![
        tool("check", "Report errors and warnings in .assay files, as `assay check --format json`. Writes nothing.",
            json!({ "paths": paths }), vec![]),
        tool("conform", "Compare the spec with the Rust code its `bind` block names: what conforms, what is planned and what differs. Builds a probe crate with cargo under the conform timeout; writes nothing in the project.",
            json!({ "paths": paths, "crate_dir": crate_dir }), vec!["paths"]),
        tool("rules", "Check the spec's `rules` and `effects` against facts read from the Rust code (needs rust-analyzer). Writes nothing.",
            json!({ "paths": paths, "crate_dir": crate_dir }), vec!["paths"]),
        tool("coverage", "How much of the Rust code the spec covers. Writes nothing.",
            json!({ "paths": paths, "crate_dir": crate_dir, "all": { "type": "boolean", "description": "list every item" },
                    "min": { "type": "number", "description": "exit status 1 if less than this percent of public items is covered (0-100)" } }), vec!["paths"]),
        tool("test", "Emit the spec's checks as Rust tests into the crate's tests/assay.rs and RUN them with cargo: this builds and executes generated code, and writes tests/assay.rs, assay.regressions and target/ in the crate. Reports each check: holds, violated, vacuous or unchecked.",
            json!({ "paths": paths, "crate_dir": crate_dir,
                    "seed": { "type": "integer", "minimum": 0, "description": "run seed" },
                    "cases": { "type": "integer", "minimum": 0, "description": "cases per check (default 256)" } }), vec!["paths"]),
        tool("draft_from_code", "Write a first spec for a Rust crate from its public items and code facts. Without `out` it returns the draft and writes nothing; with `out` (a new file inside the root) it writes it, and refuses to overwrite.",
            json!({ "from_code": { "type": "string", "description": "the crate directory, relative to the root" },
                    "package": { "type": "string", "description": "the package, if the directory holds several" },
                    "out": { "type": "string", "description": "a new file to write the draft to, relative to the root" } }), vec!["from_code"]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        let root = std::env::temp_dir().canonicalize().unwrap();
        Server { root, exe: PathBuf::from("assay") }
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
        assert!(s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert_eq!(s.handle_line("{nope").unwrap()["error"]["code"], -32700);
        assert_eq!(s.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"zzz"}"#).unwrap()["error"]["code"], -32601);
    }
}
