//! `assay draft --from-code`: a first spec for an existing Rust crate (reference §13). It reads
//! the crate's own source for what is public (structs, enums, traits, free functions, modules)
//! and the facts of [`crate::facts`] for what each function does directly, and writes it in the
//! language's own syntax, with a `bind` block, so `assay conform` passes on the untouched draft.
//!
//! A draft claims nothing: no `rules`, no laws, no `effects` lines. What the code does is a
//! comment, for the author to promote. What the spec language can't say is left as a comment
//! too, and the item it belongs to is written so that it still conforms:
//!
//! - a struct with named public fields is a `record` (open, `..`, when the code has more fields
//!   or a field can't be written); any other struct is an opaque `type`;
//! - a record or enum the code doesn't derive `Clone` and `Debug` for is an opaque `type`
//!   (the tests copy and print values);
//! - a trait is an `interface`; a method is an operation only if the tests could call it the
//!   way they do (`&self`, numbers by value, the rest by reference, the result owned);
//! - a pub module with public functions is a `component` bound with `module(…)`, its functions
//!   its operations;
//! - types from `std` the spec has no word for are opaque `type`s bound to their path.
//!
//! Generic items, and types such as `Arc<T>`, have no spelling in the spec: a comment gives
//! the Rust declaration and its bounds.

use assay_facts::Facts;
use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What the draft says about where it came from.
#[derive(Clone, Debug)]
pub struct Options {
    /// The Cargo package's name.
    pub package: String,
    /// The `bind` block's root: the crate's folder, relative to the project or the spec's folder.
    pub root: String,
    /// The commit the code was at (`3f2a9c1`, or `unknown`), for the header.
    pub commit: String,
}

/// Whether the spec language reserves the word (its lexer's own list): a Rust name that is one
/// can't be written.
fn is_keyword(name: &str) -> bool {
    assay_syntax::Kw::parse(name).is_some()
}

/// A Rust name as the spec would spell it: without the `r#` of a raw identifier.
trait Plain {
    fn plain(&self) -> String;
}

impl Plain for syn::Ident {
    fn plain(&self) -> String {
        syn::ext::IdentExt::unraw(self).to_string()
    }
}

/// Why the spec language can't write a name, if it can't: it is one of its keywords, or not ASCII
/// (its lexer reads ASCII names only).
fn unwritable(name: &str) -> Option<&'static str> {
    if is_keyword(name) {
        Some("a keyword of the spec language")
    } else if !name.is_ascii() {
        Some("not ASCII, which the spec language's names must be")
    } else {
        None
    }
}

/// Names of the spec's own types: a Rust name that is one would be read as the built-in.
const BUILTINS: &[&str] = &[
    "bool",
    "i32",
    "i64",
    "u32",
    "u64",
    "f64",
    "decimal",
    "string",
    "bytes",
    "id",
    "date",
    "timestamp",
    "duration",
    "Option",
    "Result",
    "List",
    "Set",
    "Map",
];

/// Writes the draft for the crate in `dir`. `facts` gives each function's direct effects; without
/// them the draft says nothing about effects.
pub fn draft(dir: &Path, facts: Option<&Facts>, o: &Options) -> Result<String, String> {
    if o.root.chars().any(char::is_control) {
        return Err(format!("the crate's folder name has a control character: {:?}", o.root));
    }
    // The package name goes into the draft as code: Cargo's own rule for it.
    if o.package.is_empty() || !o.package.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("the package name isn't letters, digits, `-` and `_`: {:?}", o.package));
    }
    let src = Source::read(dir)?;
    let mut d = Draft::new(&src, facts, o);
    d.plan();
    claim_free(d.write())
}

/// A draft declares and binds, and claims nothing: every caller of [`draft`] gets this check.
fn claim_free(text: String) -> Result<String, String> {
    match claims(&text) {
        Some(what) => Err(format!("internal error: the draft would claim behaviour ({what}); nothing was written")),
        None => Ok(text),
    }
}

/// What a draft must not hold: it declares and binds, and claims nothing. `Some(what)` if the
/// text has anything else (a `rules`, `laws`, `invariants` or `budgets` block, an `effects`
/// line, a store, machine, sketch…), whatever the code put in its comments.
fn claims(text: &str) -> Option<String> {
    use assay_syntax::ast::{ItemKind, Member};
    let parsed = assay_syntax::parse(text);
    if !parsed.errors.is_empty() {
        return Some("it doesn't parse".into());
    }
    for item in &parsed.file.items {
        match &item.kind {
            ItemKind::Type { .. } | ItemKind::Record { .. } | ItemKind::Enum { .. } | ItemKind::Bind { .. } => {}
            ItemKind::Iface { members, .. } => {
                if members.iter().any(|m| !matches!(m, Member::Fn(f) if f.effects.is_none())) {
                    return Some("an interface or component with more than operations".into());
                }
            }
            other => return Some(format!("a `{}` item", other.keyword())),
        }
    }
    None
}

// ------------------------------------------------------------------ reading the crate's source

/// One module of the crate: what it declares, as syn read it.
struct Module {
    path: Vec<String>,
    /// Every module on the way down from the root is `pub`.
    public: bool,
    items: Vec<syn::Item>,
}

struct Source {
    modules: Vec<Module>,
    /// Modules whose file wasn't found: each is a comment in the draft.
    notes: Vec<String>,
    /// The crate's folder, resolved: a `#[path]` file must be inside it.
    root: PathBuf,
}

impl Source {
    fn read(dir: &Path) -> Result<Source, String> {
        let lib = dir.join("src/lib.rs");
        if !lib.is_file() {
            return Err(format!("{}: no src/lib.rs (only a library crate can be drafted)", dir.display()));
        }
        let root = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut src = Source { modules: Vec::new(), notes: Vec::new(), root };
        walk(&lib, dir.join("src"), Vec::new(), true, &mut src)?;
        Ok(src)
    }
}

/// Reads one file as module `path`; `dir` is where its child modules' files are.
fn walk(file: &Path, dir: PathBuf, path: Vec<String>, public: bool, out: &mut Source) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let parsed = syn::parse_file(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    inline(parsed.items, file, dir, path, public, out)
}

