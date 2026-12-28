//! Semantic tokens: what colour each name gets, by what it resolves to.

use assay_ide::semantic::{semantic_tokens, MODIFIERS, TYPES};
use assay_ide::Analysis;
use std::path::PathBuf;

const PRICING: &str = include_str!("../../../examples/pricing/options.assay");
const SHOP: &str = include_str!("../../../examples/shop/checkout.assay");

/// `(text, type, modifiers)` for every token, in order.
fn tokens(src: &str) -> Vec<(String, &'static str, Vec<&'static str>)> {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/x.assay"), src.to_string());
    semantic_tokens(&an, f)
        .into_iter()
        .map(|t| {
            let mods =
                MODIFIERS.iter().enumerate().filter(|(k, _)| t.modifiers & (1 << k) != 0).map(|(_, m)| *m).collect();
            (src[t.span.range()].to_string(), TYPES[t.kind as usize], mods)
        })
        .collect()
}

fn first<'a>(
    toks: &'a [(String, &'static str, Vec<&'static str>)],
    text: &str,
) -> &'a (String, &'static str, Vec<&'static str>) {
    toks.iter().find(|t| t.0 == text).unwrap_or_else(|| panic!("no token `{text}`"))
}

fn all<'a>(
    toks: &'a [(String, &'static str, Vec<&'static str>)],
    text: &str,
) -> Vec<&'a (String, &'static str, Vec<&'static str>)> {
    toks.iter().filter(|t| t.0 == text).collect()
}

#[test]
fn pricing() {
    let t = tokens(PRICING);
    assert_eq!(first(&t, "OptionSpec").1, "struct");
    assert_eq!(first(&t, "OptionSpec").2, ["declaration"]);
    assert_eq!(first(&t, "Right").1, "enum");
    assert_eq!(first(&t, "Pricer").1, "interface");
    assert_eq!(first(&t, "Binomial").1, "class");
    assert_eq!(first(&t, "Price").1, "type");
    // Fields where they're declared and where they're used.
    assert!(all(&t, "strike").iter().all(|x| x.1 == "property"), "{:?}", all(&t, "strike"));
    assert_eq!(first(&t, "strike").2, ["declaration"]);
    assert!(all(&t, "strike").iter().skip(1).all(|x| x.2.is_empty()));
    // Variants, everywhere.
    assert!(all(&t, "Call").iter().all(|x| x.1 == "enumMember"), "{:?}", all(&t, "Call"));
    // Operations: declared and called.
    assert!(all(&t, "price").iter().all(|x| x.1 == "method"), "{:?}", all(&t, "price"));
    // Binders, component parameters, std functions and built-in types.
    assert_eq!(first(&t, "o").1, "variable");
    assert_eq!(first(&t, "steps").1, "parameter");
    assert_eq!(first(&t, "exp").1, "function");
    assert_eq!(first(&t, "exp").2, ["defaultLibrary"]);
    assert_eq!(first(&t, "f64").1, "type");
    assert_eq!(first(&t, "f64").2, ["defaultLibrary"]);
    // Keywords are left to the grammar.
    assert!(!t.iter().any(|x| x.0 == "laws" || x.0 == "component"));
}

#[test]
fn shop_stores_and_effects() {
    let t = tokens(SHOP);
    let db = first(&t, "db");
    assert_eq!((db.1, db.2.as_slice()), ("variable", &["declaration", "readonly"][..]), "{db:?}");
    // Tables and columns of a store.
    assert!(all(&t, "orders").iter().all(|x| x.1 == "property" || x.1 == "struct"), "{:?}", all(&t, "orders"));
}

#[test]
fn every_token_is_a_name_in_order() {
    for src in [PRICING, SHOP] {
        let mut an = Analysis::new();
        let f = an.set_file(PathBuf::from("/t/x.assay"), src.to_string());
        let toks = semantic_tokens(&an, f);
        assert!(toks.windows(2).all(|w| w[0].span.end <= w[1].span.start), "in order, not overlapping");
        assert!(toks.iter().all(|t| src[t.span.range()].chars().all(|c| c.is_alphanumeric() || c == '_')));
    }
}
