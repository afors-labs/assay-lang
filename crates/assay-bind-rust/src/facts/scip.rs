//! Reading a SCIP index (<https://github.com/sourcegraph/scip>), as `rust-analyzer scip` writes
//! it: only the fields the facts need, decoded from the protobuf wire format directly.

/// Where something starts and ends: 0-based lines, and columns in UTF-8 bytes.
pub type Range = ((u32, u32), (u32, u32));

/// A source file of the index.
#[derive(Debug, Default)]
pub struct Document {
    /// Relative to the indexed folder.
    pub path: String,
    pub occurrences: Vec<Occurrence>,
    pub symbols: Vec<SymbolInfo>,
}

/// A symbol's definition or a reference to it.
#[derive(Debug, Default)]
pub struct Occurrence {
    /// 0-based line and column (UTF-8 bytes) where it starts, and where it ends.
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub symbol: String,
    /// Whether this is where the symbol is defined.
    pub definition: bool,
    /// For a definition, the whole of what it defines (a function's signature and body).
    pub enclosing: Option<Range>,
}

#[derive(Debug, Default)]
pub struct SymbolInfo {
    pub symbol: String,
    pub kind: u64,
    /// What a hover would show: `let mut s: MutexGuard<'_, …>`, `pub trait Pricer`.
    pub signature: String,
}

/// SCIP's `SymbolInformation.Kind` for a trait.
pub const KIND_TRAIT: u64 = 53;

pub fn decode(bytes: &[u8]) -> Result<Vec<Document>, String> {
    let mut docs = Vec::new();
    for f in fields(bytes)? {
        if let (2, Value::Bytes(b)) = f {
            docs.push(document(b)?);
        }
    }
    without_targets(&mut docs)?;
    Ok(docs)
}

/// Puts every symbol in one form. Since Rust 1.101, rust-analyzer starts a symbol's path with
/// its target (`lib/thread/…`, `bin/tool/main().`); before, it didn't, and named the root module
/// `crate/`. The facts use the older form. An index in neither form is an error: its calls would
/// match no rule, and broken rules would seem to hold.
fn without_targets(docs: &mut [Document]) -> Result<(), String> {
    fn symbols(docs: &mut [Document]) -> impl Iterator<Item = &mut String> {
        docs.iter_mut().flat_map(|d| {
            d.occurrences.iter_mut().map(|o| &mut o.symbol).chain(d.symbols.iter_mut().map(|s| &mut s.symbol))
        })
    }
    if symbols(docs).any(|s| path_start(s).is_some_and(|i| &s[i..] == "crate/")) {
        return Ok(());
    }
    for s in symbols(docs) {
        let Some(i) = path_start(s) else { continue };
        let path = &s[i..];
        let rest = ["lib/", "proc-macro/", "custom-build/"].iter().find_map(|t| path.strip_prefix(t)).or_else(|| {
            let named = ["bin/", "test/", "example/", "bench/"].iter().find_map(|t| path.strip_prefix(t))?;
            named.split_once('/').map(|(_, rest)| rest)
        });
        let Some(rest) = rest else {
            return Err(format!("this version of rust-analyzer names symbols in a way Assay doesn't know: `{path}`"));
        };
        let rest = if rest.is_empty() { "crate/" } else { rest };
        *s = format!("{}{rest}", &s[..i]);
    }
    Ok(())
}

/// Where the path starts in a global symbol: `rust-analyzer cargo <package> <version> <path>`.
fn path_start(s: &str) -> Option<usize> {
    s.starts_with("rust-analyzer ").then(|| s.match_indices(' ').nth(3).map(|(i, _)| i + 1)).flatten()
}

fn document(b: &[u8]) -> Result<Document, String> {
    let mut d = Document::default();
    for f in fields(b)? {
        match f {
            (1, Value::Bytes(p)) => d.path = String::from_utf8_lossy(p).into_owned(),
            (2, Value::Bytes(o)) => d.occurrences.push(occurrence(o)?),
            (3, Value::Bytes(s)) => d.symbols.push(symbol(s)?),
            _ => {}
        }
    }
    Ok(d)
}