fn inline(
    items: Vec<syn::Item>,
    file: &Path,
    dir: PathBuf,
    path: Vec<String>,
    public: bool,
    out: &mut Source,
) -> Result<(), String> {
    let at = out.modules.len();
    out.modules.push(Module { path: path.clone(), public, items: Vec::new() });
    let mut kept = Vec::new();
    for item in items {
        if let syn::Item::Mod(m) = &item {
            if hidden(&m.attrs) {
                continue;
            }
            let name = m.ident.plain();
            let mut child = path.clone();
            child.push(name.clone());
            let child_public = public && matches!(m.vis, syn::Visibility::Public(_));
            match &m.content {
                Some((_, inner)) => {
                    inline(inner.clone(), file, dir.join(&name), child, child_public, out)?;
                }
                None => {
                    let a = dir.join(format!("{name}.rs"));
                    let b = dir.join(&name).join("mod.rs");
                    let attr = path_attr(&m.attrs);
                    let (f, child_dir) = if let Some(p) = &attr {
                        // `#[path = "x.rs"]`: relative to this file's folder; its own children are
                        // beside it, as for a `mod.rs`.
                        let f = file.parent().unwrap_or(Path::new(".")).join(p);
                        let d = f.parent().unwrap_or(Path::new(".")).to_path_buf();
                        (f, d)
                    } else if a.is_file() {
                        (a, dir.join(&name))
                    } else if b.is_file() {
                        (b, dir.join(&name))
                    } else {
                        out.notes.push(format!("// module {}: not read (no file for `mod {name};`)", child.join("::")));
                        continue;
                    };
                    // Only a `#[path]` can name a file by anything but the module's name. The note
                    // gives the attribute's value, never the machine's own path.
                    if let Some(p) = &attr {
                        if !f.is_file() {
                            out.notes.push(format!(
                                "// module {}: not read (#[path = {}] isn't a file)",
                                child.join("::"),
                                comment(&format!("{p:?}"))
                            ));
                            continue;
                        }
                        if !f.canonicalize().is_ok_and(|c| c.starts_with(&out.root)) {
                            out.notes.push(format!(
                                "// module {}: not read (#[path = {}] is outside the crate)",
                                child.join("::"),
                                comment(&format!("{p:?}"))
                            ));
                            continue;
                        }
                    }
                    walk(&f, child_dir, child, child_public, out)?;
                }
            }
            continue;
        }
        kept.push(item);
    }
    out.modules[at].items = kept;
    Ok(())
}

/// The file `#[path = "…"]` names.
fn path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|a| match &a.meta {
        syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
            syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
            _ => None,
        },
        _ => None,
    })
}

/// `#[cfg(test)]`, `#[test]` and `#[doc(hidden)]`: not part of what a person would write down.
fn hidden(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let p = a.path();
        p.is_ident("test")
            || (p.is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
            || (p.is_ident("doc") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "hidden"))
    })
}

fn is_pub(v: &syn::Visibility) -> bool {
    matches!(v, syn::Visibility::Public(_))
}

// ------------------------------------------------------------------------ what the draft holds

/// A public item the draft writes, by what it becomes.
#[derive(Clone, Copy)]
enum Planned<'a> {
    Record(&'a syn::ItemStruct),
    Enum(&'a syn::ItemEnum),
    /// A type the spec can only name: `why` goes in the comment.
    Opaque(&'a syn::Ident, &'static str),
    Alias(&'a syn::ItemType),
    Trait(&'a syn::ItemTrait),
}

struct Entry<'a> {
    /// The module it is in.
    module: Vec<String>,
    /// The name in the Rust code.
    name: String,
    /// The name in the spec: the same unless two modules have one name.
    spec: String,
    /// Whether the crate root has it under its own name, so no `bind` entry is needed.
    at_root: bool,
    /// The path outside code names it by (from the crate root): its own, or a `pub use`'s.
    via: Vec<String>,
    plan: Planned<'a>,
    /// For a type alias or generic item the spec can't write: only a comment.
    comment_only: Option<String>,
}

/// A path the code names, found in the crate or outside it.
enum Found {
    Local(Vec<String>),
    Std(Vec<String>),
}

struct Draft<'a> {
    src: &'a Source,
    facts: Option<&'a Facts>,
    o: &'a Options,
    krate: String,
    entries: Vec<Entry<'a>>,
    /// Canonical path of every item the crate declares (public or not) to its entry, if drafted.
    by_path: HashMap<Vec<String>, usize>,
    /// Declared items by canonical path, drafted or not (so private ones aren't taken for std's).
    declared: HashSet<Vec<String>>,
    /// Types `std` has that the spec writes as opaque: spec name to the path.
    foreign: BTreeMap<String, String>,
    /// `(trait, type)` of each `impl Trait for Type` in the crate.
    impls: HashSet<(String, String)>,
    /// Each module outside code can name, to the path it names it by: its own if every module
    /// on the way is `pub`, or the shortest `pub use` of it (`pub use internal as api`).
    public_mods: HashMap<Vec<String>, Vec<String>>,
    /// Each item a `pub use` re-exports, to the shortest path it is re-exported at.
    aliases: HashMap<Vec<String>, Vec<String>>,
    /// Effects per `(module, function name)`.
    effects: HashMap<(String, String), BTreeSet<String>>,
    /// Components of modules, written after the types.
    components: Vec<Component<'a>>,
    names: HashSet<String>,
}

struct Component<'a> {
    module: Vec<String>,
    /// The path outside code names the module by.
    via: Vec<String>,
    name: String,
    fns: Vec<&'a syn::ItemFn>,
}

/// What a module's `use` lines bring into scope.
type Uses = HashMap<String, Vec<String>>;

