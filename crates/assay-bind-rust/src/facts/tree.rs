//! Effective visibility: how far code outside the crate can name an item, not just how it is
//! declared (reference §5.1). `pub fn helper()` in a private `mod internal` can't be named
//! from outside, and a binary has no public API at all. The rules, in order:
//!
//! 1. An item is narrowed to its least visible enclosing `mod`; a method, to its type.
//! 2. A trait method is as visible as its trait. A method of a trait implementation is the
//!    narrower of the trait and the type, for a trait of this crate. Methods of another crate's
//!    traits (`Display::fmt`, `From::from`, `Drop::drop`) aren't visible API of their own: they
//!    are covered when their type is.
//! 3. A `pub use` that can be reached from outside widens what it names (an item, or a module
//!    for a glob), up to the item's own declared visibility.
//! 4. A crate with no library, and anything in `main.rs` or `src/bin/`, has no public items:
//!    `pub` there reads as `pub(crate)`.
//!
//! Names are matched by their full SCIP symbols, never by bare name.

use std::collections::{HashMap, HashSet};

use assay_facts::{Facts, Visibility};

use super::scip::{self, Desc, Document};
use super::syntax::{Owner, Pos, Syntax};

#[derive(Default)]
pub struct Tree {
    /// Each `mod`'s declared visibility, by its path (`a::b`).
    mods: HashMap<String, Visibility>,
    exports: Vec<Export>,
    /// What each method of an `impl` or trait belongs to, by the method's id.
    links: HashMap<String, Link>,
    /// Items and functions from a binary's own source.
    pub bin: HashSet<String>,
}

struct Export {
    /// As declared on the `use`.
    vis: Visibility,
    /// The module the `use` is in.
    module: String,
    target: Target,
}

enum Target {
    /// An item or function, by symbol.
    Id(String),
    /// A module, by path.
    Module(String),
    /// Everything declared `pub` directly in a module (`pub use m::*`).
    Glob(String),
}

enum Link {
    Inherent(Option<String>),
    Trait(String),
    TraitImpl { ty: Option<String>, tr: Option<String> },
}

fn narrow(a: Visibility, b: Visibility) -> Visibility {
    a.max(b)
}

fn widen(a: Visibility, b: Visibility) -> Visibility {
    a.min(b)
}

/// `a::b` for a symbol made only of namespaces (`a/b/`), if it is one.
fn module_path(s: &scip::Symbol) -> Option<String> {
    let names: Option<Vec<&str>> = s
        .descs
        .iter()
        .map(|d| match d {
            Desc::Namespace(n) => Some(n.as_str()),
            _ => None,
        })
        .collect();
    names.filter(|n| !n.is_empty()).map(|n| n.join("::"))
}

/// The symbol an occurrence at `at` names, a definition or a reference as asked.
fn symbol_at(d: &Document, at: Pos, definition: bool) -> Option<&str> {
    d.occurrences.iter().find(|o| o.start == at && o.definition == definition).map(|o| o.symbol.as_str())
}

/// Lower `map[k]` to `v` if that is wider; whether it changed.
fn lift(map: &mut HashMap<String, Visibility>, k: &str, v: Visibility) -> bool {
    if v < map.get(k).copied().unwrap_or(Visibility::Private) {
        map.insert(k.to_string(), v);
        true
    } else {
        false
    }
}

impl Tree {
    /// Read a file's modules and re-exports.
    pub fn document(&mut self, d: &Document, syn: &Syntax, bin: bool) {
        if bin {
            return;
        }
        // The file's own module is defined at its very start; the crate root is `crate/`.
        let here = d
            .occurrences
            .iter()
            .find(|o| o.definition && o.start == (0, 0))
            .and_then(|o| scip::parse_symbol(&o.symbol))
            .and_then(|s| module_path(&s))
            .filter(|p| p != "crate")
            .unwrap_or_default();
        for &(at, vis) in &syn.mods {
            let path = d.occurrences.iter().find(|o| o.start == at).and_then(|o| scip::parse_symbol(&o.symbol));
            if let Some(p) = path.as_ref().and_then(module_path) {
                // A private `mod` is seen by its parent, so what is `pub` in it is `pub(crate)`.
                self.mods.insert(p, vis.min(Visibility::Crate));
            }
        }
        for e in &syn.exports {
            let module = std::iter::once(here.as_str())
                .chain(e.inline.iter().map(String::as_str))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("::");
            for &(at, glob) in &e.names {
                let Some(sym) = symbol_at(d, at, false) else { continue };
                let Some(parsed) = scip::parse_symbol(sym) else { continue };
                let target = match (module_path(&parsed), glob) {
                    (Some(m), true) => Target::Glob(m),
                    (Some(m), false) => Target::Module(m),
                    (None, false) => Target::Id(sym.to_string()),
                    (None, true) => continue,
                };
                self.exports.push(Export { vis: e.vis, module: module.clone(), target });
            }
        }
    }

