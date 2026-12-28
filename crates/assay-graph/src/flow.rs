//! Flows (reference §17): what happens to one thing as people use the screens. The thing is
//! whatever a `machine` is over (an order, a fulfilment). Each screen that holds it is a box
//! with the statuses it's shown in, and a line from one status to another is what somebody does.
//!
//! Nothing is written for it: it joins a view's `@when`, its actions' `@calls` and `@opens`,
//! the operations' `@to` and `@from`, and the machine. Where those leave something out (a step
//! no action takes, or where you are after an action), the flow says so with a `?`. A gap
//! isn't a finding, so it isn't red: red is only `L007` and `L011`, as `assay check` reports them.

use crate::contract_map::wide;
use crate::graph::{items, summary};
use crate::render::{esc, text_el, trunc, Svg};
use assay_check::analysis::*;
use assay_check::views::{self, Action};
use assay_syntax::ast::*;
use assay_syntax::Span;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Leads to a screen that holds the thing, or creates it.
    In,
    /// Statuses are drawn in it.
    Home,
    /// Also holds the thing.
    Side,
    /// Not a screen: the statuses none shows.
    Nowhere,
}

/// What an action does, as far as the thing is concerned.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Does {
    /// Changes its status.
    Moves,
    /// Is about it, and leaves the status alone.
    Keeps,
    /// Opens another screen.
    Opens,
    /// Calls something that isn't about its status.
    Other,
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    /// The screen's id, `/`, and the name.
    pub id: String,
    pub name: String,
    pub does: Does,
    /// The screen it opens, or the operation it calls.
    pub to: String,
    /// Its `@when`, as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// It calls something, and nothing says where you are afterwards.
    pub gap: bool,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct State {
    pub id: String,
    pub name: String,
    /// Actions offered in it whose operation is refused then (`L007`).
    pub refused: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct Screen {
    /// `view OrderDetails`.
    pub id: String,
    pub label: String,
    pub role: Role,
    pub states: Vec<State>,
    pub rows: Vec<Row>,
    /// Nothing opens it (`L011`).
    pub lost: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

/// A transition of the machine.
#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub from: String,
    pub to: String,
    /// The rows of the actions that take it. None: a gap.
    pub by: Vec<String>,
    /// Operations that could take it, when no screen offers one then.
    pub could: Vec<String>,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

/// A gap in the flow (`?`) with its source location, for clickable UI panels.
#[derive(Clone, Debug)]
pub struct FlowGap {
    pub label: String,
    pub detail: String,
    pub file: FileId,
    pub span: Span,
}

/// A reported finding in the flow (`✗`) with its source location, for clickable UI panels.
#[derive(Clone, Debug)]
pub struct FlowFinding {
    pub text: String,
    pub file: FileId,
    pub span: Span,
}

/// An action that opens one screen from another.
#[derive(Clone, Debug, Serialize)]
pub struct Open {
    pub from: String,
    pub to: String,
    pub by: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Flow {
    pub view: &'static str,
    /// The machine, with its package.
    pub id: String,
    /// What it's the flow of: `Order`.
    pub title: String,
    /// What the statuses are: `OrderStatus, db.Order.status`.
    pub about: String,
    pub screens: Vec<Screen>,
    pub steps: Vec<Step>,
    pub opens: Vec<Open>,
    #[serde(skip)]
    pub machine: ItemId,
    #[serde(skip)]
    pub states_of: ItemId,
}

impl Flow {
    fn screen(&self, id: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.id == id)
    }
    /// The screen a status is drawn in.
    fn home(&self, state: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.states.iter().any(|x| x.id == state))
    }
    /// An action by its row: `complete()` in its own screen, and `OrderReturn.send()` elsewhere.
    fn called(&self, row: &str, at: Option<&Screen>) -> String {
        let (screen, name) = row.rsplit_once('/').unwrap_or(("", row));
        match self.screen(screen) {
            Some(s) if at.is_none_or(|a| a.id != s.id) => format!("{}.{name}()", s.label),
            _ => format!("{name}()"),
        }
    }
    /// Why nobody can be seen to take a step.
    fn missing(&self, s: &Step) -> String {
        match s.could.as_slice() {
            [] => "no action on a screen does it".into(),
            ops => format!("{} could, but no screen offers it then", ops.join(" or ")),
        }
    }
    /// What the spec leaves out, a line each.
    pub fn gaps(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .steps
            .iter()
            .filter(|s| s.by.is_empty())
            .map(|s| format!("{} → {}: {}", bare(&s.from), bare(&s.to), self.missing(s)))
            .collect();
        for s in &self.screens {
            let names: Vec<String> = s.rows.iter().filter(|r| r.gap).map(|r| format!("{}()", r.name)).collect();
            if !names.is_empty() {
                v.push(format!("{}: where you are after {}", s.label, names.join(", ")));
            }
        }
        v
    }
    /// What the spec leaves out, with source locations for each gap.
    pub fn gap_items(&self) -> Vec<FlowGap> {
        let mut out: Vec<FlowGap> = self
            .steps
            .iter()
            .filter(|s| s.by.is_empty())
            .map(|s| FlowGap {
                label: format!("{} → {}", bare(&s.from), bare(&s.to)),
                detail: self.missing(s),
                file: s.file,
                span: s.span,
            })
            .collect();
        for s in &self.screens {
            for r in s.rows.iter().filter(|r| r.gap) {
                out.push(FlowGap {
                    label: format!("{}.{}()", s.label, r.name),
                    detail: format!("calls {}: the spec doesn't say where you are afterwards", r.to),
                    file: s.file,
                    span: r.span,
                });
            }
        }
        out
    }
    /// What `assay check` reports here: actions offered where they're refused, and screens
    /// nothing opens.
    pub fn findings(&self) -> Vec<String> {
        self.finding_items().into_iter().map(|f| f.text).collect()
    }
    /// Findings in this flow paired with their source locations.
    pub fn finding_items(&self) -> Vec<FlowFinding> {
        let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for s in self.screens.iter().flat_map(|s| &s.states) {
            for r in &s.refused {
                by.entry(r).or_default().push(&s.name);
            }
        }
        let mut out: Vec<FlowFinding> = by
            .into_iter()
            .map(|(r, at)| {
                let (screen_id, _) = r.rsplit_once('/').unwrap_or(("", r));
                let (file, span) = self
                    .screen(screen_id)
                    .map(|s| {
                        let span = s.rows.iter().find(|x| x.id == r).map_or(s.span, |x| x.span);
                        (s.file, span)
                    })
                    .unwrap_or((self.machine.file, Span::new(0, 0)));
                FlowFinding {
                    text: format!("✗ {}: L007 offered in {}, where it's refused", self.called(r, None), at.join(", ")),
                    file,
                    span,
                }
            })
            .collect();
        for s in self.screens.iter().filter(|s| s.lost) {
            out.push(FlowFinding {
                text: format!("✗ {}: L011 nothing opens it", s.label), file: s.file, span: s.span
            });
        }
        out
    }
}

/// A status's id without its kind.
fn bare(state: &str) -> &str {
    state.strip_prefix("state ").unwrap_or(state)
}

// ---------------------------------------------------------------- building

/// Whether a type is a record (or a row) with a field of the enum, or wraps one.
fn holds(an: &Analysis, t: &Ty, e: ItemId) -> bool {
    let field =
        |file: FileId, fs: &[Field]| fs.iter().any(|f| matches!(an.resolve_type(file, &f.ty), Ty::Enum(x) if x == e));
    match t {
        Ty::Option(x) | Ty::List(x) | Ty::Set(x) | Ty::Result(x, _) => holds(an, x, e),
        Ty::Record(id) => matches!(&an.item(*id).kind, ItemKind::Record { fields, .. } if field(id.file, fields)),
        Ty::Row(f) => {
            let (FrameRef::Item(id) | FrameRef::InStore(id, _)) = f;
            an.frame(*f).is_some_and(|fr| field(id.file, &fr.fields))
        }
        _ => false,
    }
}

/// A view with its actions, resolved once.
struct Seen<'a> {
    id: ItemId,
    name: &'a str,
    params: Vec<Ty>,
    calls: Vec<(&'a FnSig, Action)>,
    links: Vec<(&'a FnSig, views::Link)>,
}

/// Fast `(id, title)` summary of every flowable machine without constructing full screen/step
/// graphs or running view checks. Matches `flows(an)` IDs, titles, and order identically.
pub fn flow_summaries(an: &Analysis) -> Vec<(String, String)> {
    let view_ids = views::all_views(an);
    if view_ids.is_empty() {
        return Vec::new();
    }
    let all = items(an);
    let machines: Vec<(ItemId, &Name, Option<&Expr>, ItemId)> = all
        .iter()
        .filter_map(|&id| {
            let ItemKind::Machine { name, target, .. } = &an.item(id).kind else { return None };
            let Some(Sym::Item(e)) = an.resolve_name(id.file, &name.text) else { return None };
            matches!(an.item(e).kind, ItemKind::Enum { .. }).then_some((id, name, target.as_ref(), e))
        })
        .collect();
    if machines.is_empty() {
        return Vec::new();
    }
    let mut action_enums: BTreeSet<(u32, u32)> = BTreeSet::new();
    for &vid in &view_ids {
        let ItemKind::Iface { members, .. } = &an.item(vid).kind else { continue };
        let ctx = views::view_context(an, vid.file, vid);
        for m in members {
            let Member::Fn(f) = m else { continue };
            if let Some(Ok(a)) = views::action(an, vid.file, &ctx, f) {
                if let Some(e) = a.states.as_ref().and_then(|s| s.space.enum_id) {
                    action_enums.insert((e.file.0, e.idx));
                }
            }
        }
    }
    let mut out: Vec<(String, String, &str)> = Vec::new();
    for (machine, name, target, e) in machines {
        let relevant = action_enums.contains(&(e.file.0, e.idx))
            || view_ids.iter().any(|&vid| views::shown_in(an, vid, e).iter().any(|(_, s)| s.is_some()));
        if !relevant {
            continue;
        }
        let source = an.file(machine.file).text.as_str();
        let target_text = target.map(|t| source[t.span.range()].split_whitespace().collect::<String>());
        let title = target_text.as_deref().and_then(|t| t.rsplit('.').nth(1)).unwrap_or(&name.text).to_string();
        let id = format!("{}::{}", an.file(machine.file).package, name.text);
        out.push((id, title, name.text.as_str()));
    }
    let titles: Vec<String> = out.iter().map(|(_, t, _)| t.clone()).collect();
    out.into_iter()
        .map(|(id, mut title, enum_name)| {
            if titles.iter().filter(|t| **t == title).count() > 1 {
                title = format!("{title} ({enum_name})");
            }
            (id, title)
        })
        .collect()
}

/// The flow of every machine that some screen is about, in the order they're declared.
pub fn flows(an: &Analysis) -> Vec<Flow> {
    let all = items(an);
    let seen: Vec<Seen> = views::all_views(an)
        .into_iter()
        .filter_map(|id| {
            let ItemKind::Iface { name, members, .. } = &an.item(id).kind else { return None };
            let ctx = views::view_context(an, id.file, id);
            let fns = || members.iter().filter_map(|m| if let Member::Fn(f) = m { Some(f) } else { None });
            Some(Seen {
                id,
                name: &name.text,
                params: members
                    .iter()
                    .filter_map(|m| {
                        if let Member::Param { ty, .. } = m {
                            Some(an.resolve_type(id.file, ty))
                        } else {
                            None
                        }
                    })
                    .collect(),
                calls: fns().filter_map(|f| Some((f, views::action(an, id.file, &ctx, f)?.ok()?))).collect(),
                links: fns().filter_map(|f| Some((f, views::link(an, id.file, &ctx, f)?.ok()?))).collect(),
            })
        })
        .collect();
    if seen.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Flow> = all.iter().filter_map(|id| flow(an, &all, &seen, *id)).collect();
    // Two of one name are told apart by their enums.
    let names: Vec<String> = out.iter().map(|f| f.title.clone()).collect();
    for f in &mut out {
        if names.iter().filter(|n| **n == f.title).count() > 1 {
            f.title = format!("{} ({})", f.title, f.about.split(',').next().unwrap_or(""));
        }
    }
    out
}

fn flow(an: &Analysis, all: &[ItemId], seen: &[Seen], machine: ItemId) -> Option<Flow> {
    let ItemKind::Machine { name, target, transitions } = &an.item(machine).kind else { return None };
    let Some(Sym::Item(e)) = an.resolve_name(machine.file, &name.text) else { return None };
    let ItemKind::Enum { variants, .. } = &an.item(e).kind else { return None };
    let about = |a: &Action| a.states.as_ref().is_some_and(|s| s.space.enum_id == Some(e));
    let shown: Vec<Vec<(String, Option<bool>)>> = seen.iter().map(|v| views::shown_in(an, v.id, e)).collect();
    let decides = |i: usize| shown[i].iter().any(|(_, s)| s.is_some());
    let has: Vec<bool> = seen.iter().map(|v| v.params.iter().any(|t| holds(an, t, e))).collect();
    if !(0..seen.len()).any(|i| decides(i) || seen[i].calls.iter().any(|(_, a)| about(a))) {
        return None;
    }

    // Where each status is drawn: the screen that's only shown then, or the one that does most.
    let does = |i: usize| seen[i].calls.iter().filter(|(_, a)| about(a)).count();
    let home = |s: &str| {
        let can = |i: &usize| {
            has[*i] && (decides(*i) || does(*i) > 0) && shown[*i].iter().any(|(x, v)| x == s && *v != Some(false))
        };
        (0..seen.len()).filter(can).max_by_key(|i| (decides(*i), does(*i), usize::MAX - i))
    };
    let homes: Vec<Option<usize>> = variants.iter().map(|v| home(&v.name.text)).collect();

    let source = an.file(machine.file).text.as_str();
    let target = target.as_ref().map(|t| source[t.span.range()].split_whitespace().collect::<String>());
    let title = target.as_ref().and_then(|t| t.rsplit('.').nth(1)).unwrap_or(&name.text).to_string();
    let mut out = Flow {
        view: "flow",
        id: format!("{}::{}", an.file(machine.file).package, name.text),
        title,
        about: [Some(name.text.clone()), target].into_iter().flatten().collect::<Vec<_>>().join(", "),
        screens: Vec::new(),
        steps: Vec::new(),
        opens: Vec::new(),
        machine,
        states_of: e,
    };

    // ------------------------------------------------------------ screens
    // An interface with an operation about the thing: its own API.
    let api = |owner: ItemId| {
        an.ops(owner).iter().any(|(o, f)| views::op_states(an, *o, f).is_some_and(|s| s.enum_id == Some(e)))
    };
    let creates = |a: &Action| {
        let Some((o, f)) = a.op.as_ref().and_then(|op| an.find_op(a.owner, op)) else { return false };
        f.ret.as_ref().is_some_and(|t| holds(an, &an.resolve_type(o.file, t), e))
            && !f.params.iter().any(|p| holds(an, &an.resolve_type(o.file, &p.ty), e))
    };
    let mut ids: Vec<Option<String>> = vec![None; seen.len()];
    for (i, v) in seen.iter().enumerate() {
        let opens: Vec<&(&FnSig, views::Link)> =
            v.links.iter().filter(|(_, l)| seen.iter().zip(&has).any(|(t, h)| *h && t.id == l.target)).collect();
        let role = if homes.contains(&Some(i)) {
            Role::Home
        } else if has[i] {
            Role::Side
        } else {
            Role::In
        };
        let mut rows: Vec<Row> = Vec::new();
        let when = |f: &FnSig| {
            let ws: Vec<String> = f
                .attrs
                .iter()
                .filter(|a| a.name.text == "when")
                .filter_map(|a| a.args.as_ref()?.first())
                .map(|a| an.file(v.id.file).text[a.value.span.range()].split_whitespace().collect::<Vec<_>>().join(" "))
                .collect();
            (!ws.is_empty()).then(|| ws.join(" and "))
        };
        let row = |f: &FnSig, does: Does, to: String, gap: bool| Row {
            id: String::new(),
            name: f.name.text.clone(),
            does,
            to,
            when: when(f),
            gap,
            span: f.span,
        };
        for (f, a) in &v.calls {
            let kind = match &a.states {
                Some(s) if s.space.enum_id == Some(e) => {
                    if s.space.to.is_empty() {
                        Does::Keeps
                    } else {
                        Does::Moves
                    }
                }
                _ => Does::Other,
            };
            // Of a screen that doesn't hold it, only what's about it.
            let mine = kind != Does::Other || creates(a) || (a.op.is_none() && !opens.is_empty() && api(a.owner));
            if role != Role::In || mine {
                let to = format!(
                    "{}{}",
                    an.item(a.owner).kind.name().map(|n| n.text.as_str()).unwrap_or(""),
                    a.op.as_ref().map(|o| format!(".{o}")).unwrap_or_default()
                );
                rows.push(row(f, kind, to, role != Role::Home));
            }
        }
        for (f, l) in &opens {
            let to = an.item(l.target).kind.name().map(|n| n.text.clone()).unwrap_or_default();
            rows.push(row(f, Does::Opens, to, false));
        }
        if role == Role::In && rows.is_empty() {
            continue;
        }
        rows.sort_by_key(|r| r.span.start);
        let mut id = format!("view {}", v.name);
        if out.screen(&id).is_some() {
            id = format!("view {}::{}", an.file(v.id.file).package, v.name);
        }
        for r in &mut rows {
            r.id = format!("{id}/{}", r.name);
        }
        let mut found = Vec::new();
        views::check(an, v.id.file, v.id, &mut found);
        ids[i] = Some(id.clone());
        out.screens.push(Screen {
            id,
            label: v.name.to_string(),
            role,
            states: Vec::new(),
            rows,
            lost: found.iter().any(|d| d.code == "L011"),
            doc: summary(&an.item(v.id).doc),
            file: v.id.file,
            span: an.item(v.id).span,
        });
    }
    for (v, h) in variants.iter().zip(&homes) {
        let s = v.name.text.as_str();
        let refused = seen.iter().zip(&ids).flat_map(|(x, id)| x.calls.iter().map(move |(_, a)| (id, a)));
        let refused = refused.filter_map(|(id, a)| {
            a.states
                .as_ref()
                .filter(|st| about(a) && st.decided && !st.offered.is_empty() && st.bad.iter().any(|b| b == s))?;
            Some(format!("{}/{}", id.as_ref()?, a.name))
        });
        let state = State {
            id: format!("state {s}"),
            name: s.into(),
            refused: refused.collect(),
            doc: summary(&v.doc),
            file: e.file,
            span: v.name.span,
        };
        let at = match h.and_then(|i| ids[i].clone()) {
            Some(id) => id,
            None => {
                if out.screen("nowhere").is_none() {
                    out.screens.push(Screen {
                        id: "nowhere".into(),
                        label: "On no screen".into(),
                        role: Role::Nowhere,
                        states: Vec::new(),
                        rows: Vec::new(),
                        lost: false,
                        doc: None,
                        file: e.file,
                        span: an.item(e).span,
                    });
                }
                "nowhere".into()
            }
        };
        if let Some(x) = out.screens.iter_mut().find(|x| x.id == at) {
            x.states.push(state);
        }
    }

    // ------------------------------------------------------------ steps
    let ops: Vec<(String, views::StateSpace)> = all
        .iter()
        .filter(|id| matches!(&an.item(**id).kind, ItemKind::Iface { kind, .. } if !matches!(kind, IfaceKind::View | IfaceKind::Component)))
        .flat_map(|id| an.ops(*id).into_iter().filter(move |(o, _)| o == id))
        .filter_map(|(o, f)| {
            let st = views::op_states(an, o, f).filter(|s| s.enum_id == Some(e))?;
            Some((format!("{}.{}", an.item(o).kind.name()?.text, f.name.text), st))
        })
        .collect();
    let takes =
        |st: &views::StateSpace, a: &str, b: &str| st.to.iter().any(|x| x == b) && st.allowed.iter().any(|x| x == a);
    for t in transitions {
        for to in &t.to {
            let (a, b) = (t.from.text.as_str(), to.text.as_str());
            if out.steps.iter().any(|s| bare(&s.from) == a && bare(&s.to) == b)
                || out.home(&format!("state {a}")).is_none()
                || out.home(&format!("state {b}")).is_none()
            {
                continue;
            }
            let mut by = Vec::new();
            for (v, id) in seen.iter().zip(&ids) {
                let Some(id) = id else { continue };
                for (_, x) in &v.calls {
                    if x.states.as_ref().is_some_and(|st| {
                        st.space.enum_id == Some(e) && takes(&st.space, a, b) && st.offered.iter().any(|o| o == a)
                    }) {
                        by.push(format!("{id}/{}", x.name));
                    }
                }
            }
            let could = if by.is_empty() {
                ops.iter().filter(|(_, st)| takes(st, a, b)).map(|(n, _)| n.clone()).collect()
            } else {
                Vec::new()
            };
            out.steps.push(Step {
                from: format!("state {a}"),
                to: format!("state {b}"),
                by,
                could,
                file: machine.file,
                span: to.span,
            });
        }
    }
    for (v, id) in seen.iter().zip(&ids) {
        let Some(from) = id else { continue };
        for (f, l) in &v.links {
            let to = seen.iter().position(|x| x.id == l.target).filter(|i| has[*i]).and_then(|i| ids[i].clone());
            if let Some(to) = to.filter(|t| t != from) {
                out.opens.push(Open { from: from.clone(), to, by: format!("{from}/{}", f.name.text) });
            }
        }
    }
    // Ways in, then homes in the order the thing gets to them, then the rest.
    let rank = ranks(&out);
    let first = |s: &Screen| s.states.iter().filter_map(|x| rank.get(x.id.as_str()).copied()).min().unwrap_or(0);
    let keys: BTreeMap<String, (usize, usize)> = out
        .screens
        .iter()
        .map(|s| {
            (
                s.id.clone(),
                match s.role {
                    Role::In => (0, 0),
                    Role::Home => (1, first(s)),
                    Role::Nowhere => (2, 0),
                    Role::Side => (3, usize::from(s.lost)),
                },
            )
        })
        .collect();
    out.screens.sort_by_key(|s| keys[&s.id]);
    Some(out)
}

/// The steps without those that close a loop: of a loop, the line back to the status declared
/// earlier is left out.
fn forward(f: &Flow) -> Vec<(&str, &str, bool)> {
    let order: Vec<&str> = f.screens.iter().flat_map(|s| &s.states).map(|s| s.id.as_str()).collect();
    let span = |id: &str| f.screens.iter().flat_map(|s| &s.states).find(|s| s.id == id).map_or(0, |s| s.span.start);
    let reaches = |from: &str, to: &str| {
        let (mut seen, mut todo) = (BTreeSet::new(), vec![from]);
        while let Some(x) = todo.pop() {
            if x == to {
                return true;
            }
            if seen.insert(x) {
                todo.extend(f.steps.iter().filter(|s| s.from == x && s.to != x).map(|s| s.to.as_str()));
            }
        }
        false
    };
    f.steps
        .iter()
        .filter(|s| s.from != s.to && order.contains(&s.from.as_str()))
        .filter(|s| span(&s.to) > span(&s.from) || !reaches(&s.to, &s.from))
        .map(|s| (s.from.as_str(), s.to.as_str(), !s.by.is_empty()))
        .collect()
}

/// How many steps in each status is, by the longest way there.
fn ranks(f: &Flow) -> BTreeMap<String, usize> {
    let edges = forward(f);
    let mut rank: BTreeMap<String, usize> =
        f.screens.iter().flat_map(|s| &s.states).map(|s| (s.id.clone(), 0)).collect();
    for _ in 0..rank.len() {
        for (a, b, _) in &edges {
            let r = rank[*a] + 1;
            if rank[*b] < r {
                rank.insert(b.to_string(), r);
            }
        }
    }
    rank
}

/// The flow somebody looking at `offset` in `file` most likely means: of the machine or enum
/// they're in, or of what the screen they're in is for. Else one this file is part of.
pub fn pick(an: &Analysis, flows: &[Flow], file: FileId, offset: Option<usize>) -> Option<usize> {
    let at = offset.and_then(|o| an.item_at(file, o));
    let of = |f: &Flow, role: Option<Role>| {
        f.screens.iter().any(|s| {
            at.is_some_and(|id| s.file == id.file && s.span == an.item(id).span) && role.is_none_or(|r| r == s.role)
        })
    };
    flows
        .iter()
        .position(|f| at.is_some_and(|id| id == f.machine || id == f.states_of))
        .or_else(|| flows.iter().position(|f| of(f, Some(Role::Home))))
        .or_else(|| flows.iter().position(|f| of(f, None)))
        .or_else(|| flows.iter().position(|f| f.machine.file == file || f.screens.iter().any(|s| s.file == file)))
        .or((!flows.is_empty()).then_some(0))
}

// ---------------------------------------------------------------- text

pub fn text(f: &Flow) -> String {
    let mut o = format!("Flow of {}   {}\n", f.title, f.about);
    let when = |r: &Row| r.when.as_ref().map(|w| format!(" [{w}]")).unwrap_or_default();
    let line = |r: &Row| match r.does {
        Does::Opens => format!("{}(){} → opens {}", r.name, when(r), r.to),
        _ => format!(
            "{}(){} calls {}{}",
            r.name,
            when(r),
            r.to,
            if r.gap { " → ? the spec doesn't say where next" } else { "" }
        ),
    };
    for s in &f.screens {
        let by: Vec<String> = f
            .opens
            .iter()
            .filter(|l| l.to == s.id)
            .map(|l| {
                format!(
                    "{}.{}",
                    f.screen(&l.from).map(|x| x.label.as_str()).unwrap_or(""),
                    l.by.rsplit('/').next().unwrap_or("")
                )
            })
            .collect();
        let _ = writeln!(
            o,
            "\n{}{}",
            s.label,
            match s.role {
                Role::In => "   way in",
                Role::Nowhere => "   no screen shows these",
                _ if s.lost => "   ✗ nothing opens it",
                _ => "",
            }
        );
        if !by.is_empty() {
            let _ = writeln!(o, "  opened by: {}", by.join(", "));
        }
        for st in &s.states {
            let _ = writeln!(o, "  {}", st.name);
            // Each action once, with everywhere it can lead.
            let mine: Vec<&Step> = f.steps.iter().filter(|x| x.from == st.id).collect();
            let mut told: Vec<&String> = Vec::new();
            for r in mine.iter().flat_map(|x| &x.by) {
                if told.contains(&r) {
                    continue;
                }
                told.push(r);
                let to: Vec<String> = mine
                    .iter()
                    .filter(|x| x.by.contains(r))
                    .map(|x| match f.home(&x.to) {
                        Some(h) if h.id != s.id && h.role == Role::Home => format!("{} on {}", bare(&x.to), h.label),
                        _ => bare(&x.to).to_string(),
                    })
                    .collect();
                let _ = writeln!(o, "    {} → {}", f.called(r, Some(s)), to.join(" or "));
            }
            for x in mine.iter().filter(|x| x.by.is_empty()) {
                let _ = writeln!(o, "    ? → {}: {}", bare(&x.to), f.missing(x));
            }
            for r in &st.refused {
                let _ = writeln!(o, "    ✗ {} is offered, but refused", f.called(r, Some(s)));
            }
        }
        if s.role == Role::Home {
            for r in s.rows.iter().filter(|r| r.does == Does::Opens) {
                let _ = writeln!(o, "  {}", line(r));
            }
            for (k, what) in [(Does::Keeps, "status stays the same"), (Does::Other, "not about its status")] {
                let names: Vec<String> =
                    s.rows.iter().filter(|r| r.does == k).map(|r| format!("{}()", r.name)).collect();
                if !names.is_empty() {
                    let _ = writeln!(o, "  {what}: {}", names.join(", "));
                }
            }
        } else {
            for r in &s.rows {
                let _ = writeln!(o, "  {}", line(r));
            }
        }
    }
    let gaps = f.gaps();
    if !gaps.is_empty() {
        let _ = writeln!(o, "\nThe spec doesn't say ({})", gaps.len());
        for g in gaps {
            let _ = writeln!(o, "  {g}");
        }
    }
    let found = f.findings();
    if !found.is_empty() {
        o.push('\n');
        for x in found {
            let _ = writeln!(o, "{x}");
        }
    }
    o
}

pub fn json(fs: &[Flow]) -> String {
    serde_json::to_string_pretty(fs).unwrap_or_default() + "\n"
}

// ---------------------------------------------------------------- drawing

/// Styles a flow adds to the shared ones. A gap has a colour of its own, which a page may set:
/// it's no finding, so never the red of one.
const FLOW_STYLE: &str = ".f-frame{fill:var(--band);stroke:var(--line);stroke-width:1.2}.f-frame.none{fill:none;stroke-dasharray:5 3}.f-state{fill:var(--surface);stroke:var(--accent);stroke-width:1.4}\
.a-r{fill:var(--ink);font:11px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}.a-r.a-bad{fill:var(--bad)}.a-rowhit{fill:transparent}\
.a-e.gap{stroke:var(--gap,#b8800f);stroke-dasharray:5 4}.f-q{fill:var(--surface);stroke:var(--gap,#b8800f);stroke-width:1.2}.f-qt{fill:var(--gap,#b8800f);font:700 10.5px ui-sans-serif,system-ui,sans-serif}.f-ar{fill:var(--gap,#b8800f)}";

const PAD: f64 = 14.0;
const ROW: f64 = 17.0;
/// Between two rows of statuses: room for the lines that cross, and their labels.
const ROWS: f64 = 104.0;
/// Heads the actions of a screen that leave the status alone.
const STAYS: &str = "Status stays the same";
/// Between two lines that arc over the same statuses.
const ARC: f64 = 23.0;

/// Where a home's statuses go: the longest run of steps people take along the top, and every
/// other status below it, under what it's linked to.
fn place(states: &[&str], edges: &[(&str, &str, bool)]) -> Vec<(usize, usize)> {
    let n = states.len();
    let at = |s: &str| states.iter().position(|x| *x == s);
    let within: Vec<(usize, usize, bool)> = edges.iter().filter_map(|(a, b, t)| Some((at(a)?, at(b)?, *t))).collect();
    let taken = within.iter().any(|e| e.2);
    // The longest way on from each status, over steps someone takes (or any, if nobody does).
    let run: Vec<&(usize, usize, bool)> = within.iter().filter(|e| e.2 || !taken).collect();
    let mut len = vec![0usize; n];
    for _ in 0..n {
        for (a, b, _) in &run {
            len[*a] = len[*a].max(len[*b] + 1);
        }
    }
    let mut spine = Vec::new();
    let mut cur = (0..n).max_by_key(|i| (len[*i], n - i));
    while let Some(i) = cur {
        spine.push(i);
        cur = run.iter().filter(|(a, b, _)| *a == i && len[*b] + 1 == len[i]).map(|e| e.1).min();
    }
    let mut pos: Vec<Option<(usize, usize)>> = vec![None; n];
    for (c, i) in spine.iter().enumerate() {
        pos[*i] = Some((c, 0));
    }
    let mut rank = vec![0usize; n];
    for _ in 0..n {
        for (a, b, _) in &within {
            rank[*b] = rank[*b].max(rank[*a] + 1);
        }
    }
    let mut rest: Vec<usize> = (0..n).filter(|i| pos[*i].is_none()).collect();
    rest.sort_by_key(|i| (rank[*i], *i));
    let wide = spine.len().max(rest.len().min(spine.len() + 1)).max(1);
    for i in rest {
        let near: Vec<usize> = within
            .iter()
            .filter_map(|(a, b, _)| {
                if *a == i {
                    pos[*b]
                } else if *b == i {
                    pos[*a]
                } else {
                    None
                }
            })
            .map(|p| p.0)
            .collect();
        let want = if near.is_empty() { 0.0 } else { near.iter().sum::<usize>() as f64 / near.len() as f64 };
        let mut r = 1;
        pos[i] = loop {
            let free = (0..wide).filter(|c| !pos.contains(&Some((*c, r)))).min_by(|a, b| {
                let far = |c: usize| (c as f64 - want).abs();
                far(*a).total_cmp(&far(*b)).then(b.cmp(a))
            });
            match free {
                Some(c) => break Some((c, r)),
                None => r += 1,
            }
        };
    }
    pos.into_iter().map(|p| p.unwrap_or((0, 0))).collect()
}

#[derive(Clone, Copy, Default)]
struct Box_ {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Box_ {
    fn right(self) -> f64 {
        self.x + self.w
    }
    fn bottom(self) -> f64 {
        self.y + self.h
    }
    fn mid(self) -> f64 {
        self.x + self.w / 2.0
    }
}

/// What's written on lines, kept from covering each other.
#[derive(Default)]
struct Labels {
    out: String,
    taken: Vec<(f64, f64, f64, f64)>,
}

impl Labels {
    fn free(&self, x: f64, y: f64, w: f64) -> bool {
        let (a, b, c, d) = (x - w / 2.0 - 3.0, y - 9.0, x + w / 2.0 + 3.0, y + 9.0);
        !self.taken.iter().any(|(p, q, r, s)| a < *r && c > *p && b < *s && d > *q)
    }
    /// The first of `spots` with room, or the first.
    fn spot(&mut self, spots: &[(f64, f64)], w: f64) -> (f64, f64) {
        let (x, y) = spots.iter().copied().find(|(x, y)| self.free(*x, *y, w)).unwrap_or(spots[0]);
        self.taken.push((x - w / 2.0 - 3.0, y - 9.0, x + w / 2.0 + 3.0, y + 9.0));
        (x, y)
    }
    fn say(&mut self, spots: &[(f64, f64)], s: &str, data: &str, tip: &str) {
        let (x, y) = self.spot(spots, wide(s, "a-r"));
        let _ = write!(self.out, "<g class=\"fg-e\" {data}><title>{}</title>", esc(tip));
        text_el(&mut self.out, x, y + 4.0, "a-r a-halo", "middle", s);
        self.out.push_str("</g>");
    }
    fn ask(&mut self, spots: &[(f64, f64)], data: &str, tip: &str) {
        let (x, y) = self.spot(spots, 16.0);
        let _ = write!(self.out, "<g class=\"fg-e\" {data}><title>{}</title><circle class=\"f-q\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"8\"/><text class=\"f-qt\" x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\">?</text></g>", esc(tip), y + 3.8);
    }
}

/// Splits words into lines no wider than `w`.
fn lines_of<'a>(words: &[(&'a str, String)], w: f64) -> Vec<Vec<(&'a str, String)>> {
    let mut out: Vec<Vec<(&str, String)>> = vec![Vec::new()];
    let mut x = 0.0;
    for (id, s) in words {
        let need = wide(s, "a-r") + 8.0;
        if x + need > w && x > 0.0 {
            out.push(Vec::new());
            x = 0.0;
        }
        x += need;
        out.last_mut().expect("one line").push((id, s.clone()));
    }
    out
}