impl<'a> Draft<'a> {
    fn new(src: &'a Source, facts: Option<&'a Facts>, o: &'a Options) -> Draft<'a> {
        let mut effects: HashMap<(String, String), BTreeSet<String>> = HashMap::new();
        for f in facts.iter().flat_map(|f| f.functions.iter()) {
            let set = effects.entry((f.module.clone(), f.name.clone())).or_default();
            for u in &f.uses {
                set.insert(u.effect.clone());
            }
        }
        Draft {
            src,
            facts,
            o,
            krate: o.package.replace('-', "_"),
            entries: Vec::new(),
            by_path: HashMap::new(),
            declared: HashSet::new(),
            foreign: BTreeMap::new(),
            impls: HashSet::new(),
            public_mods: HashMap::new(),
            aliases: HashMap::new(),
            effects,
            components: Vec::new(),
            names: HashSet::new(),
        }
    }

    // ------------------------------------------------------------------ deciding what to write

    fn plan(&mut self) {
        let src = self.src;
        // Every item the crate declares, and every `impl Trait for Type`.
        for m in &src.modules {
            for item in &m.items {
                if let Some(n) = declared_name(item) {
                    let mut p = m.path.clone();
                    p.push(n);
                    self.declared.insert(p);
                }
                if let syn::Item::Impl(i) = item {
                    if let (Some((_, t, _)), syn::Type::Path(p)) = (&i.trait_, &*i.self_ty) {
                        if let (Some(t), Some(s)) = (t.segments.last(), p.path.segments.last()) {
                            self.impls.insert((t.ident.plain(), s.ident.plain()));
                        }
                    }
                }
            }
        }
        self.find_public_paths();
        // Public items, in module and source order.
        for m in &src.modules {
            for item in &m.items {
                self.consider(m, item);
            }
        }
        // Names: the first of two with one name keeps it.
        let mut taken: HashSet<String> = HashSet::new();
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        order.sort_by_key(|&i| (self.entries[i].module.len(), i));
        for i in order {
            let via = self.public_path(&self.entries[i].module, &self.entries[i].name).unwrap_or_default();
            let e = &mut self.entries[i];
            e.via = via;
            let mut spec = e.name.clone();
            if taken.contains(&spec) || is_keyword(&spec) || BUILTINS.contains(&spec.as_str()) {
                let prefix: String = e.module.iter().map(|s| pascal(s)).collect();
                spec = format!("{prefix}{}", e.name);
            }
            while taken.contains(&spec) {
                spec.push('_');
            }
            taken.insert(spec.clone());
            e.at_root = e.module.is_empty() || e.via.len() == 1 && e.via[0] == e.name;
            e.at_root &= spec == e.name;
            e.spec = spec;
        }
        self.names = taken;
        for (i, e) in self.entries.iter().enumerate() {
            let mut p = e.module.clone();
            p.push(e.name.clone());
            self.by_path.insert(p, i);
        }
        // Components: modules outside code can name, with public functions.
        for m in &src.modules {
            let Some(via) = self.public_mods.get(&m.path).cloned() else { continue };
            let fns: Vec<&syn::ItemFn> = m
                .items
                .iter()
                .filter_map(|i| match i {
                    syn::Item::Fn(f) if is_pub(&f.vis) && !hidden(&f.attrs) && self.fn_is_public(&m.path, f) => Some(f),
                    _ => None,
                })
                .collect();
            if fns.is_empty() {
                continue;
            }
            if m.path.iter().any(|p| !p.is_ascii()) {
                continue;
            }
            let base = match m.path.last() {
                Some(l) => pascal(l),
                None => pascal(&self.krate),
            };
            let mut name = base.clone();
            while self.names.contains(&name) || is_keyword(&name) || BUILTINS.contains(&name.as_str()) {
                name.push_str("Module");
            }
            self.names.insert(name.clone());
            self.components.push(Component { module: m.path.clone(), via, name, fns });
        }
    }

    /// What a function's visibility is, by the facts (effective, through `pub use`s) when there
    /// are any; the facts not knowing it leaves it as declared.
    fn fn_is_public(&self, module: &[String], f: &syn::ItemFn) -> bool {
        let (m, n) = (module.join("::"), f.sig.ident.plain());
        self.facts.is_none_or(|facts| {
            facts
                .functions
                .iter()
                .find(|x| x.module == m && x.name == n)
                .is_none_or(|x| x.visibility == assay_facts::Visibility::Public)
        })
    }

    /// The path outside code can name an item by: the root's, if a `pub use` puts it there, else
    /// its module's (own, or re-exported), else the shortest `pub use` of it.
    fn public_path(&self, module: &[String], name: &str) -> Option<Vec<String>> {
        let mut decl = module.to_vec();
        decl.push(name.to_string());
        if let Some(a) = self.aliases.get(&decl).filter(|a| a.len() == 1) {
            return Some(a.clone());
        }
        if let Some(base) = self.public_mods.get(module) {
            let mut p = base.clone();
            p.push(name.to_string());
            return Some(p);
        }
        self.aliases.get(&decl).cloned()
    }

    /// Which modules and items outside code can name, and by which path, from the `pub use`s of
    /// modules that can be named themselves: a name (`pub use a::B`, renamed or not), a module
    /// (`pub use a as b`) or a glob (`pub use self::a::*`), until nothing more is found.
    fn find_public_paths(&mut self) {
        let src = self.src;
        let mut mods: HashMap<Vec<String>, Vec<String>> = HashMap::new();
        for m in &src.modules {
            if m.public {
                mods.insert(m.path.clone(), m.path.clone());
            }
        }
        let mut aliases: HashMap<Vec<String>, Vec<String>> = HashMap::new();
        // The shorter path wins, then the smaller: the same draft every run.
        let put = |map: &mut HashMap<Vec<String>, Vec<String>>, k: Vec<String>, v: Vec<String>| {
            if map.get(&k).is_none_or(|old| (v.len(), &v) < (old.len(), old)) {
                map.insert(k, v);
                true
            } else {
                false
            }
        };
        loop {
            let mut changed = false;
            for m in &src.modules {
                let Some(base) = mods.get(&m.path).cloned() else { continue };
                for item in &m.items {
                    let syn::Item::Use(u) = item else { continue };
                    if !is_pub(&u.vis) {
                        continue;
                    }
                    for (name, path) in self.uses_of(&m.path, std::slice::from_ref(item)) {
                        let mut via = base.clone();
                        via.push(name);
                        if self.declared.contains(&path) {
                            changed |= put(&mut aliases, path, via);
                        } else if src.modules.iter().any(|x| x.path == path) {
                            changed |= put(&mut mods, path, via);
                        }
                    }
                    let mut globs = Vec::new();
                    self.glob_targets(&u.tree, &mut Vec::new(), &m.path, &mut globs);
                    for g in globs {
                        for d in self.declared.iter().filter(|d| d[..d.len() - 1] == g[..]) {
                            let mut via = base.clone();
                            via.push(d[d.len() - 1].clone());
                            changed |= put(&mut aliases, d.clone(), via);
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        self.public_mods = mods;
        self.aliases = aliases;
    }

    /// The modules of the crate that the globs in a `use` tree (`pub use a::b::*;`) name.
    fn glob_targets(
        &self,
        tree: &syn::UseTree,
        prefix: &mut Vec<String>,
        module: &[String],
        out: &mut Vec<Vec<String>>,
    ) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.plain());
                self.glob_targets(&p.tree, prefix, module, out);
                prefix.pop();
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.glob_targets(t, prefix, module, out);
                }
            }
            syn::UseTree::Glob(_) => out.push(self.absolute(prefix, module)),
            _ => {}
        }
    }

    fn consider(&mut self, m: &'a Module, item: &'a syn::Item) {
        let entry = |plan: Planned<'a>, name: &str| Entry {
            module: m.path.clone(),
            name: name.to_string(),
            spec: String::new(),
            at_root: false,
            via: Vec::new(),
            plan,
            comment_only: (!name.is_ascii()).then(|| "its name isn't ASCII".to_string()),
        };
        let mut path = m.path.clone();
        // Reachable: outside code can name it (a path to it was found), and the facts, which know
        // the effective visibility, don't say it is private.
        let reachable = |this: &Self, name: &str, public: bool| {
            let facts_say_private = this.facts.is_some_and(|f| {
                f.items.iter().any(|i| {
                    i.name == name && i.module == m.path.join("::") && i.visibility != assay_facts::Visibility::Public
                })
            });
            public && !facts_say_private && this.public_path(&m.path, name).is_some()
        };
        match item {
            syn::Item::Struct(s) if is_pub(&s.vis) && !hidden(&s.attrs) => {
                let name = s.ident.plain();
                if !reachable(self, &name, true) {
                    return;
                }
                path.push(name.clone());
                let mut e = entry(Planned::Record(s), &name);
                if has_generics(&s.generics) {
                    e.comment_only = Some(format!("generic struct: {}", generics_note(&s.generics)));
                } else if !matches!(&s.fields, syn::Fields::Named(_) | syn::Fields::Unit) {
                    e.plan = Planned::Opaque(&s.ident, "a tuple struct has no named fields");
                } else if !self.derives(&s.attrs, &name) {
                    e.plan = Planned::Opaque(&s.ident, "it doesn't derive `Clone` and `Debug`");
                } else if let syn::Fields::Named(f) = &s.fields {
                    if !f.named.iter().any(|f| is_pub(&f.vis)) && !f.named.is_empty() {
                        e.plan = Planned::Opaque(&s.ident, "it has no public fields");
                    }
                }
                self.entries.push(e);
            }
            syn::Item::Enum(en) if is_pub(&en.vis) && !hidden(&en.attrs) => {
                let name = en.ident.plain();
                if !reachable(self, &name, true) {
                    return;
                }
                let mut e = entry(Planned::Enum(en), &name);
                if has_generics(&en.generics) {
                    e.comment_only = Some(format!("generic enum: {}", generics_note(&en.generics)));
                } else if !self.derives(&en.attrs, &name) {
                    e.plan = Planned::Opaque(&en.ident, "it doesn't derive `Clone` and `Debug`");
                } else if en.variants.is_empty() {
                    e.plan = Planned::Opaque(&en.ident, "it has no variants");
                }
                self.entries.push(e);
            }
            syn::Item::Type(t) if is_pub(&t.vis) && !hidden(&t.attrs) => {
                let name = t.ident.plain();
                if !reachable(self, &name, true) {
                    return;
                }
                let mut e = entry(Planned::Alias(t), &name);
                if has_generics(&t.generics) {
                    e.comment_only = Some(format!("generic alias: {}", generics_note(&t.generics)));
                }
                self.entries.push(e);
            }
            syn::Item::Trait(t) if is_pub(&t.vis) && !hidden(&t.attrs) => {
                let name = t.ident.plain();
                if !reachable(self, &name, true) {
                    return;
                }
                let mut e = entry(Planned::Trait(t), &name);
                if has_generics(&t.generics) {
                    e.comment_only = Some(format!("generic trait: {}", generics_note(&t.generics)));
                }
                self.entries.push(e);
            }
            _ => {}
        }
    }

