//! The documented vocabulary: keywords and std names (reference §14).

use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize, Debug, Default)]
pub struct Vocab {
    #[serde(default)]
    pub keyword: Vec<Keyword>,
    #[serde(default, rename = "type")]
    pub types: Vec<Entry>,
    #[serde(default)]
    pub attribute: Vec<Attribute>,
    #[serde(default)]
    pub effect: Vec<Entry>,
    #[serde(default)]
    pub scope: Vec<Entry>,
    #[serde(default)]
    pub std: Vec<Entry>,
    #[serde(default)]
    pub sketch_entry: Vec<Entry>,
    #[serde(default)]
    pub store_kind: Vec<Entry>,
    #[serde(default)]
    pub bind_lang: Vec<BindLang>,
}

#[derive(Deserialize, Debug)]
pub struct Keyword {
    pub word: String,
    #[serde(default)]
    pub group: String,
    pub role: Option<String>,
    pub summary: String,
    pub example: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct Entry {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    pub signature: Option<String>,
    pub returns: Option<String>,
    pub summary: String,
    pub example: Option<String>,
    #[serde(default)]
    pub generic: u8,
}

#[derive(Deserialize, Debug)]
pub struct Attribute {
    pub name: String,
    #[serde(default)]
    pub on: Vec<String>,
    pub signature: Option<String>,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub named: Vec<String>,
    pub summary: String,
    pub example: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct BindLang {
    pub name: String,
    pub kinds: Vec<BindKind>,
    pub summary: String,
}

impl BindLang {
    pub fn kind(&self, name: &str) -> Option<&BindKind> {
        self.kinds.iter().find(|k| k.name == name)
    }
}

/// An entry kind of a binding language (`trait`, `function`, …).
#[derive(Deserialize, Debug)]
pub struct BindKind {
    pub name: String,
    /// What an entry of this kind may name: item keywords, `fn` (a sketch's function), and
    /// `components` (one entry for every component, by a pattern).
    pub fits: Vec<String>,
    /// `path`, `pattern` or `none`.
    pub arg: String,
    pub summary: String,
}

pub fn vocab() -> &'static Vocab {
    static V: OnceLock<Vocab> = OnceLock::new();
    V.get_or_init(|| toml::from_str(include_str!("../data/vocabulary.toml")).expect("vocabulary.toml is valid"))
}

impl Vocab {
    /// The general entry for a keyword (the one without a role).
    pub fn keyword(&self, word: &str) -> Option<&Keyword> {
        self.keyword.iter().find(|k| k.word == word && k.role.is_none())
    }
    pub fn keyword_role(&self, word: &str, role: &str) -> Option<&Keyword> {
        self.keyword.iter().find(|k| k.word == word && k.role.as_deref() == Some(role))
    }
    pub fn roles(&self, word: &str) -> Vec<&Keyword> {
        self.keyword.iter().filter(|k| k.word == word && k.role.is_some()).collect()
    }
    pub fn std(&self, name: &str) -> Option<&Entry> {
        self.std.iter().find(|e| e.name == name)
    }
    pub fn builtin_type(&self, name: &str) -> Option<&Entry> {
        self.types.iter().find(|e| e.name == name)
    }
    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attribute.iter().find(|e| e.name == name)
    }
    pub fn effect(&self, name: &str) -> Option<&Entry> {
        self.effect.iter().find(|e| e.name == name)
    }
    pub fn scope(&self, name: &str) -> Option<&Entry> {
        self.scope.iter().find(|e| e.name == name)
    }
}

/// The first sentence of a summary (up to and including the first `. `).
pub fn first_sentence(s: &str) -> &str {
    match s.find(". ") {
        Some(i) => &s[..=i],
        None => s,
    }
}

fn section(md: &mut String, example: Option<&str>, reference: Option<&str>) {
    if let Some(ex) = example {
        md.push_str("\n\n```assay\n");
        md.push_str(ex);
        md.push_str("\n```");
    }
    if let Some(r) = reference {
        md.push_str(&format!("\n\nReference {r}"));
    }
}

/// Hover text for a keyword, for one role if the parser recorded it.
pub fn keyword_markdown(word: &str, role: Option<&str>) -> Option<String> {
    let v = vocab();
    let general = v.keyword(word)?;
    let group = match general.group.as_str() {
        "declaration" => "declaration keyword",
        "member" => "member keyword",
        _ => "clause keyword",
    };
    let specific = role.and_then(|r| v.keyword_role(word, r));
    let mut md = match (specific, role) {
        (Some(k), Some(r)) => {
            let mut s = format!("**`{word}`** — {group}, here: *{}*\n\n{}", r.replace('_', " "), k.summary);
            section(&mut s, k.example.as_deref(), k.reference.as_deref());
            s
        }
        _ => {
            let mut s = format!("**`{word}`** — {group}\n\n{}", general.summary);
            section(&mut s, general.example.as_deref(), general.reference.as_deref());
            s
        }
    };
    if specific.is_some() {
        let others: Vec<String> = v
            .roles(word)
            .iter()
            .filter(|k| k.role.as_deref() != role)
            .map(|k| format!("*{}*", k.role.as_deref().unwrap_or("")))
            .collect();
        if !others.is_empty() {
            md.push_str(&format!("\n\nOther roles of `{word}`: {}", others.join(", ")));
        }
    }
    Some(md)
}

pub fn entry_markdown(e: &Entry, what: &str) -> String {
    let head = e.signature.clone().unwrap_or_else(|| e.name.clone());
    let mut s = format!("```assay\n{head}\n```\n*{what}*");
    if let Some(r) = &e.returns {
        s.push_str(&format!(" → `{r}`"));
    }
    s.push_str("\n\n");
    s.push_str(&e.summary);
    section(&mut s, e.example.as_deref(), None);
    s
}

pub fn attribute_markdown(a: &Attribute) -> String {
    let head = a.signature.clone().unwrap_or_else(|| format!("@{}", a.name));
    let mut s = format!("```assay\n{head}\n```\n*attribute on {}*\n\n{}", a.on.join(", "), a.summary);
    section(&mut s, a.example.as_deref(), a.reference.as_deref());
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_keyword_is_documented() {
        for k in assay_syntax::Kw::ALL {
            assert!(vocab().keyword(k.as_str()).is_some(), "no docs for `{}`", k.as_str());
        }
    }

    #[test]
    fn every_parser_role_is_documented() {
        let roles = [
            ("for", "laws"),
            ("for", "quantifier"),
            ("for", "machine"),
            ("in", "binder"),
            ("in", "quantifier"),
            ("in", "member"),
            ("is", "given"),
            ("where", "condition"),
            ("where", "filter"),
            ("where", "entry"),
            ("except", "binder"),
            ("except", "entry"),
        ];
        for (w, r) in roles {
            assert!(vocab().keyword_role(w, r).is_some(), "no docs for `{w}` as {r}");
        }
    }
}
