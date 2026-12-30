//! Effective visibility: how far code outside the crate can name an item, not just how it is
//! declared (reference §13). `pub fn helper()` in a private `mod internal` can't be named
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
//! 5. A module that only `main.rs` declares (`mod cli;`) belongs to the binary, so rule 4 holds
//!    for it too.
//! 6. A module the index can't find (a failed lookup) is private, and said so in `Facts::notes`.
//!    It is never read as `pub`.
//!
//! Names are matched by their full SCIP symbols, never by bare name.

use std::collections::{BTreeSet, HashMap, HashSet};

use assay_facts::{Facts, Visibility};

use super::scip::{self, Desc, Document};
use super::syntax::{Owner, Pos, Syntax};

#[derive(Default)]
pub struct Tree {
    /// Each `mod`'s declared visibility, by its path (`a::b`).
    mods: HashMap<String, Visibility>,
    exports: Vec<Export>,
    /// What each method of an `impl` or trait belongs to, by the method's id.
    links: HashMap<(String, bool), Link>,
    /// The modules `src/main.rs` declares, and those the library files declare.
    bin_mods: HashSet<String>,
    /// The binaries' root files beyond `src/main.rs` and `src/bin/` (`[[bin]] path = …`).
    bin_roots: HashSet<String>,
    lib_mods: HashSet<String>,
    /// What the lookups in the index could not find.
    notes: Vec<String>,
}

