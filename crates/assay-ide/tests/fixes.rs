//! Quick fixes: each diagnostic's fix, applied, clears it.

use assay_check::diagnostics::{diagnostics, Diagnostic};
use assay_ide::Analysis;
use std::path::PathBuf;

const HEAD: &str = "package t\n\nunit CCY\ntype Money = f64 @unit(CCY)\nrecord Market { spot: Money, rate: f64 }\nenum Right { Call, Put }\n";

fn diags(text: &str) -> Vec<Diagnostic> {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/a.assay"), text.to_string());
    diagnostics(&an, f)
}

/// Applies the fix titled `title` and returns the new text, checking that the diagnostic it
/// fixes is gone and nothing new is wrong.
fn apply(body: &str, title: &str) -> String {
    let text = format!("{HEAD}{body}");
    let before = diags(&text);
    let (d, fix) =
        before.iter().find_map(|d| d.fixes.iter().find(|f| f.title == title).map(|f| (d, f))).unwrap_or_else(|| {
            panic!("no fix `{title}` in {:#?}", before.iter().map(|d| (&d.message, &d.fixes)).collect::<Vec<_>>())
        });
    let mut edits = fix.edits.clone();
    edits.sort_by_key(|(s, _)| std::cmp::Reverse(s.start));
    let mut out = text.clone();
    for (s, t) in edits {
        out.replace_range(s.range(), &t);
    }
    let after = diags(&out);
    assert!(!after.iter().any(|a| a.code == d.code && a.message == d.message), "still there: {}\n{out}", d.message);
    let errors =
        |ds: &[Diagnostic]| ds.iter().filter(|d| d.severity == assay_check::diagnostics::Severity::Error).count();
    assert!(errors(&after) < errors(&before) || d.severity != assay_check::diagnostics::Severity::Error, "{out}");
    out[HEAD.len()..].to_string()
}

#[test]
fn misspelt_type() {
    assert_eq!(apply("record A { m: Mony }\n", "Change to `Money`"), "record A { m: Money }\n");
    assert!(diags(&format!("{HEAD}record A {{ m: Mony }}\n"))
        .iter()
        .any(|d| d.message.ends_with("did you mean `Money`?")));
}

#[test]
fn undeclared_type() {
    assert_eq!(apply("record A { w: Widget }\n", "Declare `type Widget`"), "record A { w: Widget }\n\ntype Widget\n");
    // No newline at the end: still a line of its own.
    assert_eq!(apply("record A { w: Widget }", "Declare `type Widget`"), "record A { w: Widget }\n\ntype Widget\n");
}

#[test]
fn undeclared_unit() {
    assert_eq!(apply("type Q = f64 @unit(EUR)\n", "Declare `unit EUR`"), "type Q = f64 @unit(EUR)\n\nunit EUR\n");
}

#[test]
fn misspelt_attribute() {
    assert_eq!(apply("type Q = u32 @rnage(1..)\n", "Change to `range`"), "type Q = u32 @range(1..)\n");
}

#[test]
fn misspelt_member_and_name() {
    let laws = "laws for m: Market {\n    pos: m.sopt > 0.0\n}\n";
    assert_eq!(apply(laws, "Change to `spot`"), "laws for m: Market {\n    pos: m.spot > 0.0\n}\n");
    let laws = "laws for market: Market {\n    pos: markt.spot > 0.0\n}\n";
    assert_eq!(apply(laws, "Change to `market`"), "laws for market: Market {\n    pos: market.spot > 0.0\n}\n");
}

#[test]
fn misspelt_record_field() {
    let laws = "laws for m: Market {\n    same: (m with { rtae: 0.0 }).spot == m.spot\n}\n";
    assert!(apply(laws, "Change to `rate`").contains("m with { rate: 0.0 }"));
}

#[test]
fn misspelt_effect() {
    let iface = "interface I {\n    fn f()\n    effects nett\n}\n";
    assert_eq!(apply(iface, "Change to `net`"), "interface I {\n    fn f()\n    effects net\n}\n");
}

#[test]
fn far_names_get_no_suggestion() {
    let d = diags(&format!("{HEAD}record A {{ w: Zebra }}\n"));
    let n = d.iter().find(|d| d.code == "N001").expect("N001");
    assert!(!n.message.contains("did you mean"));
    assert_eq!(n.fixes.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Declare `type Zebra`"]);
}

#[test]
fn semicolon() {
    assert_eq!(apply("record A { x: f64 };\n", "Remove the `;`"), "record A { x: f64 }\n");
}

#[test]
fn old_entry_form() {
    let laws = "laws for m: Market {\n    pos given m.rate = 0.0: m.spot > 0.0\n}\n";
    assert_eq!(
        apply(laws, "Rewrite as `pos: m.spot > 0.0 given m.rate = 0.0`"),
        "laws for m: Market {\n    pos: m.spot > 0.0 given m.rate = 0.0\n}\n"
    );
}