    /// `#[derive(Clone, Debug)]`, or an `impl` of both in the crate.
    fn derives(&self, attrs: &[syn::Attribute], name: &str) -> bool {
        let mut derived: HashSet<String> = HashSet::new();
        for a in attrs.iter().filter(|a| a.path().is_ident("derive")) {
            let _ = a.parse_nested_meta(|m| {
                if let Some(i) = m.path.segments.last() {
                    derived.insert(i.ident.plain());
                }
                Ok(())
            });
        }
        ["Clone", "Debug"]
            .iter()
            .all(|t| derived.contains(*t) || self.impls.contains(&(t.to_string(), name.to_string())))
    }

    // ------------------------------------------------------------------------ resolving names

    /// The names a module's `use` lines bring in, with each one's full path (from the crate's
    /// root, for the crate's own; as written, for another's).
    fn uses_of(&self, module: &[String], items: &[syn::Item]) -> Uses {
        let mut out = Uses::new();
        for item in items {
            if let syn::Item::Use(u) = item {
                self.use_tree(&u.tree, &mut Vec::new(), module, &mut out);
            }
        }
        out
    }

    fn use_tree(&self, t: &syn::UseTree, prefix: &mut Vec<String>, module: &[String], out: &mut Uses) {
        match t {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.plain());
                self.use_tree(&p.tree, prefix, module, out);
                prefix.pop();
            }
            syn::UseTree::Name(n) => {
                let mut p = prefix.clone();
                p.push(n.ident.plain());
                if n.ident == "self" {
                    p.pop();
                }
                if let Some(last) = p.last().cloned() {
                    out.insert(last, self.absolute(&p, module));
                }
            }
            syn::UseTree::Rename(r) => {
                let mut p = prefix.clone();
                p.push(r.ident.plain());
                out.insert(r.rename.to_string(), self.absolute(&p, module));
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.use_tree(t, prefix, module, out);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    /// A path as written in `module`, from the crate's root when it is the crate's own.
    fn absolute(&self, p: &[String], module: &[String]) -> Vec<String> {
        let mut base: Vec<String> = Vec::new();
        let mut rest = p;
        match p.first().map(String::as_str) {
            Some("crate") => rest = &p[1..],
            Some("self") => {
                base = module.to_vec();
                rest = &p[1..];
            }
            Some("super") => {
                base = module.to_vec();
                while rest.first().map(String::as_str) == Some("super") {
                    base.pop();
                    rest = &rest[1..];
                }
            }
            Some(first) if first == self.krate => rest = &p[1..],
            Some(first) => {
                // A child of this module (2018 paths), else another crate.
                let mut child = module.to_vec();
                child.push(first.to_string());
                let is_local =
                    self.src.modules.iter().any(|m| m.path.starts_with(&child)) || self.declared.contains(&child);
                if is_local {
                    base = module.to_vec();
                } else {
                    return p.to_vec();
                }
            }
            None => {}
        }
        base.extend(rest.iter().cloned());
        base
    }

    /// Where a path written in `module` points.
    fn find(&self, path: &syn::Path, module: &[String], uses: &Uses) -> Option<Found> {
        if path.segments.iter().any(|s| !matches!(s.arguments, syn::PathArguments::None)) {
            return None;
        }
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.plain()).collect();
        let full: Vec<String> = if segs.len() == 1 {
            let mut here = module.to_vec();
            here.push(segs[0].clone());
            if self.declared.contains(&here) {
                here
            } else {
                uses.get(&segs[0])?.clone()
            }
        } else if let Some(u) = uses.get(&segs[0]) {
            let mut f = u.clone();
            f.extend(segs[1..].iter().cloned());
            f
        } else {
            self.absolute(&segs, module)
        };
        if self.declared.contains(&full) {
            return Some(Found::Local(full));
        }
        match full.first().map(String::as_str) {
            Some("std" | "core" | "alloc") if full.len() >= 2 => Some(Found::Std(full)),
            _ => None,
        }
    }

    // ---------------------------------------------------------------------- spelling types

