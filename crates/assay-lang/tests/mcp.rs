//! `assay mcp`: one whole session against the real binary on a planted project, and the parse of
//! every flag. The project goes under the target dir's temp folder, never in the source tree.
//! `rules` needs rust-analyzer, as it does for people.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

const SPEC: &str = r#"package demo

component Shop {}
component Api {}
interface Pricer {
    fn price(n: u32) -> u32
}

rules {
    api_not_shop: never_uses(Api, Shop)
}

bind demo = rust("code") {}
"#;

const LIB: &str = r#"pub struct Shop;
impl Shop {
    pub fn open(&self) {}
}
pub struct Api;
impl Api {
    pub fn handle(&self, s: &Shop) {
        s.open()
    }
}
"#;

fn plant(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mcp").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("project/code/src")).unwrap();
    let p = dir.join("project");
    std::fs::write(p.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(p.join("demo.assay"), SPEC).unwrap();
    std::fs::write(p.join("bad.assay"), "package bad\n\ninterface P {\n    fn f(n: Nope) -> u32\n}\n").unwrap();
    std::fs::write(p.join("code/Cargo.toml"), "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n")
        .unwrap();
    std::fs::write(p.join("code/src/lib.rs"), LIB).unwrap();
    // A file outside the root, and a link to it from inside.
    // The secret has an error, so a read of it would show in a report.
    std::fs::write(dir.join("secret.assay"), "package secret\n\ninterface S {\n    fn f(n: Leaked) -> u32\n}\n")
        .unwrap();
    std::os::unix::fs::symlink("../secret.assay", p.join("link.assay")).unwrap();
    // A symlinked directory out of the root, and a loop back into it.
    std::os::unix::fs::symlink("..", p.join("up")).unwrap();
    std::os::unix::fs::symlink(".", p.join("loop")).unwrap();
    // A spec that binds a crate outside the root.
    std::fs::create_dir_all(dir.join("outside/src")).unwrap();
    std::fs::write(
        dir.join("outside/Cargo.toml"),
        "[package]\nname = \"outside\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("outside/src/lib.rs"), "pub fn f() {}\n").unwrap();
    std::fs::write(p.join("outbind.assay"), "package outbound\n\nbind outbound = rust(\"../outside\") {}\n").unwrap();
    p
}

fn assay() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_assay"));
    c.env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("mcp-target"));
    c
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Session {
    fn start(root: &Path) -> Session {
        let mut child = assay()
            .args(["mcp", "--root"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Session { child, stdin, stdout, next: 1 }
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout held more than protocol: {e}: {line:?}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let r = self.read();
        assert_eq!(r["id"], id);
        assert_eq!(r["jsonrpc"], "2.0");
        r
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({ "name": tool, "arguments": args }))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The command, confined to `root` as `assay mcp` runs it (the planted project has symlink loops).
fn cli(root: &Path, args: &[&str]) -> Output {
    assay().args(args).env("ASSAY_CONFINE", root).current_dir(root).output().unwrap()
}

#[test]
fn a_whole_session() {
    let root = plant("session");
    let mut s = Session::start(&root);

    let init = s.request(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "assay");
    assert_eq!(init["result"]["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["capabilities"]["resources"].is_object());
    // A version we don't know gets ours; one we do know is kept.
    assert_eq!(
        s.request("initialize", json!({ "protocolVersion": "1999-01-01" }))["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(
        s.request("initialize", json!({ "protocolVersion": "2024-11-05" }))["result"]["protocolVersion"],
        "2024-11-05"
    );
    // A notification gets no reply: the next answer is the ping's.
    s.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));

    let list = s.request("tools/list", json!({}));
    let names: Vec<&str> =
        list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["check", "conform", "rules", "coverage", "test", "draft_from_code"]);
    let test = list["result"]["tools"][4]["description"].as_str().unwrap();
    assert!(test.contains("RUN") && test.contains("generated"), "{test}");

    // check: the report is the CLI's JSON.
    let r = s.call("check", json!({ "paths": ["bad.assay"] }));
    let res = &r["result"];
    assert_eq!(res["isError"], false);
    let want: Value = serde_json::from_slice(&cli(&root, &["check", "--format", "json", "bad.assay"]).stdout).unwrap();
    assert_eq!(res["structuredContent"]["report"], want);
    assert_eq!(res["structuredContent"]["exit_code"], 1);
    assert_eq!(want[0]["code"], "N001");
    assert!(res["content"][0]["text"].as_str().unwrap().contains("1 finding"));
    assert_eq!(serde_json::from_str::<Value>(res["content"][1]["text"].as_str().unwrap()).unwrap(), want);

    // check with no paths looks at the root, and doesn't follow `link.assay` (to a file with an
    // error), `up` (to the folder above) or the `loop` back into the root. It is the command's
    // report with the confinement on.
    let r = s.call("check", json!({}));
    let confined = cli(&root, &["check", "--format", "json", "."]);
    let want: Value = serde_json::from_slice(&confined.stdout).unwrap();
    assert_eq!(r["result"]["structuredContent"]["report"], want);
    let text = r["result"]["structuredContent"]["report"].to_string();
    assert!(!text.contains("secret") && !text.contains("Leaked") && !text.contains("link.assay"), "{text}");
    assert!(text.contains("bad.assay"), "{text}");
    let r = s.call("check", json!({ "paths": ["."] }));
    assert_eq!(r["result"]["structuredContent"]["report"], want);
    // Asked for directly, a symlinked directory or file is refused by the path check.
    assert_eq!(s.call("check", json!({ "paths": ["up"] }))["error"]["code"], -32602);
    // A spec that binds a crate outside the root is refused, naming the reason.
    let r = s.call("conform", json!({ "paths": ["outbind.assay"] }));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("outside the root"), "{r}");
    // `out` must be a `.assay` file in a visible folder, and not behind a symlink.
    for out in ["Makefile", "build.rs", ".envrc", ".cargo/x.assay", "up/new.assay", "link2.assay"] {
        std::os::unix::fs::symlink("../secret.assay", root.join("link2.assay")).ok();
        let r = s.call("draft_from_code", json!({ "from_code": "code", "out": out }));
        assert_eq!(r["error"]["code"], -32602, "{out}: {r}");
    }
    assert!(!root.join("Makefile").exists() && !root.parent().unwrap().join("new.assay").exists());

    // Tool annotations: only `check` is read-only, and none reaches the network.
    for t in list["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["annotations"]["openWorldHint"], false);
        assert_eq!(t["annotations"]["readOnlyHint"], t["name"] == "check", "{t}");
        let d = t["description"].as_str().unwrap();
        assert!(t["name"] == "check" || d.contains("RUNS PROJECT CODE") || d.contains("RUN"), "{t}");
    }

    // Protocol details: a response is never answered; a bad jsonrpc, id or notification-as-request is.
    s.send(json!({ "jsonrpc": "2.0", "id": 99, "result": {} }));
    s.send(json!({ "id": 5, "method": "ping" }));
    assert_eq!(s.read()["error"]["code"], -32600);
    s.send(json!({ "jsonrpc": "2.0", "id": { "a": 1 }, "method": "ping" }));
    assert_eq!(s.read()["error"]["code"], -32600);
    s.send(json!({ "jsonrpc": "2.0", "id": 6, "method": "notifications/initialized" }));
    assert_eq!(s.read()["error"]["code"], -32601);
    // A tools/call sent as a notification runs nothing and gets no reply.
    s.send(json!({ "jsonrpc": "2.0", "method": "tools/call", "params": { "name": "check", "arguments": {} } }));
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));

    // rules: the CLI's JSON, whatever rust-analyzer made of the code.
    let r = s.call("rules", json!({ "paths": ["demo.assay"] }));
    let o = cli(&root, &["rules", "--format", "json", "demo.assay"]);
    match o.status.code() {
        Some(0 | 1) => {
            let want: Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(r["result"]["structuredContent"]["report"], want);
            assert_eq!(r["result"]["structuredContent"]["exit_code"], o.status.code().unwrap());
        }
        _ => assert_eq!(r["result"]["isError"], true, "{r}"),
    }

    // Resources.
    let reference = s.request("resources/read", json!({ "uri": "assay://reference" }));
    assert!(reference["result"]["contents"][0]["text"].as_str().unwrap().contains("## 15. Diagnostics"));
    let codes = s.request("resources/read", json!({ "uri": "assay://codes" }));
    let codes = codes["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(codes.contains("`N001`") && codes.contains("`C001`"));
    assert_eq!(s.request("resources/list", json!({}))["result"]["resources"].as_array().unwrap().len(), 2);
    assert!(s.request("resources/read", json!({ "uri": "file:///etc/passwd" }))["error"].is_object());

    // Paths outside the root are an MCP error: `..`, an absolute path, a symlink out, a bad crate dir.
    for args in [
        json!({ "paths": ["../secret.assay"] }),
        json!({ "paths": ["/etc/passwd"] }),
        json!({ "paths": ["link.assay"] }),
        json!({ "paths": ["demo.assay"], "crate_dir": ".." }),
    ] {
        let tool = if args.get("crate_dir").is_some() { "conform" } else { "check" };
        let r = s.call(tool, args.clone());
        assert_eq!(r["error"]["code"], -32602, "{args}: {r}");
        assert!(r["error"]["message"].as_str().unwrap().contains("outside the root"), "{r}");
    }
    let r = s.call("draft_from_code", json!({ "from_code": "code", "out": "../elsewhere.assay" }));
    assert_eq!(r["error"]["code"], -32602);
    assert!(!root.parent().unwrap().join("elsewhere.assay").exists());

    // draft_from_code writes only an explicit new file, and won't overwrite.
    let r = s.call("draft_from_code", json!({ "from_code": "code", "out": "drafted.assay" }));
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(root.join("drafted.assay").is_file());
    let r = s.call("draft_from_code", json!({ "from_code": "code", "out": "drafted.assay" }));
    assert_eq!(r["error"]["code"], -32602);
    assert!(r["error"]["message"].as_str().unwrap().contains("never overwrites"));
    let r = s.call("draft_from_code", json!({ "from_code": "code" }));
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(r["result"]["content"][1]["text"].as_str().unwrap().contains("package demo"));

    // Bad params and unknown things.
    assert_eq!(s.call("nope", json!({}))["error"]["code"], -32602);
    assert_eq!(s.call("check", json!({ "paths": "bad.assay" }))["error"]["code"], -32602);
    assert_eq!(s.call("check", json!({ "extra": 1 }))["error"]["code"], -32602);
    assert_eq!(s.call("conform", json!({}))["error"]["code"], -32602);
    assert_eq!(s.call("coverage", json!({ "paths": ["demo.assay"], "min": 101 }))["error"]["code"], -32602);
    assert_eq!(s.request("tools/call", json!({}))["error"]["code"], -32602);
    assert_eq!(s.request("resources/read", json!({}))["error"]["code"], -32602);

    // An unknown method is -32601; junk is -32700, and the session goes on.
    assert_eq!(s.request("no/such", json!({}))["error"]["code"], -32601);
    writeln!(s.stdin, "{{not json").unwrap();
    let r = s.read();
    assert_eq!(r["error"]["code"], -32700);
    assert_eq!(r["id"], Value::Null);
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn a_tool_that_fails_is_a_tool_error() {
    let root = plant("fails");
    let mut s = Session::start(&root);
    // The named crate has no spec binding, so `conform` needs --crate-dir: exit 2 from the command.
    let r = s.call("conform", json!({ "paths": ["bad.assay"] }));
    assert_eq!(r["result"]["isError"], true, "{r}");
}

#[test]
fn flags_parse() {
    let root = plant("flags");
    let run = |args: &[&str]| assay().arg("mcp").args(args).current_dir(&root).stdin(Stdio::null()).output().unwrap();
    // End of input ends the server cleanly.
    assert_eq!(run(&[]).status.code(), Some(0));
    assert_eq!(run(&["--root", "."]).status.code(), Some(0));
    assert_eq!(run(&["--root", "code"]).status.code(), Some(0));
    for bad in [
        &["--root"][..],
        &["--root", "--x"],
        &["--root", "nowhere"],
        &["--root", "demo.assay"],
        &["--bogus"],
        &["stray"],
    ] {
        let o = run(bad);
        assert_eq!(o.status.code(), Some(2), "{bad:?}");
        assert!(o.stdout.is_empty(), "{bad:?}: stdout must stay empty");
    }
}

#[test]
fn stdout_is_only_protocol() {
    let root = plant("stdout");
    let mut s = Session::start(&root);
    s.call("check", json!({ "paths": ["demo.assay"] }));
    s.call("check", json!({ "paths": ["bad.assay"] }));
    // `read` parses each line as JSON, so any stray output would have failed above; one more ping.
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn a_directory_walk_with_loops_finishes_and_the_cli_alone_is_unchanged() {
    // Without the confinement the CLI follows `link.assay`, as before: only `assay mcp` confines.
    let root = plant("cli");
    std::fs::remove_file(root.join("up")).unwrap();
    std::fs::remove_file(root.join("loop")).unwrap();
    let o = assay().args(["check", "--format", "json", "link.assay"]).current_dir(&root).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("Leaked"));
}

#[test]
fn a_long_line_and_a_line_that_is_not_utf8_are_refused_and_the_session_goes_on() {
    let root = plant("lines");
    let mut s = Session::start(&root);
    // Longer than the limit (the server reads as we write, and answers once the line ends).
    let chunk = vec![b'a'; 1 << 20];
    for _ in 0..17 {
        s.stdin.write_all(&chunk).unwrap();
    }
    s.stdin.write_all(b"\n").unwrap();
    let r = s.read();
    assert_eq!(r["error"]["code"], -32600);
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
    s.stdin.write_all(b"\xff\xfe\n").unwrap();
    assert_eq!(s.read()["error"]["code"], -32700);
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn the_test_tool_runs() {
    let root = plant("testtool");
    let mut s = Session::start(&root);
    let r = s.call("test", json!({ "paths": ["demo.assay"], "crate_dir": "code", "cases": 4 }));
    let o = cli(&root, &["test", "--format", "json", "--cases", "4", "--crate-dir", "code", "demo.assay"]);
    match o.status.code() {
        Some(0 | 1) => {
            let want: Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(r["result"]["structuredContent"]["report"], want, "{r}");
        }
        _ => assert_eq!(r["result"]["isError"], true, "{r}"),
    }
}
