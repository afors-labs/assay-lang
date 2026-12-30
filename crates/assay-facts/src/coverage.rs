//! Coverage: how much of the code the spec speaks for (reference §1, §13).
//!
//! A spec is closed but not exhaustive, so code it doesn't mention isn't an error. The
//! binding reports it instead. Each type, trait and function of the code is one of:
//!
//! - **covered**: a name the spec declares is bound to it, as `rules` resolves names: a record,
//!   enum or component's type and its methods, an interface's trait with its implementations,
//!   a component bound to a module and all of that module, a store's row types, a sketch's
//!   function.
//! - **reached**: the spec doesn't name it, but covered code uses it, so the tests run it and
//!   `effects` lines follow calls into it.
//! - **not covered**: neither. What these do (the network, the database) the spec can't see.
//!
//! The spec's names that no code has yet are listed too: they are planned (`assay conform`
//! says what each lacks).

use crate::rules::{Code, Decl, Spec, SpecAt, Target};
use crate::*;
use std::collections::{BTreeSet, HashMap};

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Covered,
    Reached,
    NotCovered,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Covered => "covered",
            Status::Reached => "reached",
            Status::NotCovered => "not covered",
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    Type,
    Trait,
    Function,
}

/// A type, trait or function of the code, and whether the spec covers it.
#[derive(Serialize, Clone, Debug)]
pub struct Part {
    pub id: String,
    /// `ShardedInventory`, `ShardedInventory::reserve`, `shard`.
    pub name: String,
    pub kind: PartKind,
    pub module: String,
    pub at: Loc,
    /// As declared: `pub`, `pub(crate)` or private.
    pub visibility: Visibility,
    pub status: Status,
    /// Covered: the spec name that covers it. Reached: the covered code that first uses it.
    /// Not covered: other code that uses it (not covered either), if any.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// For a method, the [`Part::id`] of the type or trait it belongs to, if the code declares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// For a method of a trait implementation, the trait.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implements: Option<String>,
    /// What a function does, itself or through what it calls (`await` left out).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
}

/// A name the spec declares that no code has yet.
#[derive(Serialize, Clone, Debug)]
pub struct Missing {
    pub name: String,
    pub at: SpecAt,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Coverage {
    /// Types and traits, then functions, each in the order the code has them.
    pub parts: Vec<Part>,
    pub missing: Vec<Missing>,
    /// Modules the binding couldn't read ([`Facts::unread_modules`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unread_modules: Vec<String>,
}

impl Coverage {
    /// Whether `p` counts against the public minimum: it is `pub`, or its visibility is unknown
    /// because it sits in a module the binding couldn't read (unknown is not private: fail closed).
    fn counts_as_public(&self, p: &Part) -> bool {
        p.visibility == Visibility::Public
            || self
                .unread_modules
                .iter()
                .any(|m| p.module == *m || p.module.strip_prefix(m.as_str()).is_some_and(|r| r.starts_with("::")))
    }

    /// How many types and traits (`functions` false) or functions have each status.
    pub fn count(&self, functions: bool, status: Status) -> usize {
        self.parts.iter().filter(|p| (p.kind == PartKind::Function) == functions && p.status == status).count()
    }

    /// The public types, traits and functions (`pub`), and the share of them the spec covers or
    /// reaches, as a percentage. 100 when the code has none.
    pub fn public_percent(&self) -> (usize, usize, f64) {
        let public: Vec<&Part> = self.parts.iter().filter(|p| self.counts_as_public(p)).collect();
        let done = public.iter().filter(|p| p.status != Status::NotCovered).count();
        let pct = if public.is_empty() { 100.0 } else { done as f64 * 100.0 / public.len() as f64 };
        (done, public.len(), pct)
    }