fn range(b: &[u8]) -> Result<Range, String> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (x, n) = varint(b, i)?;
        v.push(x as u32);
        i = n;
    }
    match v.as_slice() {
        [l, c, e] => Ok(((*l, *c), (*l, *e))),
        [l, c, el, ec] => Ok(((*l, *c), (*el, *ec))),
        _ => Err(format!("a SCIP range of {} numbers", v.len())),
    }
}

fn occurrence(b: &[u8]) -> Result<Occurrence, String> {
    let mut o = Occurrence::default();
    for f in fields(b)? {
        match f {
            (1, Value::Bytes(r)) => (o.start, o.end) = range(r)?,
            (2, Value::Bytes(s)) => o.symbol = String::from_utf8_lossy(s).into_owned(),
            (3, Value::Int(roles)) => o.definition = roles & 1 == 1,
            (7, Value::Bytes(r)) => o.enclosing = Some(range(r)?),
            _ => {}
        }
    }
    Ok(o)
}

fn symbol(b: &[u8]) -> Result<SymbolInfo, String> {
    let mut s = SymbolInfo::default();
    for f in fields(b)? {
        match f {
            (1, Value::Bytes(x)) => s.symbol = String::from_utf8_lossy(x).into_owned(),
            (5, Value::Int(k)) => s.kind = k,
            // `signature_documentation` is a Document whose `text` (5) is the signature.
            (7, Value::Bytes(doc)) => {
                for g in fields(doc)? {
                    if let (5, Value::Bytes(t)) = g {
                        s.signature = String::from_utf8_lossy(t).into_owned();
                    }
                }
            }
            _ => {}
        }
    }
    Ok(s)
}

enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

fn fields(b: &[u8]) -> Result<Vec<(u64, Value<'_>)>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (key, n) = varint(b, i)?;
        i = n;
        let v = match key & 7 {
            0 => {
                let (x, n) = varint(b, i)?;
                i = n;
                Value::Int(x)
            }
            1 => {
                i += 8;
                Value::Int(0)
            }
            2 => {
                let (len, n) = varint(b, i)?;
                let end = n + len as usize;
                if end > b.len() {
                    return Err("a truncated SCIP index".into());
                }
                i = end;
                Value::Bytes(&b[n..end])
            }
            5 => {
                i += 4;
                Value::Int(0)
            }
            t => return Err(format!("a SCIP field of wire type {t}")),
        };
        out.push((key >> 3, v));
    }
    Ok(out)
}

fn varint(b: &[u8], mut i: usize) -> Result<(u64, usize), String> {
    let (mut x, mut shift) = (0u64, 0);
    loop {
        let Some(&byte) = b.get(i) else { return Err("a truncated SCIP index".into()) };
        i += 1;
        x |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok((x, i));
        }
        shift += 7;
        if shift > 63 {
            return Err("a malformed SCIP index".into());
        }
    }
}

/// One descriptor of a symbol: `sync/` (a namespace), `Mutex#` (a type), `lock().` (a method).
#[derive(Debug, Clone, PartialEq)]
pub enum Desc {
    Namespace(String),
    Type(String),
    Term(String),
    Method(String),
    TypeParam(String),
    Param(String),
    Macro(String),
}

/// A global symbol: `rust-analyzer cargo <package> <version> <descriptors>`.
#[derive(Debug, Clone)]
pub struct Symbol {
    pub package: String,
    pub descs: Vec<Desc>,
}

