//! The driver protocol (spec/bindings/driver.md): checks written in Rust, run against a
//! subject in another language.
//!
//! The subject is a process that reads one JSON request per line on stdin and writes one
//! JSON reply per line on stdout. Each test thread starts its own process on first use and
//! keeps it, so tests run in parallel without sharing a subject.
//!
//! ```text
//! → {"protocol":1,"package":"examples::pricing::options"}
//! ← {"protocol":1}
//! → {"component":"Binomial","params":{"steps":100},"op":"price","args":{"option":{…},"market":{…}}}
//! ← {"ok":10.45}            the operation returned (for a fallible one: its `Ok`)
//! ← {"err":"Expired"}       a fallible operation returned `Err`
//! ← {"panic":"…"}           the subject raised something the spec doesn't declare
//! ```
//!
//! Values are JSON: records are objects by field name, a unit variant is its name, a variant
//! with values is `{"Name": value}`, `decimal` and `date` are strings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::de::DeserializeOwned;
use serde::ser::SerializeMap;
use serde::Serialize;
use serde_json::Value;

/// The protocol version this runtime speaks.
pub const PROTOCOL: u64 = 1;

/// Where the subject runs: the command (run with `sh -c`) and its directory. `ASSAY_DRIVER`
/// replaces the command.
#[derive(Clone, Copy, Debug)]
pub struct Subject {
    pub package: &'static str,
    pub command: &'static str,
    pub dir: &'static str,
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    buf: Vec<u8>,
    reply: String,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type ProcessKey = (String, &'static str, &'static str);

thread_local! {
    /// This thread's subject processes, by (command, dir, package).
    static PROCESSES: RefCell<HashMap<ProcessKey, Process>> = RefCell::new(HashMap::new());
}

fn command_of(s: &Subject) -> String {
    std::env::var("ASSAY_DRIVER").unwrap_or_else(|_| s.command.to_string())
}

#[derive(Serialize)]
struct Handshake<'a> {
    protocol: u64,
    package: &'a str,
}

struct Args<'a>(&'a [(&'a str, Value)]);

impl Serialize for Args<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

#[derive(Serialize)]
struct Request<'a, P: Serialize> {
    component: &'a str,
    params: &'a P,
    op: &'a str,
    args: Args<'a>,
}

fn start(s: &Subject, command: &str) -> Process {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(s.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| panic!("the subject `{command}` didn't start in {}: {e}", s.dir));
    let stdin = child.stdin.take().expect("piped");
    let stdout = BufReader::new(child.stdout.take().expect("piped"));
    let mut p = Process { child, stdin, stdout, buf: Vec::new(), reply: String::new() };
    let hello = Handshake { protocol: PROTOCOL, package: s.package };
    let reply = exchange(&mut p, &hello, command);
    if reply.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL) {
        panic!("the subject `{command}` answered the handshake with {reply}, not {{\"protocol\":{PROTOCOL}}}");
    }
    p
}

fn exchange<R: Serialize>(p: &mut Process, request: &R, command: &str) -> Value {
    p.buf.clear();
    serde_json::to_writer(&mut p.buf, request).expect("spec values serialise");
    p.buf.push(b'\n');
    if let Err(e) = p.stdin.write_all(&p.buf).and_then(|_| p.stdin.flush()) {
        // A subject that exits is found here or at the read, whichever comes first: say the same.
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            let req = String::from_utf8_lossy(&p.buf);
            panic!("the subject `{command}` exited without replying to {} (it closed its input first)", req.trim_end());
        }
        panic!("the subject `{command}` stopped reading: {e}");
    }
    p.reply.clear();
    match p.stdout.read_line(&mut p.reply) {
        Ok(0) => {
            let req = String::from_utf8_lossy(&p.buf);
            panic!("the subject `{command}` exited without replying to {}", req.trim_end());
        }
        Ok(_) => {}
        Err(e) => panic!("the subject `{command}` couldn't be read: {e}"),
    }
    serde_json::from_str(&p.reply).unwrap_or_else(|e| {
        panic!("the subject `{command}` replied with a line that isn't JSON ({e}): {}", p.reply.trim_end())
    })
}

/// What the subject replied to one call.
#[derive(Debug)]
pub enum Reply {
    Ok(Value),
    Err(Value),
}

/// Calls `component.op(args)` in the subject. A `panic` reply, a dead subject or a reply
/// that isn't one of the protocol's panics here, which the check reports as a failure.
pub fn call(s: &Subject, component: &str, params: &impl Serialize, op: &str, args: Vec<(&str, Value)>) -> Reply {
    let request = Request { component, params, op, args: Args(&args) };
    let key = (command_of(s), s.dir, s.package);
    // The process is out of the map while it answers: if the exchange breaks (this panics),
    // it is dropped, and the next call starts a fresh one.
    let taken = PROCESSES.with(|m| m.borrow_mut().remove(&key));
    let mut p = taken.unwrap_or_else(|| start(s, &key.0));
    let reply = exchange(&mut p, &request, &key.0);
    // A subject that raised may be in any state: start afresh next time.
    if reply.get("panic").is_none() {
        PROCESSES.with(|m| m.borrow_mut().insert(key, p));
    }
    let Value::Object(mut o) = reply else { panic!("`{component}.{op}`: the subject replied {reply}, not an object") };
    if let Some(v) = o.remove("ok") {
        Reply::Ok(v)
    } else if let Some(e) = o.remove("err") {
        Reply::Err(e)
    } else if let Some(m) = o.remove("panic") {
        panic!("`{component}.{op}` raised in the subject: {}", m.as_str().map(str::to_string).unwrap_or(m.to_string()))
    } else {
        panic!("`{component}.{op}`: the subject's reply has none of `ok`, `err`, `panic`: {}", Value::Object(o))
    }
}

/// A value as the protocol writes it.
pub fn wire(v: &impl Serialize) -> Value {
    serde_json::to_value(v).expect("spec values serialise")
}

fn decode<T: DeserializeOwned>(v: Value, what: &str) -> T {
    T::deserialize(&v).unwrap_or_else(|e| panic!("{what}: the subject's value {v} doesn't decode ({e})"))
}

impl Reply {
    /// The result of an operation that can't fail.
    pub fn value<T: DeserializeOwned>(self, what: &str) -> T {
        match self {
            Reply::Ok(v) => decode(v, what),
            Reply::Err(e) => panic!("{what} returned the error {e}, but the spec's operation can't fail"),
        }
    }

    /// The result of a fallible operation.
    pub fn result<T: DeserializeOwned, E: DeserializeOwned>(self, what: &str) -> Result<T, E> {
        match self {
            Reply::Ok(v) => Ok(decode(v, what)),
            Reply::Err(e) => Err(decode(e, what)),
        }
    }
}