    /// A type as the spec writes it (owned), or `None` if it has no spelling.
    fn ty(&mut self, t: &syn::Type, c: &Scope) -> Option<String> {
        match t {
            syn::Type::Paren(p) => self.ty(&p.elem, c),
            syn::Type::Group(g) => self.ty(&g.elem, c),
            syn::Type::Tuple(tt) => {
                if tt.elems.is_empty() {
                    return Some("()".into());
                }
                if tt.elems.len() < 2 {
                    return None;
                }
                let items: Option<Vec<String>> = tt.elems.iter().map(|e| self.ty(e, c)).collect();
                Some(format!("({})", items?.join(", ")))
            }
            syn::Type::Path(p) if p.qself.is_none() => {
                let last = p.path.segments.last()?;
                let name = last.ident.plain();
                let args: Vec<&syn::Type> = match &last.arguments {
                    syn::PathArguments::None => Vec::new(),
                    syn::PathArguments::AngleBracketed(a) => {
                        let mut v = Vec::new();
                        for g in &a.args {
                            match g {
                                syn::GenericArgument::Type(t) => v.push(t),
                                _ => return None,
                            }
                        }
                        v
                    }
                    _ => return None,
                };
                if !matches!(last.arguments, syn::PathArguments::None) || p.path.segments.len() == 1 {
                    let std = match name.as_str() {
                        "f64" | "i32" | "i64" | "u32" | "u64" | "bool" if args.is_empty() => Some(name.clone()),
                        "String" if args.is_empty() => Some("string".into()),
                        "Vec" if args.len() == 1 => {
                            if matches!(args[0], syn::Type::Path(q) if q.path.is_ident("u8")) {
                                Some("bytes".into())
                            } else {
                                Some(format!("List<{}>", self.ty(args[0], c)?))
                            }
                        }
                        "Option" if args.len() == 1 => Some(format!("Option<{}>", self.ty(args[0], c)?)),
                        "Result" if args.len() == 2 => {
                            Some(format!("Result<{}, {}>", self.ty(args[0], c)?, self.ty(args[1], c)?))
                        }
                        "BTreeSet" if args.len() == 1 => Some(format!("Set<{}>", self.ty(args[0], c)?)),
                        "BTreeMap" if args.len() == 2 => {
                            Some(format!("Map<{}, {}>", self.ty(args[0], c)?, self.ty(args[1], c)?))
                        }
                        _ => None,
                    };
                    if std.is_some() {
                        return std;
                    }
                    if !args.is_empty() {
                        return None;
                    }
                }
                if c.generics.contains(&name) && p.path.segments.len() == 1 {
                    return None;
                }
                match self.find(&p.path, c.module, c.uses)? {
                    Found::Local(path) => {
                        let e = &self.entries[*self.by_path.get(&path)?];
                        if e.comment_only.is_some() || matches!(e.plan, Planned::Trait(_)) {
                            return None;
                        }
                        Some(e.spec.clone())
                    }
                    Found::Std(path) => {
                        let mut name = path.last()?.clone();
                        let full = path.join("::");
                        if is_keyword(&name) || BUILTINS.contains(&name.as_str()) {
                            return None;
                        }
                        if self.names.contains(&name) {
                            return None;
                        }
                        if let Some(prev) = self.foreign.get(&name) {
                            if *prev != full {
                                name.push_str("Std");
                                if self.foreign.get(&name).is_some_and(|p| *p != full) {
                                    return None;
                                }
                            }
                        }
                        self.foreign.insert(name.clone(), full);
                        Some(name)
                    }
                }
            }
            _ => None,
        }
    }

    /// A parameter as the tests pass it: numbers and `bool` by value, the rest by reference.
    /// A parameter exactly as the tests pass it, so `conform` can call what is written.
    fn param(&mut self, t: &syn::Type, c: &Scope) -> Option<String> {
        const SCALARS: [&str; 6] = ["f64", "i32", "i64", "u32", "u64", "bool"];
        match t {
            syn::Type::Reference(r) if r.mutability.is_none() => match &*r.elem {
                syn::Type::Path(p) if p.path.is_ident("str") => Some("string".into()),
                syn::Type::Slice(s) => {
                    if matches!(&*s.elem, syn::Type::Path(q) if q.path.is_ident("u8")) {
                        Some("bytes".into())
                    } else {
                        Some(format!("List<{}>", self.ty(&s.elem, c)?))
                    }
                }
                inner => {
                    let spec = self.ty(inner, c)?;
                    if SCALARS.contains(&spec.as_str()) {
                        None
                    } else {
                        Some(spec)
                    }
                }
            },
            syn::Type::Reference(_) => None,
            other => {
                let spec = self.ty(other, c)?;
                if !(SCALARS.contains(&spec.as_str()) || spec == "()") {
                    return None;
                }
                Some(spec)
            }
        }
    }

    /// An operation: `async fn name(a: A) -> R`, or why it can't be written.
    fn op(&mut self, sig: &syn::Signature, c: &Scope) -> Result<String, String> {
        if has_generics(&sig.generics) {
            return Err(format!("generic: {}", generics_note(&sig.generics)));
        }
        let name = sig.ident.plain();
        if let Some(why) = unwritable(&name) {
            return Err(format!("`{name}` is {why}"));
        }
        let mut params = Vec::new();
        for a in &sig.inputs {
            match a {
                syn::FnArg::Receiver(r) => {
                    if r.reference.is_none() || r.mutability.is_some() || r.colon_token.is_some() {
                        return Err("it doesn't take `&self` (the tests call `s.op(…)` on a shared reference)".into());
                    }
                }
                syn::FnArg::Typed(t) => {
                    let pname = match &*t.pat {
                        syn::Pat::Ident(i) => i.ident.plain(),
                        _ => return Err("a parameter is a pattern".into()),
                    };
                    if let Some(why) = unwritable(&pname) {
                        return Err(format!("parameter `{pname}` is {why}"));
                    }
                    match self.param(&t.ty, c) {
                        Some(s) => params.push(format!("{pname}: {s}")),
                        None => {
                            let owned = self.ty(&t.ty, c).is_some();
                            return Err(if owned {
                                format!(
                                    "parameter `{pname}: {}` is taken by value (the tests pass a reference)",
                                    rust(&t.ty)
                                )
                            } else {
                                format!("parameter `{pname}: {}` has no spelling", rust(&t.ty))
                            });
                        }
                    }
                }
            }
        }
        let ret = match &sig.output {
            syn::ReturnType::Default => String::new(),
            syn::ReturnType::Type(_, t) => match self.ty(t, c) {
                Some(s) if s == "()" => String::new(),
                Some(s) => format!(" -> {s}"),
                None => return Err(format!("it returns `{}`, which has no spelling", rust(t))),
            },
        };
        let asy = if sig.asyncness.is_some() { "async " } else { "" };
        Ok(format!("{asy}fn {name}({}){ret}", params.join(", ")))
    }

    // ----------------------------------------------------------------------------- writing

    fn effects_line(&self, module: &[String], name: &str) -> Option<String> {
        self.facts?;
        let set = self.effects.get(&(module.join("::"), name.to_string()))?;
        let list = if set.is_empty() { "none".to_string() } else { set.iter().cloned().collect::<Vec<_>>().join(", ") };
        Some(comment(&format!("// observed effects: {list}")))
    }

    fn bind_path(&self, e: &Entry) -> String {
        let mut p = vec!["crate".to_string()];
        p.extend(e.via.iter().cloned());
        p.join("::")
    }

