//! Find references and rename, at marked positions (`$0`).

use assay_ide::refs::{prepare_rename, references, rename};
use assay_ide::{Analysis, FileId};
use std::path::PathBuf;

const PRICING: &str = include_str!("../../../examples/pricing/options.assay");

/// Loads files (one may contain `$0`) and returns the analysis, its files and the cursor.
fn setup(files: &[(&str, &str)]) -> (Analysis, Vec<FileId>, (usize, usize)) {
    let mut an = Analysis::new();
    let mut cursor = None;
    let mut ids = Vec::new();
    for (k, (name, text)) in files.iter().enumerate() {
        if let Some(off) = text.find("$0") {
            cursor = Some((k, off));
        }
        ids.push(an.set_file(PathBuf::from(format!("/t/{name}")), text.replace("$0", "")));
    }
    let (k, off) = cursor.expect("cursor marker");
    (an, ids, (k, off))
}

/// The text at each reference, with its file's name and line (1-based).
fn refs(files: &[(&str, &str)]) -> Vec<String> {
    let (an, ids, (k, off)) = setup(files);
    references(&an, ids[k], off)
        .into_iter()
        .map(|(f, s)| {
            let fd = an.file(f);
            let line = fd.text[..s.start as usize].matches('\n').count() + 1;
            format!("{}:{line}:{}", fd.path.file_name().unwrap().to_string_lossy(), &fd.text[s.range()])
        })
        .collect()
}

fn renamed(files: &[(&str, &str)], new_name: &str) -> Result<Vec<String>, String> {
    let (an, ids, (k, off)) = setup(files);
    let edits = rename(&an, ids[k], off, new_name)?;
    Ok(ids
        .iter()
        .map(|f| {
            let mut text = an.file(*f).text.clone();
            let mut spans = edits.get(f).cloned().unwrap_or_default();
            spans.sort_by_key(|s| std::cmp::Reverse(s.start));
            for s in spans {
                text.replace_range(s.range(), new_name);
            }
            text
        })
        .collect())
}

#[test]
fn a_component_from_its_declaration_and_from_a_use() {
    let at_decl = refs(&[("p.assay", &PRICING.replace("component MonteCarlo {", "component $0MonteCarlo {"))]);
    let at_use = refs(&[("p.assay", &PRICING.replace("except { MonteCarlo }", "except { Monte$0Carlo }"))]);
    assert_eq!(at_decl, at_use);
    // Declaration, `except { MonteCarlo }`, and `formula MonteCarlo.price`.
    assert_eq!(at_decl.len(), 3, "{at_decl:?}");
    assert!(at_decl[0].ends_with(":MonteCarlo"));
}

#[test]
fn record_fields_and_variants() {
    let strike = refs(&[(
        "p.assay",
        &PRICING.replace("record OptionSpec { right: Right, strike", "record OptionSpec { right: Right, $0strike"),
    )]);
    // The field, then each `o.strike` in the laws.
    assert!(strike.len() >= 4, "{strike:?}");
    assert!(strike.iter().all(|r| r.ends_with(":strike")));

    let call = refs(&[("p.assay", &PRICING.replace("enum Right { Call, Put }", "enum Right { $0Call, Put }"))]);
    // `given o.right = Call` and the `OptionSpec(Call, …)` literals use it.
    assert!(call.len() >= 4, "{call:?}");
    let put = refs(&[("p.assay", &PRICING.replace("enum Right { Call, Put }", "enum Right { Call, $0Put }"))]);
    assert!(put.len() < call.len());
}

#[test]
fn a_binder_stays_in_its_block() {
    // `o` in the `expired` block is a different `o` from the first block's.
    let src = PRICING.replace(
        "laws for p: Pricer, o: OptionSpec, m: Market given o.expiry = 0 {",
        "laws for p: Pricer, $0o: OptionSpec, m: Market given o.expiry = 0 {",
    );
    let o = refs(&[("p.assay", &src)]);
    // The binder, `given o.expiry`, and `p.price(o, m)`.
    assert_eq!(o.len(), 3, "{o:?}");
}

#[test]
fn across_files_through_use() {
    let a = "package shop::types\n\nrecord Money { cents: i64 }\n";
    let b = "package shop::orders\n\nuse shop::types::Money\n\nrecord Order { total: $0Money }\n\ninterface Orders {\n    fn pay(o: Order) -> Money\n    effects none\n}\n";
    let r = refs(&[("types.assay", a), ("orders.assay", b)]);
    assert_eq!(r, ["types.assay:3:Money", "orders.assay:3:Money", "orders.assay:5:Money", "orders.assay:8:Money"]);

    let out = renamed(&[("types.assay", a), ("orders.assay", b)], "Amount").unwrap();
    assert!(out[0].contains("record Amount { cents: i64 }"));
    assert!(
        out[1].contains("use shop::types::Amount") && out[1].contains("total: Amount") && out[1].contains("-> Amount")
    );
    assert!(!out[1].contains("Money"));
}

#[test]
fn rename_keeps_the_spec_clean() {
    let src = PRICING.replace("record Market {", "record $0Market {");
    let out = renamed(&[("p.assay", &src)], "Quote").unwrap();
    assert!(!out[0].contains("Market"), "every use renamed");
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/p.assay"), out[0].clone());
    let errors: Vec<_> = assay_check::diagnostics::diagnostics(&an, f)
        .into_iter()
        .filter(|d| d.severity == assay_check::diagnostics::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn refusals() {
    let src = PRICING.replace("record Market {", "record $0Market {");
    // Not a name.
    assert!(renamed(&[("p.assay", &src)], "component").unwrap_err().contains("isn't a name"));
    assert!(renamed(&[("p.assay", &src)], "9lives").unwrap_err().contains("isn't a name"));
    assert!(renamed(&[("p.assay", &src)], "a b").unwrap_err().contains("isn't a name"));
    // A clash: another item already has the name.
    let err = renamed(&[("p.assay", &src)], "Greeks").unwrap_err();
    assert!(err.contains("would leave an error"), "{err}");

    // Keywords and std names aren't declared in the spec.
    let (an, ids, (_, off)) =
        setup(&[("p.assay", &PRICING.replace("tol rel(1e-9), abs(1e-12) {", "tol $0rel(1e-9), abs(1e-12) {"))]);
    assert!(prepare_rename(&an, ids[0], off).is_err());
    let (an, ids, (_, off)) = setup(&[("p.assay", &PRICING.replace("type Price = f64", "type Price = $0f64"))]);
    assert!(prepare_rename(&an, ids[0], off).is_err());
    assert!(references(&an, ids[0], off).is_empty());
}

#[test]
fn operations_and_params() {
    let price = refs(&[("p.assay", &PRICING.replace("fn price(option", "fn $0price(option"))]);
    // `p.price(o, m)` and friends in the laws, `BlackScholes.price` in `delta`, `vega` and
    // the references, and `formula X.price`.
    assert!(price.len() >= 10, "{price:?}");
    assert!(price.iter().all(|r| r.ends_with(":price")));

    let steps = refs(&[("p.assay", &PRICING.replace("param steps: u32", "param $0steps: u32"))]);
    // `at: { steps: 2000 }` and `converges(steps, …)`.
    assert!(steps.len() >= 3, "{steps:?}");
}