/// A binary's own source: nothing in it is public API.
pub fn is_bin(path: &str, roots: &HashSet<String>) -> bool {
    path == "src/main.rs" || path.starts_with("src/bin/") || roots.contains(path)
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
    /// The binaries' root files that `Cargo.toml` names (`[[bin]] path = …`).
    pub fn set_bin_roots(&mut self, roots: impl IntoIterator<Item = String>) {
        self.bin_roots = roots.into_iter().collect();
    }

    /// Read a file's modules and re-exports. `package` is the crate's own, so that a `pub use`
    /// of another crate's module isn't taken for a local one of the same name.
    pub fn document(&mut self, d: &Document, syn: &Syntax, package: &str) {
        let mod_at = |at: Pos| {
            d.occurrences
                .iter()
                .find(|o| o.start == at)
                .and_then(|o| scip::parse_symbol(&o.symbol))
                .filter(|p| p.package == package)
                .and_then(|p| module_path(&p))
        };
        if self.is_bin(&d.path) {
            // A binary's own modules are the binary's: what `main.rs` declares is not API.
            if d.path == "src/main.rs" || self.bin_roots.contains(&d.path) {
                for &(at, _) in &syn.mods {
                    // A miss (an inactive `cfg`, say) leaves the module unknown; see `resolve`.
                    if let Some(p) = mod_at(at) {
                        self.bin_mods.insert(p);
                    }
                }
            }
            return;
        }
        for &(at, vis) in &syn.mods {
            if let Some(p) = mod_at(at) {
                // A private `mod` is seen by its parent, so what is `pub` in it is `pub(crate)`.
                self.lib_mods.insert(p.clone());
                self.mods.insert(p, vis.min(Visibility::Crate));
            }
        }
        // The file's own module is defined at its very start; the crate root is `crate/`.
        let here = d
            .occurrences
            .iter()
            .find(|o| o.definition && o.start == (0, 0))
            .and_then(|o| scip::parse_symbol(&o.symbol))
            .and_then(|s| module_path(&s))
            .map(|p| if p == "crate" { String::new() } else { p });
        if here.is_none() && !syn.exports.is_empty() {
            self.notes.push(format!("{}: its module isn't in the index (its `pub use`s widen nothing)", d.path));
            return;
        }
        let here = here.unwrap_or_default();
        for e in &syn.exports {
            let module = std::iter::once(here.as_str())
                .chain(e.inline.iter().map(String::as_str))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("::");
            for &(at, glob) in &e.names {
                let Some(sym) = symbol_at(d, at, false) else { continue };
                let Some(parsed) = scip::parse_symbol(sym) else { continue };
                if parsed.package != package {
                    continue;
                }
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
        self.links.insert((id.to_string(), self.is_bin(&d.path)), link);
    }

    /// The effective visibility of a module.
    fn module(&self, path: &str, exported: &HashMap<String, Visibility>) -> Visibility {
        if path.is_empty() {
            return Visibility::Public;
        }
        let parent = path.rsplit_once("::").map_or("", |p| p.0);
        // A module the index doesn't know is private, never public (it is reported in `resolve`).
        let own = self.mods.get(path).copied().unwrap_or(Visibility::Private);
        let normal = narrow(own, self.module(parent, exported));
        exported.get(path).map_or(normal, |&e| widen(normal, e))
    }

    /// Whether a module belongs to the binary: the outermost module on its way that `main.rs`
    /// declares and no library file does (`cli` for `cli::args`; `shared`, which both declare,
    /// is the library's).
    fn is_bin_module(&self, module: &str) -> bool {
        let mut end = 0;
        for part in module.split("::").filter(|p| !p.is_empty()) {
            end = if end == 0 { part.len() } else { end + 2 + part.len() };
            let path = &module[..end];
            if self.bin_mods.contains(path) && !self.lib_mods.contains(path) {
                return true;
            }
        }
        false
    }

    fn is_bin(&self, file: &str) -> bool {
        is_bin(file, &self.bin_roots)
    }

    /// Whether a part is the binary's: its file is, or its module is.
    fn is_bin_part(&self, file: &str, module: &str) -> bool {
        self.is_bin(file) || self.is_bin_module(module)
    }

    /// The first module on the way to `module` (itself included) that the index doesn't know.
    fn unknown_module<'a>(&self, module: &'a str) -> Option<&'a str> {
        let mut end = 0;
        for part in module.split("::").filter(|p| !p.is_empty()) {
            end = if end == 0 { part.len() } else { end + 2 + part.len() };
            if !self.mods.contains_key(&module[..end]) {
                return Some(&module[..end]);
            }
        }
        None
    }

    /// What a `pub use` of `target` reaches, given how far the `use` itself can be seen.
    fn apply(&self, st: &mut Reach, target: &Target, reach: Visibility, seen: &mut HashSet<String>) -> bool {
        let mut changed = false;
        match target {
            Target::Module(m) => {
                // A module whose `mod` wasn't read (a macro made it) is private, as `module()` has it.
                let own = self.mods.get(m).copied().unwrap_or(Visibility::Private);
                changed |= lift(&mut st.modules, m, narrow(own, reach));
            }
            Target::Id(id) => {
                if let Some(&own) = st.declared.get(id) {
                    changed |= lift(&mut st.via, id, narrow(own, reach));
                }
            }
            Target::Glob(m) => {
                // A glob in a cycle of globs is followed once.
                if !seen.insert(m.clone()) {
                    return false;
                }
                for (id, _) in st.members.iter().filter(|(_, module)| module == m) {
                    changed |= lift(&mut st.via, id, narrow(st.declared[id], reach));
                }
                // Its `pub mod`s come along, as do its own re-exports (named, module and glob).
                for (k, &own) in self.mods.iter().filter(|(k, _)| k.rsplit_once("::").map_or("", |p| p.0) == m) {
                    changed |= lift(&mut st.modules, k, narrow(own, reach));
                }
                for inner in self.exports.iter().filter(|x| &x.module == m) {
                    changed |= self.apply(st, &inner.target, narrow(inner.vis, reach), seen);
                }
            }
        }
        changed
    }

    /// Replace each part's declared visibility with its effective one.
    pub fn resolve(&self, facts: &mut Facts, has_lib: bool) {
        let linked = |f: &assay_facts::Function| self.links.contains_key(&(f.id.clone(), self.is_bin(&f.at.file)));
        let mut st = Reach::default();
        // Only the library's items can be reached by a `pub use`.
        for i in facts.items.iter().filter(|i| !self.is_bin(&i.at.file)) {
            st.declared.insert(i.id.clone(), i.visibility);
            st.members.push((i.id.clone(), i.module.clone()));
        }
        for f in facts.functions.iter().filter(|f| !linked(f) && !self.is_bin(&f.at.file)) {
            st.declared.insert(f.id.clone(), f.visibility);
            st.members.push((f.id.clone(), f.module.clone()));
        }
        // What `pub use` reaches, until nothing widens further.
        loop {
            let mut changed = false;
            for e in &self.exports {
                let reach = narrow(e.vis, self.module(&e.module, &st.modules));
                changed |= self.apply(&mut st, &e.target, reach, &mut HashSet::new());
            }
            if !changed {
                break;
            }
        }
        let Reach { modules, via, .. } = st;
        let mut unknown: BTreeSet<String> = BTreeSet::new();
        let capped = |file: &str, module: &str, v: Visibility| {
            if v == Visibility::Public && (!has_lib || self.is_bin_part(file, module)) {
                Visibility::Crate
            } else {
                v
            }
        };
        // By symbol and by side: a library type and a binary's can share one symbol (`Config#`).
        let mut done: HashMap<(String, bool), Visibility> = HashMap::new();
        let mut effective = |id: &str, file: &str, module: &str, own: Visibility| {
            let v = if self.is_bin_part(file, module) {
                capped(file, module, own)
            } else {
                if let Some(m) = self.unknown_module(module) {
                    unknown.insert(m.to_string());
                }
                let base = narrow(own, self.module(module, &modules));
                capped(file, module, via.get(id).map_or(base, |&w| widen(base, w)))
            };
            done.insert((id.to_string(), self.is_bin(file)), v);
            v
        };
        for i in &mut facts.items {
            i.visibility = effective(&i.id, &i.at.file, &i.module, i.visibility);
        }
        for f in facts.functions.iter_mut().filter(|f| !linked(f)) {
            f.visibility = effective(&f.id, &f.at.file, &f.module, f.visibility);
        }
        // Methods follow their type and trait.
        for f in facts.functions.iter_mut() {
            let side = self.is_bin(&f.at.file);
            let Some(link) = self.links.get(&(f.id.clone(), side)) else { continue };
            // A method follows the type on its own side (library or binary).
            let get = |id: &String| done.get(&(id.clone(), side)).copied();
            let of = |id: &Option<String>| id.as_ref().and_then(get).unwrap_or(Visibility::Private);
            let bin = self.is_bin_part(&f.at.file, &f.module);
            let own_module = || {
                if bin {
                    f.visibility
                } else {
                    narrow(f.visibility, self.module(&f.module, &modules))
                }
            };
            let v = match link {
                Link::Inherent(Some(ty)) if get(ty).is_some() => narrow(f.visibility, get(ty).unwrap_or_default()),
                Link::Inherent(_) => own_module(),
                Link::Trait(tr) => get(tr).unwrap_or(Visibility::Private),
                // A trait of another crate (or one that can't be read) adds no API of its own.
                Link::TraitImpl { ty, tr } => narrow(of(tr), of(ty)),
            };
            f.owner_id = match link {
                Link::Inherent(ty) | Link::TraitImpl { ty, .. } => ty.clone(),
                Link::Trait(tr) => Some(tr.clone()),
            };
            f.visibility = capped(&f.at.file, &f.module, v);
        }
        facts.notes.extend(self.notes.iter().cloned());
        facts.notes.extend(unknown.iter().map(|m| {
            format!("module `{m}` isn't in the index: its items count as private (not `pub`), but as public for `coverage --min`")
        }));
        facts.unread_modules = unknown.into_iter().collect();
    }
}