    fn write(&mut self) -> String {
        let mut body = String::new();
        let mut binds: Vec<String> = Vec::new();
        // Items by module and source order, so a draft reads like the crate.
        let n = self.entries.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (self.entries[i].module.clone(), i));
        let mut written: Vec<(usize, String)> = Vec::new();
        for i in order {
            let text = self.write_entry(i, &mut binds);
            written.push((i, text));
        }
        // Components too, before the head: their signatures can name `std` types as well.
        let mut tail = String::new();
        for (_, t) in written {
            tail.push_str(&t);
            tail.push('\n');
        }
        for ci in 0..self.components.len() {
            let text = self.write_component(ci, &mut binds);
            tail.push_str(&text);
            tail.push('\n');
        }
        // Types from `std`, which everything written named.
        for (name, path) in self.foreign.clone() {
            body.push_str(&format!("// Rust type: {path}\ntype {name}\n\n"));
            binds.push(format!("{name} = type(\"{}\")", quoted(&path)));
        }
        body.push_str(&tail);
        let mut out = String::new();
        out.push_str(&format!(
            "// DRAFT: generated by `assay draft --from-code` from the Rust crate `{}` at commit {}.\n\
             // Nothing in it has been reviewed. It claims no behaviour: there are no `rules`, laws or\n\
             // `effects` lines, only what the code declares and, in comments, what it was seen to do.\n\
             // Edit it, then promote what is meant to be true.\n\n",
            self.o.package, self.o.commit
        ));
        out.push_str(&format!("package {}\n\n", self.krate));
        for n in &self.src.notes {
            out.push_str(&format!("{}\n", comment(n)));
        }
        if !self.src.notes.is_empty() {
            out.push('\n');
        }
        out.push_str(&body);
        out.push_str(&format!("bind {} = rust(\"{}\") {{\n", self.krate, quoted(&self.o.root)));
        for b in &binds {
            out.push_str(&format!("    {b}\n"));
        }
        out.push_str("}\n");
        out
    }

    fn write_entry(&mut self, i: usize, binds: &mut Vec<String>) -> String {
        // The entry's own module and `use`s are what its types are read in.
        let (module, name, spec, at_root) = {
            let e = &self.entries[i];
            (e.module.clone(), e.name.clone(), e.spec.clone(), e.at_root)
        };
        let src = self.src;
        let items = src.modules.iter().find(|m| m.path == module).map(|m| &m.items[..]).unwrap_or(&[]);
        let uses = self.uses_of(&module, items);
        let mut generics: HashSet<String> = HashSet::new();
        let mut out = String::new();
        let mut bind_kind = "type";
        if let Some(why) = self.entries[i].comment_only.clone() {
            out.push_str(&format!("// not written ({why}): {name}\n"));
            return out;
        }
        let plan = self.entries[i].plan;
        match plan {
            Planned::Opaque(id, why) => {
                out.push_str(&format!("// Rust type: {}; opaque because {why}\ntype {spec}\n", rust_item_head(id)));
            }
            Planned::Alias(t) => {
                let sc = Scope { module: &module, uses: &uses, generics: &generics };
                match self.ty(&t.ty, &sc) {
                    Some(s) if s != "()" => out.push_str(&format!("type {spec} = {s}\n")),
                    _ => out.push_str(&format!("// Rust type: {name} = {}\ntype {spec}\n", rust(&t.ty))),
                }
            }
            Planned::Record(s) => {
                let sc = Scope { module: &module, uses: &uses, generics: &generics };
                let mut lines: Vec<String> = Vec::new();
                let mut open = false;
                // Outside the crate nobody can build it with a struct expression, however many
                // of its fields are public: the tests don't either (an open record).
                if s.attrs.iter().any(|a| a.path().is_ident("non_exhaustive")) {
                    lines.push("// non_exhaustive: the code may add fields".into());
                    open = true;
                }
                if let syn::Fields::Named(f) = &s.fields {
                    for fl in &f.named {
                        let Some(id) = &fl.ident else { continue };
                        let fname = id.plain();
                        if !is_pub(&fl.vis) {
                            open = true;
                            continue;
                        }
                        if let Some(why) = unwritable(&fname) {
                            lines.push(format!("// field {fname}: {why}"));
                            open = true;
                            continue;
                        }
                        match self.ty(&fl.ty, &sc) {
                            Some(t) => lines.push(format!("{fname}: {t},")),
                            None => {
                                lines.push(format!("// field {fname}: {} (no spelling in the spec)", rust(&fl.ty)));
                                open = true;
                            }
                        }
                    }
                }
                if open {
                    lines.push("..".into());
                }
                out.push_str(&format!("record {spec} {{\n"));
                for l in lines {
                    out.push_str(&format!("    {l}\n"));
                }
                out.push_str("}\n");
            }
            Planned::Enum(en) => {
                let sc = Scope { module: &module, uses: &uses, generics: &generics };
                let mut lines: Vec<String> = Vec::new();
                for v in &en.variants {
                    let vname = v.ident.plain();
                    let spelled: Option<String> = if unwritable(&vname).is_some() {
                        None
                    } else {
                        match &v.fields {
                            syn::Fields::Unit => Some(vname.clone()),
                            syn::Fields::Unnamed(u) => {
                                let ts: Option<Vec<String>> = u.unnamed.iter().map(|f| self.ty(&f.ty, &sc)).collect();
                                ts.map(|ts| format!("{vname}({})", ts.join(", ")))
                            }
                            syn::Fields::Named(nf) => {
                                let fs: Option<Vec<String>> = nf
                                    .named
                                    .iter()
                                    .map(|f| {
                                        let n = f.ident.as_ref()?.plain();
                                        unwritable(&n).is_none().then_some(())?;
                                        Some(format!("{n}: {}", self.ty(&f.ty, &sc)?))
                                    })
                                    .collect();
                                fs.map(|fs| format!("{vname} {{ {} }}", fs.join(", ")))
                            }
                        }
                    };
                    match spelled {
                        Some(s) => lines.push(format!("{s},")),
                        None => lines.push(format!("// variant {vname}: has no spelling in the spec")),
                    }
                }
                out.push_str(&format!("enum {spec} {{\n"));
                for l in lines {
                    out.push_str(&format!("    {l}\n"));
                }
                out.push_str("}\n");
            }
            Planned::Trait(t) => {
                bind_kind = "trait";
                for g in &t.generics.params {
                    if let syn::GenericParam::Type(tp) = g {
                        generics.insert(tp.ident.plain());
                    }
                }
                let sc = Scope { module: &module, uses: &uses, generics: &generics };
                let mut lines: Vec<String> = Vec::new();
                if !t.supertraits.is_empty() {
                    lines.push(format!("// supertraits: {}", tokens(quote_bounds(&t.supertraits))));
                }
                for ti in &t.items {
                    match ti {
                        syn::TraitItem::Fn(f) => {
                            let mname = f.sig.ident.plain();
                            match self.op(&f.sig, &sc) {
                                Ok(sig) => {
                                    if let Some(e) = self.trait_effects(&name, &mname, &module) {
                                        lines.push(e);
                                    }
                                    lines.push(sig);
                                }
                                Err(why) => lines.push(format!("// fn {mname}: not written ({why})")),
                            }
                        }
                        syn::TraitItem::Type(ty) => lines.push(format!("// associated type {}", ty.ident)),
                        syn::TraitItem::Const(c) => lines.push(format!("// associated const {}", c.ident)),
                        _ => {}
                    }
                }
                out.push_str(&format!("interface {spec} {{\n"));
                for l in lines {
                    out.push_str(&format!("    {l}\n"));
                }
                out.push_str("}\n");
            }
        }
        if !at_root {
            binds.push(format!("{spec} = {bind_kind}(\"{}\")", quoted(&self.bind_path(&self.entries[i]))));
        }
        out
    }

    /// What a trait's method was seen to do: in its own body, and in the implementations'.
    fn trait_effects(&self, tr: &str, method: &str, module: &[String]) -> Option<String> {
        let facts = self.facts?;
        let mut set: BTreeSet<&str> = BTreeSet::new();
        let mut seen = false;
        let module = module.join("::");
        // The facts name an implemented trait by its bare name: with two traits of one name
        // in the crate, an implementation can't be told apart, so only the trait's own body counts.
        let ambiguous = self
            .src
            .modules
            .iter()
            .flat_map(|m| &m.items)
            .filter(|i| matches!(i, syn::Item::Trait(t) if t.ident.plain() == tr))
            .count()
            > 1;
        for f in &facts.functions {
            let own = f.name == format!("{tr}::{method}") && f.module == module;
            let imp = !ambiguous && f.implements.as_deref() == Some(tr) && f.name.rsplit("::").next() == Some(method);
            if own || imp {
                seen = true;
                set.extend(f.uses.iter().map(|u| u.effect.as_str()));
            }
        }
        if !seen {
            return None;
        }
        let list = if set.is_empty() { "none".to_string() } else { set.into_iter().collect::<Vec<_>>().join(", ") };
        Some(comment(&format!("// observed effects (declaration and implementations): {list}")))
    }

    fn write_component(&mut self, ci: usize, binds: &mut Vec<String>) -> String {
        let (module, name, fns, via) = {
            let c = &self.components[ci];
            (c.module.clone(), c.name.clone(), c.fns.clone(), c.via.clone())
        };
        let src = self.src;
        let items = src.modules.iter().find(|m| m.path == module).map(|m| &m.items[..]).unwrap_or(&[]);
        let uses = self.uses_of(&module, items);
        let mut lines = Vec::new();
        for f in fns {
            let generics: HashSet<String> = HashSet::new();
            let sc = Scope { module: &module, uses: &uses, generics: &generics };
            let fname = f.sig.ident.plain();
            match self.op(&f.sig, &sc) {
                Ok(sig) => {
                    if let Some(e) = self.effects_line(&module, &fname) {
                        lines.push(e);
                    }
                    lines.push(sig);
                }
                Err(why) => lines.push(format!("// fn {fname}: not written ({why})")),
            }
        }
        let mut path = vec!["crate".to_string()];
        path.extend(via.iter().cloned());
        binds.push(format!("{name} = module(\"{}\")", quoted(&path.join("::"))));
        let mut out = format!("component {name} {{\n");
        for l in lines {
            out.push_str(&format!("    {l}\n"));
        }
        out.push_str("}\n");
        out
    }
}