/// The flow as SVG, with the marks an editor follows in a contract map: a screen or a status is
/// a `<g class="fg-n" data-id>`, an action a `<g class="fg-r" data-row>`, and a step a `<path
/// class="fg-e" data-from data-to data-from-row>`.
pub fn svg(f: &Flow, standalone: bool) -> String {
    let mut s = Svg::new();
    let homes: Vec<&Screen> = f.screens.iter().filter(|x| matches!(x.role, Role::Home | Role::Nowhere)).collect();
    let ins: Vec<&Screen> = f.screens.iter().filter(|x| x.role == Role::In).collect();
    let sides: Vec<&Screen> = f.screens.iter().filter(|x| x.role == Role::Side).collect();
    let edges = forward(f);
    let step_text = |x: &Step| {
        let at = f.home(&x.from);
        let names: Vec<String> = x.by.iter().map(|r| f.called(r, at)).collect();
        match names.as_slice() {
            [a] => a.clone(),
            [a, b] => format!("{a}, {b}"),
            [a, rest @ ..] => format!("{a} +{}", rest.len()),
            [] => String::new(),
        }
    };

    // ------------------------------------------------------------ the grid
    // Every status has a column and a row; a home has columns of its own.
    let mut cell: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut cols = 0;
    for h in &homes {
        let names: Vec<&str> = h.states.iter().map(|x| x.id.as_str()).collect();
        let ps = place(&names, &edges);
        let wide = ps.iter().map(|p| p.0 + 1).max().unwrap_or(1);
        for (n, p) in names.iter().zip(&ps) {
            cell.insert(n, (cols + p.0, p.1));
        }
        spans.push((cols, cols + wide - 1));
        cols += wide;
    }
    let states: Vec<(&Screen, &State)> = homes.iter().flat_map(|h| h.states.iter().map(move |x| (*h, x))).collect();
    let refused = |h: &Screen, x: &State| -> Vec<String> {
        let mut v: Vec<String> = x.refused.iter().take(4).map(|r| format!("✗ {}", f.called(r, Some(h)))).collect();
        if x.refused.len() > 4 {
            v.push(format!("✗ +{}", x.refused.len() - 4));
        }
        v
    };
    let size = |h: &Screen, x: &State| {
        let red = refused(h, x);
        let w = red.iter().map(|r| wide(r, "a-r")).fold(wide(&x.name, "a-t a-b"), f64::max) + 30.0;
        (w.max(96.0), 32.0 + if red.is_empty() { 0.0 } else { red.len() as f64 * 14.0 + 4.0 })
    };
    let mut cw = vec![0.0f64; cols];
    for (h, x) in &states {
        let c = cell[x.id.as_str()].0;
        cw[c] = cw[c].max(size(h, x).0);
    }
    // A step along a row between neighbours is a straight line; its label sets the gap.
    let beside = |x: &Step| {
        let (a, b) = (cell[x.from.as_str()], cell[x.to.as_str()]);
        a.1 == b.1 && a.0.abs_diff(b.0) == 1
    };
    let mut gap = vec![48.0f64; cols.saturating_sub(1)];
    for x in f.steps.iter().filter(|x| beside(x)) {
        let c = cell[x.from.as_str()].0.min(cell[x.to.as_str()].0);
        gap[c] = gap[c].max(wide(&step_text(x), "a-r") + 36.0);
    }
    for w in spans.windows(2) {
        gap[w[0].1] += 2.0 * PAD + 12.0;
    }
    // A home is at least as wide as its name and what its foot says.
    for (h, (a, b)) in homes.iter().zip(&spans) {
        let keeps = h.rows.iter().any(|r| r.does == Does::Keeps);
        let need = wide(&h.label, "a-t a-b").max(if keeps { wide(STAYS, "a-s") + 4.0 } else { 0.0 });
        let have: f64 = cw[*a..=*b].iter().sum::<f64>() + gap[*a..*b].iter().sum::<f64>();
        cw[*b] += (need - have).max(0.0);
    }

    // ------------------------------------------------------------ ways in
    let right = |r: &Row| if r.does == Does::Opens { format!("→ {}", r.to) } else { r.to.clone() };
    let listed = |x: &Screen| {
        let rows =
            x.rows.iter().map(|r| wide(&r.name, "a-r") + 14.0 + 16.0 + wide(&right(r), "a-s")).fold(0.0, f64::max);
        (rows.max(wide(&x.label, "a-t a-b") + if x.lost { 110.0 } else { 0.0 }) + 2.0 * PAD).clamp(150.0, 340.0)
    };
    let in_w = ins.iter().map(|x| listed(x)).fold(0.0, f64::max);
    // Lines that turn beside them do so past what a gap says there.
    let turn = if ins.iter().any(|x| x.rows.iter().any(|r| r.gap)) { 104.0 } else { 8.0 };
    let is_home = |id: &str| homes.iter().position(|h| h.id == id);
    // Lines between screens that aren't neighbours go over the top.
    let over: Vec<&Open> = f
        .opens
        .iter()
        .filter(|o| {
            is_home(&o.to).is_some_and(|b| is_home(&o.from).is_some() || (b > 0 && ins.iter().any(|x| x.id == o.from)))
        })
        .collect();
    let mut x = 16.0;
    if !ins.is_empty() {
        x += in_w + turn + 24.0 + (over.len() as f64 * 6.0).max(32.0);
    }
    let mut cx = Vec::new();
    x += PAD;
    for (c, w) in cw.iter().enumerate() {
        cx.push(x);
        x += w + gap.get(c).copied().unwrap_or(PAD);
    }
    let mut width = x + 16.0;

    // ------------------------------------------------------------ rows
    let top = 16.0 + if over.is_empty() { 0.0 } else { over.len() as f64 * 12.0 + 8.0 };
    // Arcs over a row, the shortest lowest, each in a lane with room.
    let mut arcs: Vec<(usize, usize, usize, usize)> = Vec::new(); // (row, left, right, step)
    for (k, x) in f.steps.iter().enumerate() {
        let (a, b) = (cell[x.from.as_str()], cell[x.to.as_str()]);
        if a.1 == b.1 && a.0.abs_diff(b.0) > 1 {
            arcs.push((a.1, a.0.min(b.0), a.0.max(b.0), k));
        }
    }
    arcs.sort_by_key(|a| (a.0, a.2 - a.1, a.3));
    let mut lane: BTreeMap<usize, usize> = BTreeMap::new();
    let mut lanes: Vec<(usize, usize, usize, usize)> = Vec::new(); // (row, lane, left, right)
    for (r, a, b, k) in &arcs {
        let l =
            (0..).find(|l| !lanes.iter().any(|(r2, l2, a2, b2)| r2 == r && l2 == l && a < b2 && b > a2)).unwrap_or(0);
        lanes.push((*r, l, *a, *b));
        lane.insert(*k, l);
    }
    let loops = |r: usize| f.steps.iter().any(|x| x.from == x.to && cell[x.from.as_str()].1 == r);
    let rows = cell.values().map(|p| p.1 + 1).max().unwrap_or(0);
    let over_row = |r: usize| {
        let n = lanes.iter().filter(|l| l.0 == r).map(|l| l.1 + 1).max().unwrap_or(0);
        (if loops(r) { 34.0 } else { 0.0 }) + if n > 0 { 24.0 + (n - 1) as f64 * ARC } else { 0.0 }
    };
    let mut ry = Vec::new();
    let mut y = top + 40.0;
    for r in 0..rows {
        let above = over_row(r);
        y += above + if above > 0.0 { 10.0 } else { 0.0 };
        ry.push(y);
        let h =
            states.iter().filter(|(_, x)| cell[x.id.as_str()].1 == r).map(|(h, x)| size(h, x).1).fold(0.0, f64::max);
        y += h + if r + 1 < rows { ROWS } else { 0.0 };
    }
    let mut at: BTreeMap<&str, Box_> = BTreeMap::new();
    for (h, x) in &states {
        let (c, r) = cell[x.id.as_str()];
        let (w, hh) = size(h, x);
        at.insert(&x.id, Box_ { x: cx[c] + (cw[c] - w) / 2.0, y: ry[r], w, h: hh });
    }

    let mut drawn = String::new();
    let tip_of = |r: &Row| {
        let mut t = format!("{}() {} {}", r.name, if r.does == Does::Opens { "opens" } else { "calls" }, r.to);
        if let Some(w) = &r.when {
            let _ = write!(t, "\nwhen {w}");
        }
        if r.gap {
            t.push_str("\nThe spec doesn't say where you are afterwards");
        }
        t
    };
    let open_g = |out: &mut String, x: &Screen, b: Box_| {
        let mut tip = format!("view {}", x.label);
        if x.role == Role::Nowhere {
            tip = "No screen shows these".into();
        }
        if let Some(d) = &x.doc {
            let _ = write!(tip, "\n{d}");
        }
        let class = match x.role {
            Role::Nowhere => " none",
            _ if x.lost => " bad",
            _ => "",
        };
        let _ = write!(out, "<g class=\"fg-n\" data-id=\"{}\"><title>{}</title><rect class=\"a-node f-frame{class}\"{} x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\"/>", esc(&x.id), esc(&tip), if x.lost { " style=\"stroke:var(--bad)\"" } else { "" }, b.x, b.y, b.w, b.h);
        text_el(out, b.x + PAD, b.y + 21.0, "a-t a-b", "start", &trunc(&x.label, ((b.w - 2.0 * PAD) / 7.0) as usize));
        if x.lost {
            text_el(out, b.right() - PAD, b.y + 21.0, "a-s a-bad", "end", "✗ nothing opens it");
        }
    };
    // A box that lists its actions. Says how high each is.
    let mut row_y: BTreeMap<&str, f64> = BTreeMap::new();
    let mut boxes: BTreeMap<&str, Box_> = BTreeMap::new();

    // ------------------------------------------------------------ homes
    for (h, (a, b)) in homes.iter().zip(&spans) {
        let left = cx[*a] - PAD;
        let right = cx[*b] + cw[*b] + PAD;
        let foot = h.states.iter().map(|x| at[x.id.as_str()].bottom()).fold(top + 60.0, f64::max);
        let mut words: Vec<Vec<(&str, String)>> = Vec::new();
        let keeps: Vec<(&str, String)> =
            h.rows.iter().filter(|r| r.does == Does::Keeps).map(|r| (r.id.as_str(), format!("{}()", r.name))).collect();
        let others = h.rows.iter().filter(|r| r.does == Does::Other).count();
        let w = right - left;
        if !keeps.is_empty() {
            words = lines_of(&keeps, w - 2.0 * PAD);
        }
        let mut lines = String::new();
        let mut fy = foot + 24.0;
        if !keeps.is_empty() {
            text_el(&mut lines, left + PAD, fy, "a-s", "start", STAYS);
            fy += 16.0;
        }
        for l in &words {
            let mut wx = left + PAD;
            for (id, t) in l {
                let r = h.rows.iter().find(|r| r.id == *id).expect("its own row");
                let tw = wide(t, "a-r");
                let _ = write!(lines, "<g class=\"fg-r\" data-row=\"{}\"><title>{}</title><rect class=\"a-rowhit\" x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"15\"/>", esc(id), esc(&tip_of(r)), wx - 3.0, fy - 11.0, tw + 6.0);
                text_el(&mut lines, wx, fy, "a-r", "start", t);
                lines.push_str("</g>");
                wx += tw + 8.0;
            }
            fy += 16.0;
        }
        if others > 0 {
            let names: Vec<String> =
                h.rows.iter().filter(|r| r.does == Does::Other).map(|r| format!("{}()", r.name)).collect();
            let _ = write!(lines, "<g><title>{}</title>", esc(&names.join("\n")));
            text_el(&mut lines, left + PAD, fy, "a-s", "start", &format!("+{others} not about its status"));
            lines.push_str("</g>");
            fy += 16.0;
        }
        let b = Box_ { x: left, y: top, w, h: (fy - 6.0 - top).max(foot + PAD - top) };
        boxes.insert(&h.id, b);
        open_g(&mut drawn, h, b);
        drawn.push_str(&lines);
        drawn.push_str("</g>");
    }
    let home_foot = boxes.values().map(|b| b.bottom()).fold(top, f64::max);

    let listing = |out: &mut String, x: &'_ Screen, b: Box_| -> Vec<(String, f64)> {
        let mut ys = Vec::new();
        open_g(out, x, b);
        for (k, r) in x.rows.iter().enumerate() {
            let ry = b.y + 32.0 + k as f64 * ROW;
            let _ = write!(out, "<g class=\"fg-r\" data-row=\"{}\"><title>{}</title><rect class=\"a-rowhit\" x=\"{:.1}\" y=\"{ry:.1}\" width=\"{:.1}\" height=\"{ROW}\"/>", esc(&r.id), esc(&tip_of(r)), b.x + 1.0, b.w - 2.0);
            let name = format!("{}()", r.name);
            text_el(out, b.x + PAD, ry + 12.5, "a-r", "start", &name);
            let room = (b.w - 2.0 * PAD - wide(&name, "a-r") - 10.0) / 5.8;
            text_el(out, b.right() - PAD, ry + 12.5, "a-s", "end", &trunc(&right(r), room.max(4.0) as usize));
            out.push_str("</g>");
            ys.push((r.id.clone(), ry + ROW / 2.0));
        }
        out.push_str("</g>");
        ys
    };
    let tall = |x: &Screen| 32.0 + x.rows.len() as f64 * ROW + 8.0;
    // Level with the first row of statuses, if they're not too many.
    let all_in: f64 = ins.iter().map(|x| tall(x) + 18.0).sum();
    let mut iy = (ry.first().copied().unwrap_or(top) - 40.0).min(home_foot - all_in).max(top);
    for x in &ins {
        let b = Box_ { x: 16.0, y: iy, w: in_w, h: tall(x) };
        for (id, y) in listing(&mut drawn, x, b) {
            if let Some(r) = x.rows.iter().find(|r| r.id == id) {
                row_y.insert(&r.id, y);
            }
        }
        boxes.insert(&x.id, b);
        iy += b.h + 18.0;
    }
    let mut foot = home_foot.max(iy - 18.0);
    if !sides.is_empty() {
        let sy = home_foot.max(if ins.is_empty() { 0.0 } else { iy - 18.0 }) + 58.0;
        let first = homes.first().map_or(16.0, |h| boxes[h.id.as_str()].x);
        let mut sx = first;
        // Those one screen opens are together, under it.
        for x in &sides {
            let by: Vec<&Open> = f.opens.iter().filter(|o| o.to == x.id).collect();
            let under = by.iter().find_map(|o| is_home(&o.from)).map(|i| boxes[homes[i].id.as_str()].x);
            let label = by.iter().map(|o| wide(&f.called(&o.by, f.screen(&o.from)), "a-r") + 20.0).fold(0.0, f64::max);
            let b = Box_ { x: sx.max(under.unwrap_or(first)), y: sy, w: listed(x).max(label), h: tall(x) };
            sx = b.right() + 28.0;
            listing(&mut drawn, x, b);
            boxes.insert(&x.id, b);
            foot = foot.max(b.bottom() + if x.rows.iter().any(|r| r.gap) { 48.0 } else { 0.0 });
            width = width.max(b.right() + 16.0);
        }
    }

    // ------------------------------------------------------------ ports
    // Lines that meet a status at its top or bottom are spread along it, in the order of where
    // they come from, so they don't cross there.
    type Port = (f64, usize, bool); // (where the other end is, the step, whether it starts here)
    let mut ports: BTreeMap<(&str, bool), Vec<Port>> = BTreeMap::new(); // (status, top)
    for (k, x) in f.steps.iter().enumerate().filter(|(_, x)| x.from != x.to && !beside(x)) {
        let (a, b) = (cell[x.from.as_str()].1, cell[x.to.as_str()].1);
        let (xa, xb) = (at[x.from.as_str()].mid(), at[x.to.as_str()].mid());
        ports.entry((&x.from, a >= b)).or_default().push((xb, k, true));
        ports.entry((&x.to, b >= a)).or_default().push((xa, k, false));
    }
    let mut end: BTreeMap<(usize, bool), (f64, f64)> = BTreeMap::new();
    for ((id, upper), mut list) in ports {
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let b = at[id];
        let looped = upper && f.steps.iter().any(|x| x.from == id && x.to == id);
        let n = list.len() as f64;
        for (j, (_, k, start)) in list.iter().enumerate() {
            let t = (j as f64 + 1.0) / (n + 1.0);
            // A loop has the middle of the top.
            let t = if looped {
                if t < 0.5 {
                    t * 0.5
                } else {
                    1.0 - (1.0 - t) * 0.5
                }
            } else {
                t
            };
            end.insert((*k, *start), (b.x + b.w * t, if upper { b.y } else { b.bottom() }));
        }
    }

    // ------------------------------------------------------------ lines
    let mut lines = String::new();
    let mut labels = Labels::default();
    let mut gaps = false;
    for (k, x) in f.steps.iter().enumerate() {
        let (a, b) = (at[x.from.as_str()], at[x.to.as_str()]);
        let (ca, cb) = (cell[x.from.as_str()], cell[x.to.as_str()]);
        let both = f.steps.iter().any(|y| y.from == x.to && y.to == x.from && x.from != x.to);
        let mut spots: Vec<(f64, f64)> = Vec::new();
        let path = if x.from == x.to {
            let m = a.mid();
            spots.push((m, a.y - 33.0));
            let (l, r, y, up) = (m - 13.0, m + 13.0, a.y, a.y - 34.0);
            format!("M{l:.1},{y:.1} C{l:.1},{up:.1} {r:.1},{up:.1} {r:.1},{y:.1}")
        } else if beside(x) {
            let go = ca.0 < cb.0;
            let off = if both {
                if go {
                    -6.0
                } else {
                    6.0
                }
            } else {
                0.0
            };
            let y = a.y + 16.0 + off;
            let (x1, x2) = if go { (a.right(), b.x) } else { (a.x, b.right()) };
            spots.push((
                (x1 + x2) / 2.0,
                if x.by.is_empty() {
                    y
                } else if both && !go {
                    y + 12.0
                } else {
                    y - 11.0
                },
            ));
            format!("M{x1:.1},{y:.1} H{x2:.1}")
        } else {
            let ((x1, y1), (x2, y2)) = (end[&(k, true)], end[&(k, false)]);
            if ca.1 == cb.1 {
                let ly = a.y
                    - (if loops(ca.1) { 34.0 } else { 0.0 })
                    - 24.0
                    - lane.get(&k).copied().unwrap_or(0) as f64 * ARC
                    + 4.0;
                let d = if x2 > x1 { 10.0 } else { -10.0 };
                let m = (x1 + x2) / 2.0;
                let dy = if x.by.is_empty() { 0.0 } else { -9.0 };
                spots.extend([0.0, -60.0, 60.0, -110.0, 110.0].map(|o| (m + o, ly + dy)));
                format!("M{x1:.1},{y1:.1} V{:.1} Q{x1:.1},{ly:.1} {:.1},{ly:.1} H{:.1} Q{x2:.1},{ly:.1} {x2:.1},{:.1} V{y2:.1}", ly + 10.0, x1 + d, x2 - d, ly + 10.0)
            } else {
                let dy = (y2 - y1) * 0.55;
                for t in [0.5, 0.36, 0.64, 0.24, 0.76] {
                    let u: f64 = 1.0 - t;
                    let (c0, c1, c2, c3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    spots.push((
                        c0 * x1 + c1 * x1 + c2 * x2 + c3 * x2,
                        c0 * y1 + c1 * (y1 + dy) + c2 * (y2 - dy) + c3 * y2,
                    ));
                }
                format!("M{x1:.1},{y1:.1} C{x1:.1},{:.1} {x2:.1},{:.1} {x2:.1},{y2:.1}", y1 + dy, y2 - dy)
            }
        };
        let ends = format!("data-from=\"{}\" data-to=\"{}\"", esc(&x.from), esc(&x.to));
        let what = format!("{} → {}", bare(&x.from), bare(&x.to));
        if x.by.is_empty() {
            gaps = true;
            let tip = format!("{what}\n{}", f.missing(x));
            let _ = write!(
                lines,
                "<path class=\"a-e gap fg-e\" {ends} d=\"{path}\" marker-end=\"url(#arg)\"><title>{}</title></path>",
                esc(&tip)
            );
            labels.ask(&spots, &ends, &tip);
        } else {
            // One line for each action that does it, so each can be followed.
            for r in &x.by {
                let _ = write!(lines, "<path class=\"a-e fg-e\" {ends} data-from-row=\"{}\" d=\"{path}\" marker-end=\"url(#ar)\"><title>{}</title></path>", esc(r), esc(&format!("{}: {what}", f.called(r, None))));
            }
            let data = format!("{ends} data-from-row=\"{}\"", esc(&x.by[0]));
            let all: Vec<String> = x.by.iter().map(|r| f.called(r, None)).collect();
            labels.say(&spots, &step_text(x), &data, &format!("{what}\n{}", all.join("\n")));
        }
    }
    // Between screens.
    let mut up = 0;
    for (j, o) in f.opens.iter().enumerate() {
        let (a, b) = (boxes[o.from.as_str()], boxes[o.to.as_str()]);
        let from_in =
            row_y.get(o.by.as_str()).copied().filter(|_| f.screen(&o.from).is_some_and(|x| x.role == Role::In));
        let name = f.called(&o.by, f.screen(&o.from));
        let when = f.screen(&o.from).and_then(|x| x.rows.iter().find(|r| r.id == o.by)).map(tip_of).unwrap_or_default();
        let data =
            format!("data-from=\"{}\" data-to=\"{}\" data-from-row=\"{}\"", esc(&o.from), esc(&o.to), esc(&o.by));
        let mut label: Option<(f64, f64)> = None;
        let path = if over.iter().any(|x| std::ptr::eq(*x, o)) {
            up += 1;
            let ly = top - up as f64 * 12.0;
            let tx = b.x + 24.0 + up as f64 * 8.0;
            match from_in {
                Some(y) => {
                    let gx = a.right() + turn + up as f64 * 6.0;
                    format!("M{:.1},{y:.1} H{gx:.1} V{ly:.1} H{tx:.1} V{:.1}", a.right(), b.y)
                }
                None => {
                    let sx = a.right() - 24.0 - up as f64 * 8.0;
                    label = Some(((sx + tx) / 2.0, ly));
                    format!("M{sx:.1},{:.1} V{ly:.1} H{tx:.1} V{:.1}", a.y, b.y)
                }
            }
        } else if let Some(y) = from_in {
            if is_home(&o.to).is_some() {
                let ty = y.clamp(b.y + 34.0, b.bottom() - 14.0);
                let m = (a.right() + b.x) / 2.0;
                format!("M{:.1},{y:.1} C{m:.1},{y:.1} {m:.1},{ty:.1} {:.1},{ty:.1}", a.right(), b.x)
            } else {
                // Down between the columns, then under the screens.
                let gx = a.right() + turn + (j % 6) as f64 * 5.0;
                let ly = b.y - 46.0 + (j % 4) as f64 * 5.0;
                let tx = b.x + 16.0 + (j % 4) as f64 * 8.0;
                format!("M{:.1},{y:.1} H{gx:.1} V{ly:.1} H{tx:.1} V{:.1}", a.right(), b.y)
            }
        } else if b.y >= a.bottom() {
            let n = f.opens.iter().filter(|x| x.to == o.to && x.from == o.from).count();
            let i = f.opens[..j].iter().filter(|x| x.to == o.to && x.from == o.from).count();
            let x2 = b.x + b.w * (i as f64 + 1.0) / (n as f64 + 1.0);
            let x1 = x2.clamp(a.x + 14.0, (a.right() - 14.0).max(a.x + 14.0));
            let m = (a.bottom() + b.y) / 2.0;
            label = Some(((x1 + x2) / 2.0, m));
            format!("M{x1:.1},{:.1} C{x1:.1},{m:.1} {x2:.1},{m:.1} {x2:.1},{:.1}", a.bottom(), b.y)
        } else if a.y >= b.bottom() {
            // Back up from a screen below.
            let x1 = a.right() - 16.0;
            let x2 = x1.clamp(b.x + 14.0, (b.right() - 14.0).max(b.x + 14.0));
            let m = (b.bottom() + a.y) / 2.0;
            label = Some(((x1 + x2) / 2.0, m));
            format!("M{x1:.1},{:.1} C{x1:.1},{m:.1} {x2:.1},{m:.1} {x2:.1},{:.1}", a.y, b.bottom())
        } else {
            // Side by side.
            let low = a.bottom().max(b.bottom()) + 34.0;
            foot = foot.max(low + 6.0);
            label = Some(((a.mid() + b.mid()) / 2.0, low - 6.0));
            format!(
                "M{:.1},{:.1} C{0:.1},{low:.1} {:.1},{low:.1} {2:.1},{:.1}",
                a.mid() + 20.0,
                a.bottom(),
                b.mid() - 20.0,
                b.bottom()
            )
        };
        let _ = write!(
            lines,
            "<path class=\"a-e fg-e\" {data} d=\"{path}\" marker-end=\"url(#ar)\"><title>{}</title></path>",
            esc(&when)
        );
        if let Some(p) = label {
            labels.say(&[p, (p.0, p.1 - 14.0), (p.0, p.1 + 14.0)], &name, &data, &when);
        }
    }
    // Where are you afterwards?
    let says = "The spec doesn't say where you are afterwards";
    for x in &f.screens {
        let b = boxes[x.id.as_str()];
        let open: Vec<&Row> = x.rows.iter().filter(|r| r.gap).collect();
        if open.is_empty() {
            continue;
        }
        gaps = true;
        let stub = |data: &str,
                    path: String,
                    q: (f64, f64),
                    t: (f64, f64, &str),
                    lines: &mut String,
                    labels: &mut Labels| {
            let _ = write!(lines, "<path class=\"a-e gap fg-e\" {data} d=\"{path}\" marker-end=\"url(#arg)\"><title>{says}</title></path>");
            labels.ask(&[q], data, says);
            let _ = write!(labels.out, "<g class=\"fg-e\" {data}><title>{says}</title><text class=\"f-qt\" style=\"font-weight:400\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"{}\">then where?</text></g>", t.0, t.1, t.2);
        };
        if x.role == Role::In {
            for r in open {
                let y = row_y[r.id.as_str()];
                let data = format!("data-from=\"{0}\" data-to=\"{0}\" data-from-row=\"{1}\"", esc(&x.id), esc(&r.id));
                stub(
                    &data,
                    format!("M{:.1},{y:.1} H{:.1}", b.right(), b.right() + 40.0),
                    (b.right() + 17.0, y),
                    (b.right() + 44.0, y + 3.5, "start"),
                    &mut lines,
                    &mut labels,
                );
            }
        } else {
            let data = format!("data-from=\"{0}\" data-to=\"{0}\" data-from-row=\"{1}\"", esc(&x.id), esc(&open[0].id));
            stub(
                &data,
                format!("M{:.1},{:.1} V{:.1}", b.mid(), b.bottom(), b.bottom() + 32.0),
                (b.mid(), b.bottom() + 13.0),
                (b.mid(), b.bottom() + 44.0, "middle"),
                &mut lines,
                &mut labels,
            );
        }
    }

    // ------------------------------------------------------------ statuses
    let mut pills = String::new();
    for (h, x) in &states {
        let b = at[x.id.as_str()];
        let red = refused(h, x);
        let mut tip = x.name.clone();
        if let Some(l) = &x.doc {
            let _ = write!(tip, "\n{l}");
        }
        for r in &x.refused {
            let _ = write!(tip, "\n✗ {} is offered, but refused (L007)", f.called(r, None));
        }
        let _ = write!(pills, "<g class=\"fg-n\" data-id=\"{}\"><title>{}</title><rect class=\"a-node f-state\" x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"16\"/>", esc(&x.id), esc(&tip), b.x, b.y, b.w, b.h);
        text_el(&mut pills, b.mid(), b.y + 20.5, "a-t a-b", "middle", &x.name);
        for (j, r) in red.iter().enumerate() {
            text_el(&mut pills, b.mid(), b.y + 38.0 + j as f64 * 14.0, "a-r a-bad", "middle", r);
        }
        pills.push_str("</g>");
    }
    s.body.push_str("<defs><marker id=\"arg\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerUnits=\"userSpaceOnUse\" markerWidth=\"9\" markerHeight=\"9\" orient=\"auto-start-reverse\"><path class=\"f-ar\" d=\"M0,0L10,5L0,10z\"/></marker></defs>");
    s.body.push_str(&drawn);
    s.body.push_str(&lines);
    s.body.push_str(&pills);
    s.body.push_str(&labels.out);

    // ------------------------------------------------------------ key
    s.w = width.max(460.0);
    let any_red = states.iter().any(|(_, x)| !x.refused.is_empty());
    let (mut kx, mut ky) = (16.0, foot + 22.0);
    for (k, what) in [
        ("frame", "a screen"),
        ("state", "the status it's in"),
        ("line", "what people do"),
        ("gap", "the spec doesn't say what does this, or where you are next"),
        ("red", "offered, but refused"),
    ] {
        if (k == "gap" && !gaps) || (k == "red" && !any_red) {
            continue;
        }
        let w = 40.0 + wide(what, "a-s") + 18.0;
        if kx + w > s.w && kx > 16.0 {
            kx = 16.0;
            ky += 21.0;
        }
        let _ = match k {
            "frame" => write!(
                s.body,
                "<rect class=\"f-frame\" x=\"{kx:.1}\" y=\"{ky:.1}\" width=\"30\" height=\"15\" rx=\"4\"/>"
            ),
            "state" => write!(
                s.body,
                "<rect class=\"f-state\" x=\"{kx:.1}\" y=\"{ky:.1}\" width=\"30\" height=\"15\" rx=\"7.5\"/>"
            ),
            "line" => {
                write!(s.body, "<path class=\"a-e\" d=\"M{kx:.1},{0:.1} h30\" marker-end=\"url(#ar)\"/>", ky + 7.5)
            }
            "gap" => {
                write!(s.body, "<path class=\"a-e gap\" d=\"M{kx:.1},{0:.1} h30\" marker-end=\"url(#arg)\"/>", ky + 7.5)
            }
            _ => write!(s.body, "<text class=\"a-r a-bad\" x=\"{:.1}\" y=\"{:.1}\">✗</text>", kx + 10.0, ky + 11.5),
        };
        text_el(&mut s.body, kx + 37.0, ky + 11.5, "a-s", "start", what);
        kx += w;
    }
    s.h = ky + 26.0;
    let _ = write!(s.body, "<style>{FLOW_STYLE}</style>");
    s.finish(&format!("Flow of {}", f.title), standalone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn flow_summaries_and_structured_gaps_and_findings() {
        let mut an = Analysis::new();
        let src = "package app
enum OrderStatus { Draft, Open, Done }
machine OrderStatus for db.Order.status {
    Draft -> Open
    Open -> Done
}
enum ShipStatus { Pending, Sent }
machine ShipStatus for db.Order.ship {
    Pending -> Sent
}
enum Unused { X, Y }
machine Unused { X -> Y }
store db: postgres {
    frame Order { id: id @key, status: OrderStatus, ship: ShipStatus }
}
interface Api {
    fn create() -> Order
    fn publish(o: Order) -> Order @to(Open)
    fn edit(o: Order) -> Order @from(Draft, Open)
    fn dispatch(o: Order) -> Order @to(Sent)
}
view List @entry {
    fn create() @calls(Api.create)
    fn open_order(order: Order) @opens(Details)
}
view Details {
    param order: Order
    fn publish() @calls(Api.publish) @when(order.status == Draft)
    fn edit() @calls(Api.edit)
    fn dispatch() @calls(Api.dispatch) @when(order.ship == Pending)
}
view Orphan {
    param order: Order
    fn poke() @calls(Api.edit)
}
";
        let f = an.set_file(PathBuf::from("/t/app.assay"), src.into());
        let all = flows(&an);
        let summaries = flow_summaries(&an);
        let expected: Vec<(String, String)> = all.iter().map(|x| (x.id.clone(), x.title.clone())).collect();
        assert_eq!(summaries, expected);
        // Both target `db.Order.*`, so both are disambiguated by enum name.
        assert_eq!(
            summaries,
            vec![
                ("app::OrderStatus".into(), "Order (OrderStatus)".into()),
                ("app::ShipStatus".into(), "Order (ShipStatus)".into()),
            ]
        );

        let order_flow = &all[0];
        let gaps = order_flow.gap_items();
        assert!(
            gaps.iter().any(|g| g.label == "Open → Done" && g.file == f && &src[g.span.range()] == "Done"),
            "{gaps:?}"
        );
        assert!(
            gaps.iter().any(|g| g.label == "List.create()" && g.file == f && src[g.span.range()].contains("create")),
            "{gaps:?}"
        );

        let findings = order_flow.finding_items();
        assert_eq!(findings.iter().map(|x| x.text.clone()).collect::<Vec<_>>(), order_flow.findings());
        assert!(
            findings.iter().any(|x| x.text.contains("L007") && x.file == f && src[x.span.range()].contains("edit")),
            "{findings:?}"
        );
        assert!(
            findings.iter().any(|x| x.text.contains("L011") && x.file == f && src[x.span.range()].contains("Orphan")),
            "{findings:?}"
        );
    }
}