    /// Record what a method belongs to, naming the type and trait by their full symbols.
    pub fn link(&mut self, d: &Document, id: &str, owner: &Owner) {
        let at = |p: &Option<Pos>, def| p.and_then(|p| symbol_at(d, p, def)).map(str::to_string);
        let link = match owner {
            Owner::Trait(p) => match symbol_at(d, *p, true) {
                Some(t) => Link::Trait(t.to_string()),
                None => return,
            },
            Owner::Inherent(ty) => Link::Inherent(at(ty, false)),
            Owner::TraitImpl { ty, tr } => Link::TraitImpl { ty: at(ty, false), tr: at(tr, false) },
        };
        self.links.insert(id.to_string(), link);
    }

    /// The effective visibility of a module.
    fn module(&self, path: &str, exported: &HashMap<String, Visibility>) -> Visibility {
        if path.is_empty() {
            return Visibility::Public;
        }
        let parent = path.rsplit_once("::").map_or("", |p| p.0);
        let own = self.mods.get(path).copied().unwrap_or(Visibility::Public);
        let normal = narrow(own, self.module(parent, exported));
        exported.get(path).map_or(normal, |&e| widen(normal, e))
    }

    /// Replace each part's declared visibility with its effective one.
    pub fn resolve(&self, facts: &mut Facts, has_lib: bool) {
        let mut declared: HashMap<String, Visibility> = HashMap::new();
        // Items, and functions that aren't methods, by the module they are directly in.
        let mut members: Vec<(String, String)> = Vec::new();
        for i in &facts.items {
            declared.insert(i.id.clone(), i.visibility);
            members.push((i.id.clone(), i.module.clone()));
        }
        for f in facts.functions.iter().filter(|f| !self.links.contains_key(&f.id)) {
            declared.insert(f.id.clone(), f.visibility);
            members.push((f.id.clone(), f.module.clone()));
        }
        // What `pub use` reaches, until nothing widens further.
        let mut modules: HashMap<String, Visibility> = HashMap::new();
        let mut via: HashMap<String, Visibility> = HashMap::new();
        loop {
            let mut changed = false;
            for e in &self.exports {
                let reach = narrow(e.vis, self.module(&e.module, &modules));
                match &e.target {
                    Target::Module(m) => {
                        let own = self.mods.get(m).copied().unwrap_or(Visibility::Public);
                        changed |= lift(&mut modules, m, narrow(own, reach));
                    }
                    Target::Id(id) => {
                        if let Some(&own) = declared.get(id) {
                            changed |= lift(&mut via, id, narrow(own, reach));
                        }
                    }
                    Target::Glob(m) => {
                        for (id, _) in members.iter().filter(|(_, module)| module == m) {
                            changed |= lift(&mut via, id, narrow(declared[id], reach));
                        }
                        // What the module itself re-exports with `pub use` comes along.
                        for inner in self.exports.iter().filter(|x| &x.module == m) {
                            if let Target::Id(id) = &inner.target {
                                if let Some(&own) = declared.get(id) {
                                    changed |= lift(&mut via, id, narrow(own, narrow(inner.vis, reach)));
                                }
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let capped = |id: &str, v: Visibility| {
            if v == Visibility::Public && (!has_lib || self.bin.contains(id)) {
                Visibility::Crate
            } else {
                v
            }
        };
        let mut done: HashMap<String, Visibility> = HashMap::new();
        let mut effective = |id: &str, module: &str, own: Visibility| {
            let base = narrow(own, self.module(module, &modules));
            let v = capped(id, via.get(id).map_or(base, |&w| widen(base, w)));
            done.insert(id.to_string(), v);
            v
        };
        for i in &mut facts.items {
            i.visibility = effective(&i.id, &i.module, i.visibility);
        }
        for f in facts.functions.iter_mut().filter(|f| !self.links.contains_key(&f.id)) {
            f.visibility = effective(&f.id, &f.module, f.visibility);
        }
        // Methods follow their type and trait.
        let of = |id: &Option<String>| id.as_ref().and_then(|i| done.get(i)).copied().unwrap_or(Visibility::Private);
        for f in facts.functions.iter_mut() {
            let Some(link) = self.links.get(&f.id) else { continue };
            let v = match link {
                Link::Inherent(Some(ty)) if done.contains_key(ty) => narrow(f.visibility, done[ty]),
                Link::Inherent(_) => narrow(f.visibility, self.module(&f.module, &modules)),
                Link::Trait(tr) => done.get(tr).copied().unwrap_or(Visibility::Private),
                // A trait of another crate (or one that can't be read) adds no API of its own.
                Link::TraitImpl { ty, tr } => narrow(of(tr), of(ty)),
            };
            f.visibility = capped(&f.id, v);
        }
    }
}
