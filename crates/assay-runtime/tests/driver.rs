//! The driver protocol from the Rust side, against subjects written in `sh`: the handshake,
//! the three replies, and what a broken subject looks like in a verdict.

use assay_runtime::driver::{call, wire, Reply, Subject};
use assay_runtime::gen::Int;
use assay_runtime::{check, ensure, Config, Status};

fn subject(command: &'static str) -> Subject {
    Subject { package: "t", command, dir: env!("CARGO_MANIFEST_DIR") }
}

/// Answers the handshake, then each request with `reply`.
macro_rules! answering {
    ($reply:literal) => {
        concat!("read l; echo '{\"protocol\":1}'; while read l; do echo '", $reply, "'; done")
    };
}

#[test]
fn ok_and_err_replies_decode() {
    let ok = subject(answering!(r#"{"ok":2.5}"#));
    let v: f64 = call(&ok, "C", &(), "f", vec![("x", wire(&1))]).value("C.f");
    assert_eq!(v, 2.5);
    let err = subject(answering!(r#"{"err":"Expired"}"#));
    let r: Result<f64, String> = call(&err, "C", &(), "f", vec![]).result("C.f");
    assert_eq!(r, Err("Expired".to_string()));
}

#[test]
fn the_request_carries_component_params_op_and_args() {
    // Echoes each request back as the `ok` value.
    let echo = subject(r#"read l; echo '{"protocol":1}'; while read l; do echo "{\"ok\":$l}"; done"#);
    #[derive(serde::Serialize)]
    struct P {
        steps: u32,
    }
    let got: serde_json::Value =
        call(&echo, "Binomial", &P { steps: 7 }, "price", vec![("o", wire(&"x"))]).value("echo");
    assert_eq!(got, serde_json::json!({"component":"Binomial","params":{"steps":7},"op":"price","args":{"o":"x"}}));
}

fn fails_with(s: Subject, expect: &str) {
    let v = check("e", &Config::gate("t", "e", "rust"), |case| {
        let x = case.input("x", &Int::new(0, 3))?;
        let r: i64 = call(&s, "C", &(), "f", vec![("x", wire(&x))]).value("C.f");
        ensure(r >= 0, || "negative".into())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = &v.counterexample.as_ref().unwrap().message;
    assert!(m.contains(expect), "{m}");
}

#[test]
fn a_panic_reply_fails_the_check_with_its_message() {
    fails_with(
        subject(answering!(r#"{"panic":"ZeroDivisionError: division by zero (p.py:3)"}"#)),
        "raised in the subject: ZeroDivisionError",
    );
}

#[test]
fn broken_subjects_fail_the_check_and_say_why() {
    fails_with(subject(answering!("not json")), "isn't JSON");
    fails_with(subject(answering!(r#"{"maybe":1}"#)), "none of `ok`, `err`, `panic`");
    fails_with(subject(answering!(r#"{"ok":"three"}"#)), "doesn't decode");
    fails_with(subject(answering!(r#"{"err":"Nope"}"#)), "can't fail");
    fails_with(subject("read l; echo '{\"protocol\":1}'; exit 0"), "exited without replying");
    fails_with(subject("read l; echo '{\"protocol\":2}'"), "handshake");
}

#[test]
fn reply_kinds_are_distinct() {
    assert!(matches!(
        call(&subject(answering!(r#"{"ok":null}"#)), "C", &(), "f", vec![]),
        Reply::Ok(serde_json::Value::Null)
    ));
}