/// Parse a symbol; `None` for a local one (`local 12`).
pub fn parse_symbol(s: &str) -> Option<Symbol> {
    let mut parts = s.splitn(5, ' ');
    let (scheme, _manager, package, _version, rest) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if scheme == "local" {
        return None;
    }
    let mut descs = Vec::new();
    let b: Vec<char> = rest.chars().collect();
    let mut i = 0;
    let name = |i: &mut usize| -> String {
        let mut n = String::new();
        if b.get(*i) == Some(&'`') {
            *i += 1;
            while *i < b.len() {
                if b[*i] == '`' {
                    if b.get(*i + 1) == Some(&'`') {
                        n.push('`');
                        *i += 2;
                        continue;
                    }
                    *i += 1;
                    break;
                }
                n.push(b[*i]);
                *i += 1;
            }
        } else {
            while *i < b.len() && (b[*i].is_alphanumeric() || matches!(b[*i], '_' | '+' | '-' | '$')) {
                n.push(b[*i]);
                *i += 1;
            }
        }
        n
    };
    while i < b.len() {
        match b[i] {
            '[' | '(' => {
                let close = if b[i] == '[' { ']' } else { ')' };
                let open = b[i];
                i += 1;
                let n = name(&mut i);
                if b.get(i) == Some(&close) {
                    i += 1;
                }
                descs.push(if open == '[' { Desc::TypeParam(n) } else { Desc::Param(n) });
            }
            _ => {
                let n = name(&mut i);
                match b.get(i) {
                    Some('/') => {
                        descs.push(Desc::Namespace(n));
                        i += 1;
                    }
                    Some('#') => {
                        descs.push(Desc::Type(n));
                        i += 1;
                    }
                    Some('.') => {
                        descs.push(Desc::Term(n));
                        i += 1;
                    }
                    Some('!') => {
                        descs.push(Desc::Macro(n));
                        i += 1;
                    }
                    Some('(') => {
                        // `name(disambiguator).`
                        while i < b.len() && b[i] != ')' {
                            i += 1;
                        }
                        i += 1;
                        if b.get(i) == Some(&'.') {
                            i += 1;
                        }
                        descs.push(Desc::Method(n));
                    }
                    Some(':') => {
                        // `name:` a meta descriptor; nothing the facts need.
                        i += 1;
                    }
                    _ => return Some(Symbol { package: package.replace('-', "_"), descs }),
                }
            }
        }
    }
    Some(Symbol { package: package.replace('-', "_"), descs })
}

/// A type as a person writes it, without its generics: `Mutex<T>` is `Mutex`.
pub fn bare(t: &str) -> String {
    let t = t.trim_start_matches('&').trim_start_matches("mut ").trim_start_matches("dyn ");
    t.split(['<', ' ']).next().unwrap_or(t).to_string()
}

impl Symbol {
    /// For a method in an `impl` block, the type and the trait (`impl#[Mutex<T>][Trait]`); for
    /// one in a trait or type, that.
    pub fn owner(&self) -> (Option<String>, Option<String>) {
        let mut owner = None;
        let mut implements = None;
        let mut after_impl = 0;
        for d in &self.descs {
            match d {
                Desc::Type(n) if n == "impl" => after_impl = 1,
                Desc::TypeParam(n) if after_impl == 1 => {
                    owner = Some(bare(n));
                    after_impl = 2;
                }
                Desc::TypeParam(n) if after_impl == 2 => {
                    implements = Some(bare(n));
                    after_impl = 3;
                }
                Desc::Type(n) => {
                    owner = Some(n.clone());
                    after_impl = 0;
                }
                _ => {}
            }
        }
        (owner, implements)
    }