/// What the `pub use`s reach, worked out until nothing widens further.
#[derive(Default)]
struct Reach {
    declared: HashMap<String, Visibility>,
    /// Items, and functions that aren't methods, by the module they are directly in.
    members: Vec<(String, String)>,
    modules: HashMap<String, Visibility>,
    via: HashMap<String, Visibility>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use assay_facts::{CodeItem, CodeKind, Loc};

    fn item(id: &str, module: &str, file: &str) -> CodeItem {
        CodeItem {
            id: id.into(),
            name: id.into(),
            module: module.into(),
            kind: CodeKind::Type,
            at: Loc { file: file.into(), line: 1, col: 1 },
            visibility: Visibility::Public,
        }
    }

    #[test]
    fn a_module_the_index_missed_is_private_and_reported() {
        let mut t = Tree::default();
        t.mods.insert("known".into(), Visibility::Public);
        let mut facts = Facts {
            items: vec![
                item("A", "known", "src/known.rs"),
                item("B", "ghost", "src/ghost.rs"),
                item("C", "", "src/lib.rs"),
            ],
            ..Facts::default()
        };
        t.resolve(&mut facts, true);
        let v: Vec<_> = facts.items.iter().map(|i| i.visibility).collect();
        assert_eq!(v, [Visibility::Public, Visibility::Private, Visibility::Public]);
        assert_eq!(facts.notes.len(), 1, "{:?}", facts.notes);
        assert!(facts.notes[0].contains("`ghost`") && facts.notes[0].contains("private"), "{:?}", facts.notes);
        assert_eq!(facts.unread_modules, ["ghost"]);
    }

    #[test]
    fn what_only_main_declares_is_the_binarys_unless_the_library_declares_it_too() {
        let mut t = Tree::default();
        t.bin_mods.extend(["cli".to_string(), "shared".to_string()]);
        // As the library files record it: `cli.rs` declares `mod args;`, `main.rs` returned early.
        t.lib_mods.extend(["shared".to_string(), "cli::args".to_string()]);
        t.mods.insert("shared".into(), Visibility::Public);
        t.mods.insert("cli::args".into(), Visibility::Public);
        let mut facts = Facts {
            items: vec![
                item("A", "cli", "src/cli.rs"),
                item("B", "cli::args", "src/cli/args.rs"),
                item("C", "shared", "src/shared.rs"),
            ],
            ..Facts::default()
        };
        t.resolve(&mut facts, true);
        let v: Vec<_> = facts.items.iter().map(|i| i.visibility).collect();
        assert_eq!(v, [Visibility::Crate, Visibility::Crate, Visibility::Public]);
        assert!(facts.notes.is_empty(), "{:?}", facts.notes);
    }

    #[test]
    fn a_re_export_of_a_module_the_index_missed_does_not_make_it_public() {
        let mut t = Tree::default();
        t.exports.push(Export {
            vis: Visibility::Public,
            module: String::new(),
            target: Target::Module("made".into()),
        });
        let mut facts = Facts { items: vec![item("A", "made", "src/lib.rs")], ..Facts::default() };
        t.resolve(&mut facts, true);
        assert_eq!(facts.items[0].visibility, Visibility::Private);
    }
}