    /// The public parts that are neither covered nor reached, in the order the code has them.
    pub fn uncovered_public(&self) -> Vec<&Part> {
        let mut v: Vec<&Part> =
            self.parts.iter().filter(|p| self.counts_as_public(p) && p.status == Status::NotCovered).collect();
        v.sort_by(|a, b| a.at.cmp(&b.at));
        v
    }
}

/// What the specs cover of the code. Several specs (projects) may bind the same code: a part
/// any of them covers is covered.
pub fn coverage(specs: &[&Spec], facts: &Facts) -> Coverage {
    let (items, fns) = (&facts.items, &facts.functions);
    // Covered parts, by index into `items` and `fns`, with the spec name that covers each.
    let mut item_by: Vec<Option<String>> = vec![None; items.len()];
    let mut fn_by: Vec<Option<String>> = vec![None; fns.len()];
    let item_ix: HashMap<&str, usize> = items.iter().enumerate().map(|(i, x)| (x.id.as_str(), i)).collect();
    // The item each method belongs to: the one its owner id names; with no id (the binding
    // couldn't resolve it), the owner's name, in its own module if there are two.
    let owner_of: Vec<Option<usize>> = fns
        .iter()
        .map(|f| {
            if let Some(id) = f.owner_id.as_deref() {
                return item_ix.get(id).copied();
            }
            let o = f.owner.as_deref()?;
            items
                .iter()
                .position(|i| i.name == o && i.module == f.module)
                .or_else(|| items.iter().position(|i| i.name == o))
        })
        .collect();
    let mut missing = Vec::new();
    let mut effects_of: Vec<Vec<String>> = Vec::new();
    for spec in specs {
        let code = Code::new(spec.binding.as_ref(), facts);
        if effects_of.is_empty() {
            effects_of = code.reach_all.iter().map(|m| m.keys().filter(|e| *e != "await").cloned().collect()).collect();
        }
        let entry = |name: &str| spec.binding.as_ref().and_then(|b| b.entry(name)).map(|e| e.kind.as_str());
        // Interfaces last: an implementation's method is its own type's first.
        let order = spec
            .declared
            .iter()
            .filter(|d| !matches!(d.kind, Decl::Interface))
            .chain(spec.declared.iter().filter(|d| matches!(d.kind, Decl::Interface)));
        for d in order {
            // Each name the declaration gives code, and that code: functions and item ids.
            let mut found: Vec<(String, Vec<usize>, BTreeSet<String>)> = Vec::new();
            match &d.kind {
                Decl::Type | Decl::Component => {
                    if let Ok(Target::Code { fns: f, ids, .. }) = code.component(&d.name) {
                        found.push((d.name.clone(), f, ids));
                    }
                }
                Decl::Subsystem => {
                    // Bound to a module, it is that module; otherwise its members say.
                    if entry(&d.name) == Some("module") {
                        if let Ok(Target::Code { fns: f, ids, .. }) = code.component(&d.name) {
                            found.push((d.name.clone(), f, ids));
                        }
                    } else {
                        continue;
                    }
                }
                Decl::Function => {
                    if entry(&d.name) == Some("function") {
                        if let Ok(Target::Code { fns: f, ids, .. }) = code.component(&d.name) {
                            found.push((d.name.clone(), f, ids));
                        }
                    } else {
                        let f: Vec<usize> = fns
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| f.owner.is_none() && f.name == d.name)
                            .map(|(i, _)| i)
                            .collect();
                        if !f.is_empty() {
                            found.push((d.name.clone(), f, BTreeSet::new()));
                        }
                    }
                }
                Decl::Interface => {
                    let t = code.bound_name(&d.name, "trait");
                    let ids: BTreeSet<String> = items
                        .iter()
                        .filter(|x| x.kind == CodeKind::Trait && x.name == t)
                        .map(|x| x.id.clone())
                        .collect();
                    if !ids.is_empty() {
                        let f = fns
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| {
                                f.implements.as_deref() == Some(t.as_str())
                                    || (f.implements.is_none() && f.owner.as_deref() == Some(t.as_str()))
                            })
                            .map(|(k, _)| k)
                            .collect();
                        found.push((d.name.clone(), f, ids));
                    }
                }
                Decl::Store(frames) => {
                    for fr in frames {
                        let row = format!("{}Row", pascal(fr));
                        let ids: BTreeSet<String> = items
                            .iter()
                            .filter(|x| x.kind == CodeKind::Type && x.name == row)
                            .map(|x| x.id.clone())
                            .collect();
                        let label = format!("{}.{fr}", d.name);
                        if ids.is_empty() {
                            missing.push(Missing { name: label, at: d.at.clone() });
                        } else {
                            found.push((label, Vec::new(), ids));
                        }
                    }
                }
            }
            if found.is_empty() && !matches!(d.kind, Decl::Store(_)) {
                missing.push(Missing { name: d.name.clone(), at: d.at.clone() });
            }
            for (label, f, ids) in found {
                for i in f {
                    fn_by[i].get_or_insert_with(|| label.clone());
                }
                for id in ids {
                    if let Some(&i) = item_ix.get(id.as_str()) {
                        item_by[i].get_or_insert_with(|| label.clone());
                    }
                }
            }
        }
    }
    // A covered type's or trait's methods are covered with it.
    for (k, o) in owner_of.iter().enumerate() {
        if let (None, Some(o)) = (&fn_by[k], o) {
            fn_by[k] = item_by[*o].clone();
        }
    }
    // Reached: what covered code refers to, and what that refers to, until nothing changes.
    // A type reached brings its methods: what they do is the covered code's business too.
    let fn_ix: HashMap<&str, usize> = fns.iter().enumerate().map(|(i, f)| (f.id.as_str(), i)).collect();
    let mut item_reached: Vec<Option<String>> = vec![None; items.len()];
    let mut fn_reached: Vec<Option<String>> = vec![None; fns.len()];
    let mut work: Vec<usize> = (0..fns.len()).filter(|&i| fn_by[i].is_some()).collect();
    let mut methods: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, o) in owner_of.iter().enumerate() {
        if let Some(o) = o {
            methods.entry(*o).or_default().push(k);
        }
    }
    while let Some(g) = work.pop() {
        let user = &fns[g].name;
        for r in &fns[g].refs {
            if let Some(&k) = fn_ix.get(r.to.as_str()) {
                if fn_by[k].is_none() && fn_reached[k].is_none() {
                    fn_reached[k] = Some(user.clone());
                    work.push(k);
                }
            } else if let Some(&i) = item_ix.get(r.to.as_str()) {
                if item_by[i].is_none() && item_reached[i].is_none() {
                    item_reached[i] = Some(user.clone());
                    for &k in methods.get(&i).into_iter().flatten() {
                        if fn_by[k].is_none() && fn_reached[k].is_none() {
                            fn_reached[k] = Some(user.clone());
                            work.push(k);
                        }
                    }
                }
            }
        }
    }
    // What isn't covered may still be used by other code that isn't: say by what.
    let mut item_user: Vec<Option<String>> = vec![None; items.len()];
    let mut fn_user: Vec<Option<String>> = vec![None; fns.len()];
    for f in fns {
        for r in &f.refs {
            if let Some(&k) = fn_ix.get(r.to.as_str()) {
                fn_user[k].get_or_insert_with(|| f.name.clone());
            } else if let Some(&i) = item_ix.get(r.to.as_str()) {
                item_user[i].get_or_insert_with(|| f.name.clone());
            }
        }
    }
    let status = |by: &Option<String>, reached: &Option<String>, user: &Option<String>| match (by, reached) {
        (Some(b), _) => (Status::Covered, b.clone()),
        (None, Some(u)) => (Status::Reached, u.clone()),
        _ => (Status::NotCovered, user.clone().unwrap_or_default()),
    };
    let mut parts = Vec::new();
    for (i, x) in items.iter().enumerate() {
        let (status, by) = status(&item_by[i], &item_reached[i], &item_user[i]);
        let kind = if x.kind == CodeKind::Trait { PartKind::Trait } else { PartKind::Type };
        // What its methods do, together.
        let mut effects: Vec<String> = methods
            .get(&i)
            .into_iter()
            .flatten()
            .flat_map(|&k| effects_of.get(k).cloned().unwrap_or_default())
            .collect();
        effects.sort();
        effects.dedup();
        parts.push(Part {
            id: x.id.clone(),
            name: x.name.clone(),
            kind,
            module: x.module.clone(),
            at: x.at.clone(),
            visibility: x.visibility,
            status,
            by,
            owner: None,
            implements: None,
            effects,
        });
    }
    for (k, f) in fns.iter().enumerate() {
        let (status, by) = status(&fn_by[k], &fn_reached[k], &fn_user[k]);
        parts.push(Part {
            id: f.id.clone(),
            name: f.name.clone(),
            kind: PartKind::Function,
            module: f.module.clone(),
            at: f.at.clone(),
            visibility: f.visibility,
            status,
            by,
            owner: owner_of[k].map(|o| items[o].id.clone()),
            implements: f.implements.clone(),
            effects: effects_of.get(k).cloned().unwrap_or_default(),
        });
    }
    missing.sort_by(|a, b| (&a.at.path, a.at.line, a.at.col).cmp(&(&b.at.path, b.at.line, b.at.col)));
    missing.dedup_by(|a, b| a.name == b.name);
    Coverage { parts, missing, unread_modules: facts.unread_modules.clone() }
}

/// `order_lines` as a type name: `OrderLines`.
fn pascal(s: &str) -> String {
    s.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|h| h.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::pascal;

    #[test]
    fn row_names() {
        assert_eq!(pascal("orders"), "Orders");
        assert_eq!(pascal("order_lines"), "OrderLines");
    }
}