    pub fn module(&self) -> String {
        self.descs
            .iter()
            .map_while(|d| match d {
                Desc::Namespace(n) => Some(n.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("::")
    }

    pub fn is_function(&self) -> bool {
        matches!(self.descs.last(), Some(Desc::Method(_)))
    }

    /// The last descriptor's name.
    pub fn name(&self) -> &str {
        match self.descs.last() {
            Some(
                Desc::Namespace(n)
                | Desc::Type(n)
                | Desc::Term(n)
                | Desc::Method(n)
                | Desc::TypeParam(n)
                | Desc::Param(n)
                | Desc::Macro(n),
            ) => n,
            None => "",
        }
    }

    /// The path a person would write: `std::thread::sleep`, `std::sync::poison::mutex::Mutex::lock`.
    pub fn path(&self) -> String {
        let mut parts = vec![self.package.clone()];
        let mut after_impl = 0;
        for d in &self.descs {
            match d {
                Desc::Type(n) if n == "impl" => after_impl = 1,
                Desc::TypeParam(n) if after_impl == 1 => {
                    parts.push(bare(n));
                    after_impl = 2;
                }
                Desc::TypeParam(_) | Desc::Param(_) => {}
                Desc::Namespace(n) | Desc::Type(n) | Desc::Term(n) | Desc::Method(n) | Desc::Macro(n) => {
                    parts.push(n.clone())
                }
            }
        }
        parts.join("::")
    }

    /// How a report names it: `Mutex::lock` for a method; for a function, its crate, first
    /// module and name, `std::thread::sleep`, as the public API has it (the modules in between
    /// are often private: `std::thread::functions::sleep`).
    pub fn shown(&self) -> String {
        let name = self.name().to_string();
        match self.owner().0 {
            Some(o) if self.is_function() => format!("{o}::{name}"),
            _ if self.is_function() => match self.descs.first() {
                Some(Desc::Namespace(m)) => format!("{}::{m}::{name}", self.package),
                _ => format!("{}::{name}", self.package),
            },
            _ => self.path(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_read_as_paths() {
        let s = parse_symbol("rust-analyzer cargo std https://github.com/rust-lang/rust/library/std sync/poison/mutex/impl#[`Mutex<T>`]lock().").unwrap();
        assert_eq!(s.path(), "std::sync::poison::mutex::Mutex::lock");
        assert_eq!(s.shown(), "Mutex::lock");
        assert_eq!(s.owner(), (Some("Mutex".into()), None));
        let s =
            parse_symbol("rust-analyzer cargo concurrency 0.1.0 impl#[ShardedInventory][Inventory]reserve().").unwrap();
        assert_eq!(s.owner(), (Some("ShardedInventory".into()), Some("Inventory".into())));
        assert_eq!(s.module(), "");
        let s = parse_symbol(
            "rust-analyzer cargo std https://github.com/rust-lang/rust/library/std thread/functions/sleep().",
        )
        .unwrap();
        assert_eq!(s.path(), "std::thread::functions::sleep");
        assert_eq!(s.shown(), "std::thread::sleep");
        let s = parse_symbol("rust-analyzer cargo alloc https://github.com/rust-lang/rust/library/alloc collections/btree/map/entry/impl#[`Entry<'a, K, V, A>`]or_insert().").unwrap();
        assert_eq!(s.shown(), "Entry::or_insert");
        let s = parse_symbol("rust-analyzer cargo my-crate 0.1.0 models/Bs#").unwrap();
        assert_eq!((s.package.as_str(), s.module(), s.name()), ("my_crate", "models".to_string(), "Bs"));
        assert!(parse_symbol("local 3").is_none());
    }
    fn index(symbols: &[&str]) -> Vec<Document> {
        let occurrences =
            symbols.iter().map(|s| Occurrence { symbol: s.to_string(), ..Occurrence::default() }).collect();
        vec![Document { occurrences, ..Document::default() }]
    }

    fn read(symbols: &[&str]) -> Result<Vec<String>, String> {
        let mut docs = index(symbols);
        without_targets(&mut docs)?;
        Ok(docs.remove(0).occurrences.into_iter().map(|o| o.symbol).collect())
    }

    #[test]
    fn both_forms_of_symbol_read_the_same() {
        let std = "rust-analyzer cargo std https://github.com/rust-lang/rust/library/std ";
        // Rust 1.101 and later: the target comes first. A module may itself be called `lib`.
        let new = [
            "rust-analyzer cargo fx 0.1.0 lib/".to_string(),
            "rust-analyzer cargo fx 0.1.0 lib/lib/inner().".to_string(),
            "rust-analyzer cargo fx 0.1.0 bin/my-tool/k/w().".to_string(),
            "rust-analyzer cargo fx 0.1.0 custom-build/main().".to_string(),
            format!("{std}lib/thread/functions/sleep()."),
            "local 3".to_string(),
        ];
        let old = [
            "rust-analyzer cargo fx 0.1.0 crate/".to_string(),
            "rust-analyzer cargo fx 0.1.0 lib/inner().".to_string(),
            "rust-analyzer cargo fx 0.1.0 k/w().".to_string(),
            "rust-analyzer cargo fx 0.1.0 main().".to_string(),
            format!("{std}thread/functions/sleep()."),
            "local 3".to_string(),
        ];
        let refs = |v: &[String]| read(&v.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(refs(&new).unwrap(), old);
        assert_eq!(refs(&old).unwrap(), old, "the older form is left alone");
    }

    #[test]
    fn an_unknown_form_of_symbol_is_an_error() {
        let e = read(&["rust-analyzer cargo fx 0.1.0 root/", "rust-analyzer cargo fx 0.1.0 root/a()."]).unwrap_err();
        assert!(e.contains("rust-analyzer") && e.contains("root/"), "{e}");
    }
}