/// Where a type is read: its module, what that module `use`s, and the generics in scope.
struct Scope<'s> {
    module: &'s [String],
    uses: &'s Uses,
    generics: &'s HashSet<String>,
}

fn declared_name(item: &syn::Item) -> Option<String> {
    Some(match item {
        syn::Item::Struct(s) => s.ident.plain(),
        syn::Item::Enum(e) => e.ident.plain(),
        syn::Item::Type(t) => t.ident.plain(),
        syn::Item::Trait(t) => t.ident.plain(),
        syn::Item::Fn(f) => f.sig.ident.plain(),
        syn::Item::Union(u) => u.ident.plain(),
        _ => return None,
    })
}

fn has_generics(g: &syn::Generics) -> bool {
    g.params.iter().any(|p| !matches!(p, syn::GenericParam::Lifetime(_)))
}

/// `T: Display + Clone, K: Hash` for the comment.
fn generics_note(g: &syn::Generics) -> String {
    let mut parts: Vec<String> = Vec::new();
    for p in &g.params {
        match p {
            syn::GenericParam::Type(t) => {
                let b =
                    if t.bounds.is_empty() { String::new() } else { format!(": {}", tokens(quote_bounds(&t.bounds))) };
                parts.push(format!("{}{b}", t.ident));
            }
            syn::GenericParam::Const(c) => parts.push(format!("const {}: {}", c.ident, rust(&c.ty))),
            syn::GenericParam::Lifetime(_) => {}
        }
    }
    if let Some(w) = &g.where_clause {
        for p in &w.predicates {
            parts.push(tokens(quote_pred(p)));
        }
    }
    parts.join(", ")
}

fn quote_bounds(b: &syn::punctuated::Punctuated<syn::TypeParamBound, syn::Token![+]>) -> TokenStream {
    let mut ts = TokenStream::new();
    let mut first = true;
    for x in b {
        if !first {
            ts.extend(std::iter::once(TokenTree::Punct(proc_macro2::Punct::new('+', proc_macro2::Spacing::Alone))));
        }
        first = false;
        ts.extend(to_tokens(x));
    }
    ts
}

fn quote_pred(p: &syn::WherePredicate) -> TokenStream {
    to_tokens(p)
}

fn to_tokens<T: quote::ToTokens>(t: &T) -> TokenStream {
    let mut ts = TokenStream::new();
    t.to_tokens(&mut ts);
    ts
}

/// The item's name, for a comment.
fn rust_item_head(id: &syn::Ident) -> String {
    id.plain()
}

fn rust(t: &syn::Type) -> String {
    tokens(to_tokens(t))
}

/// Tokens as a person would write them: `Vec<Arc<Mutex<Cache>>>`, `&mut self`.
fn tokens(ts: TokenStream) -> String {
    let mut out = String::new();
    let mut prev = String::new();
    let mut tight_next = true;
    fn walk(ts: TokenStream, out: &mut String, prev: &mut String, tight_next: &mut bool) {
        for t in ts {
            match t {
                TokenTree::Group(g) => {
                    let (open, close) = match g.delimiter() {
                        proc_macro2::Delimiter::Parenthesis => ("(", ")"),
                        proc_macro2::Delimiter::Bracket => ("[", "]"),
                        proc_macro2::Delimiter::Brace => ("{ ", " }"),
                        proc_macro2::Delimiter::None => ("", ""),
                    };
                    if !*tight_next
                        && !matches!(prev.as_str(), "(" | "[")
                        && !prev.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    {
                        out.push(' ');
                    }
                    if open == "[" && !*tight_next && prev.ends_with(|c: char| c.is_alphanumeric()) {
                        out.push(' ');
                    }
                    out.push_str(open);
                    *prev = open.to_string();
                    *tight_next = true;
                    walk(g.stream(), out, prev, tight_next);
                    out.push_str(close);
                    *prev = close.to_string();
                    *tight_next = false;
                }
                TokenTree::Punct(p) => {
                    let c = p.as_char();
                    let s = c.to_string();
                    // Space after a comma, `:`, `+` and `=`; none around `::`, `<`, `>`, `&`.
                    let wants_space_before = matches!(c, '+' | '=') && !*tight_next;
                    if wants_space_before {
                        out.push(' ');
                    }
                    out.push(c);
                    *prev = s;
                    *tight_next = !matches!(c, ',' | '+' | '=' | ':')
                        || p.spacing() == proc_macro2::Spacing::Joint
                        || out.ends_with("::");
                    if matches!(c, ',' | '+' | '=')
                        || (c == ':' && p.spacing() == proc_macro2::Spacing::Alone && !out.ends_with("::"))
                    {
                        out.push(' ');
                        *tight_next = true;
                    }
                }
                TokenTree::Ident(i) => {
                    let word = i.to_string();
                    if !*tight_next
                        && !prev.is_empty()
                        && (prev.ends_with(|c: char| c.is_alphanumeric() || c == '_') || prev == ">" || prev == ")")
                    {
                        out.push(' ');
                    }
                    out.push_str(&word);
                    *prev = word;
                    *tight_next = false;
                }
                TokenTree::Literal(l) => {
                    let word = l.to_string();
                    if !*tight_next && !prev.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(&word);
                    *prev = word;
                    *tight_next = false;
                }
            }
        }
    }
    walk(ts, &mut out, &mut prev, &mut tight_next);
    comment(out.trim())
}

/// Text from the code, for a `//` comment of the draft: one line, so a line break in a literal
/// can't end the comment and start spec syntax. Control characters and Unicode line breaks
/// become spaces.
fn comment(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect()
}

/// A string for a `bind` entry: `\` and `"` escaped.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in s.chars() {
        if c == '_' || c == '-' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_written_as_a_person_would() {
        let t: syn::Type = syn::parse_str("std::sync::Arc<std::sync::Mutex<Vec<u8>>>").unwrap();
        assert_eq!(rust(&t), "std::sync::Arc<std::sync::Mutex<Vec<u8>>>");
        let t: syn::Type = syn::parse_str("&'a mut [(u32, String)]").unwrap();
        assert_eq!(rust(&t), "&'a mut [(u32, String)]");
    }

    #[test]
    fn names_become_pascal_case() {
        assert_eq!(pascal("order_book"), "OrderBook");
        assert_eq!(pascal("my-crate"), "MyCrate");
    }
}

#[cfg(test)]
mod hostile {
    use super::*;

    fn planted() -> PathBuf {
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo"))
            .join("../assay-lang/tests/draft/planted")
    }

    #[test]
    fn comments_are_one_line() {
        assert_eq!(comment("a\nrules R {\r\n}\u{2028}//"), "a rules R {  } //");
    }

    #[test]
    fn a_literal_with_a_line_break_stays_in_its_comment() {
        let t: syn::Type = syn::parse_str("t!(\"\nrules R {\n}\n//\")").unwrap();
        assert!(!rust(&t).contains('\n'), "{}", rust(&t));
    }

    #[test]
    fn the_root_is_escaped_and_a_control_character_in_it_refused() {
        let o = |root: &str| Options { package: "planted".into(), root: root.into(), commit: "abc".into() };
        let text = draft(&planted(), None, &o("a\"b\\c")).unwrap();
        assert!(text.contains("rust(\"a\\\"b\\\\c\")"), "{text}");
        assert!(draft(&planted(), None, &o("a\nb")).is_err());
    }

    #[test]
    fn a_package_name_that_is_not_cargos_is_refused() {
        let o = |p: &str| Options { package: p.into(), root: ".".into(), commit: "abc".into() };
        for bad in ["x\ntype Evil\nbind x = rust(\"/elsewhere\") {\n}\n//", "a b", "a\"b", "", "a::b", "é"] {
            let e = draft(&planted(), None, &o(bad)).unwrap_err();
            assert!(e.contains("package name"), "{e}");
        }
        assert!(draft(&planted(), None, &o("my-pkg_2")).is_ok());
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| {
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../../target")
        });
        let d = base.join("draft-bind-unit").join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("crate/src")).unwrap();
        d
    }

    #[test]
    fn a_path_attribute_outside_the_crate_is_skipped_and_notes_never_say_where_the_crate_is() {
        let d = scratch("path");
        std::fs::write(d.join("outside.rs"), "pub fn leaked() {}\n").unwrap();
        std::fs::write(d.join("crate/src/inside.rs"), "pub fn fine() {}\n").unwrap();
        std::fs::write(
            d.join("crate/src/lib.rs"),
            "#[path = \"../../outside.rs\"]\npub mod escaped;\n\
             #[path = \"/etc/passwd\"]\npub mod absolute;\n\
             #[path = \"missing.rs\"]\npub mod missing;\n\
             #[path = \"inside.rs\"]\npub mod inside;\n",
        )
        .unwrap();
        let o = Options { package: "p".into(), root: ".".into(), commit: "abc".into() };
        let t = draft(&d.join("crate"), None, &o).unwrap();
        assert!(!t.contains("leaked") && !t.contains("passwd\n"), "{t}");
        assert!(t.contains("fn fine"), "{t}");
        assert!(t.contains("// module escaped: not read (#[path = \"../../outside.rs\"] is outside the crate)"), "{t}");
        assert!(t.contains("// module absolute: not read (#[path = \"/etc/passwd\"] is outside the crate)"), "{t}");
        assert!(t.contains("// module missing: not read (#[path = \"missing.rs\"] isn't a file)"), "{t}");
        let here = d.canonicalize().unwrap().display().to_string();
        assert!(!t.contains(&here), "the crate's own path is in the draft:\n{t}");
    }
}

#[cfg(test)]
mod claims_tests {
    use super::{claim_free, claims};

    #[test]
    fn the_library_refuses_a_draft_that_claims_something() {
        assert!(claim_free("package p\n\nrules R {\n    effects net\n}\n".into()).is_err());
        assert!(claim_free("package p\n\nrecord R { a: u32 }\n".into()).is_ok());
    }

    #[test]
    fn a_draft_that_only_declares_claims_nothing() {
        let ok = "package p\n\nrecord R { a: u32 }\ncomponent C {\n    fn f(a: u32) -> u32\n}\nbind p = rust(\"x\") {\n    C = module(\"crate::c\")\n}\n";
        assert_eq!(claims(ok), None);
    }

    #[test]
    fn rules_effects_and_the_rest_are_claims() {
        for bad in [
            "package p\n\nrules R {\n    effects net\n}\n",
            "package p\n\ncomponent C {\n    fn f() effects net\n}\n",
            "package p\n\ncomponent C {\n    effects none\n}\n",
            "package p\n\ninvariants I {\n}\n",
            "package p\n\nlaws L {\n}\n",
            "package p\n\nbudgets B {\n}\n",
            "package p\n\nrecord R {",
        ] {
            assert!(claims(bad).is_some(), "{bad}");
        }
    }
}

#[cfg(test)]
mod words {
    use super::*;

    #[test]
    fn the_keywords_are_the_lexers() {
        for k in assay_syntax::Kw::ALL {
            assert!(is_keyword(k.as_str()), "{}", k.as_str());
        }
        assert!(!is_keyword("loop") && !is_keyword("String"));
    }
}
