//! SVG and HTML table rendering for the contract map.

use super::layout::seats;
use super::model::{
    kind_text, note_lines, CKind, CLink, CNode, CRow, ContractMap, LinkKind, Promise, QUIET, UNREACHED,
};
use crate::graph::Mark;
use crate::render::{esc, text_el, trunc, Svg};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// The classes the SVG uses, for a page that shows it without `standalone`. Colours come from
/// the variables in `render::TOKENS`, which a page may set from its own theme instead.
pub const STYLE: &str = crate::render::STYLE;

/// Styles the map adds to the shared ones.
const MAP_STYLE: &str = ".a-frame{fill:var(--band);stroke:var(--line);stroke-width:1.2}.a-frame.ext{fill:none;stroke-dasharray:5 3}.a-frame.bad{stroke:var(--bad);stroke-width:2}\
.a-sep{stroke:var(--line);stroke-opacity:.6}.a-r{fill:var(--ink);font:11px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}.a-rowhit{fill:transparent}\
.a-promise{fill:var(--surface);stroke:var(--accent)}.a-promise.bad{stroke:var(--bad);stroke-width:1.6}.a-pt{fill:var(--accent);font:10.5px ui-sans-serif,system-ui,sans-serif}.a-pt.a-bad{fill:var(--bad)}\
.a-e.check{stroke:var(--accent);stroke-width:1.5;stroke-dasharray:1.5 3.5}.a-e.never{stroke:var(--ink);stroke-dasharray:6 4}.a-e.nav{display:none}.a-e.nav.hl{display:inline}.a-frame.sketch{fill:none;stroke-dasharray:2 3}.a-promise.part{stroke-dasharray:3 2}.a-note{fill:none;stroke:var(--line);stroke-dasharray:2 2}";

/// For a map with views: the label of a line not shown goes with it.
const SITE_STYLE: &str = "g.fg-e.nav{display:none}g.fg-e.nav.hl{display:inline}";

const PAD: f64 = 12.0;
const TOP: f64 = 16.0;
const V_GAP: f64 = 26.0;
const ROW_H: f64 = 17.0;
const CHIP_H: f64 = 17.0;
const MIN_W: f64 = 150.0;
const MAX_W: f64 = 330.0;
/// A view is narrower, and so is the gap between two columns of them: nothing is written in it.
const VIEW_W: f64 = 260.0;
const VIEW_GAP: f64 = 40.0;
const VIEW_V_GAP: f64 = 16.0;
/// Room kept for who may open a view: with nothing there it would read as open to all.
const ASKS_W: f64 = 50.0;
/// Between two lines that leave a box side by side, so each has room for its label.
const OUT_GAP: f64 = 16.0;
/// Chips drawn on one thing before the rest are counted.
const CHIPS: usize = 8;
/// Transitions written out in a table's row; a longer machine is only counted there.
const STEPS: usize = 3;

/// About how wide text is, by the fonts in `render::STYLE`.
pub(crate) fn wide(s: &str, class: &str) -> f64 {
    match class {
        "a-r" => s.chars().count() as f64 * 6.65,
        "a-t a-b" => s.chars().count() as f64 * 7.0,
        // Attributes are often in capitals, which are wider.
        _ => s.chars().map(|c| if c.is_uppercase() || c == '_' { 7.0 } else { 5.6 }).sum(),
    }
}

/// Splits at spaces into lines of about `n` characters, at most `most` of them.
fn wrap_words(s: &str, n: usize, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for w in s.split_whitespace() {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + w.chars().count() <= n => {
                l.push(' ');
                l.push_str(w);
            }
            _ => lines.push(w.to_string()),
        }
    }
    if lines.len() > most {
        lines.truncate(most);
        if let Some(l) = lines.last_mut() {
            l.push_str(" …");
        }
    }
    lines.into_iter().map(|l| trunc(&l, n)).collect()
}

#[derive(Clone, Copy, Default, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn right(self) -> f64 {
        self.x + self.w
    }
    fn bottom(self) -> f64 {
        self.y + self.h
    }
}

/// Where things were put: the boxes by node, and the middle of each row.
#[derive(Default)]
struct Places {
    boxes: BTreeMap<usize, Rect>,
    rows: BTreeMap<String, f64>,
}

struct Drawer<'a> {
    m: &'a ContractMap,
    /// Precomputed set of promises drawn as lines rather than chips.
    lined: BTreeSet<usize>,
    /// Lines that leave each box from its side, not from a row: they set its least height.
    outs: Vec<usize>,
    ins: Vec<usize>,
}

impl<'a> Drawer<'a> {
    fn chips_of(&self, node: &str, row: Option<&str>) -> Vec<usize> {
        self.m.chips_with(&self.lined, node, row)
    }

    fn inside(&self, i: usize) -> Vec<usize> {
        let id = &self.m.nodes[i].id;
        (0..self.m.nodes.len()).filter(|j| self.m.nodes[*j].inside.as_ref() == Some(id)).collect()
    }

    /// Only a name and attributes: drawn on one line.
    fn tight(&self, i: usize) -> bool {
        let n = &self.m.nodes[i];
        matches!(n.kind, CKind::Contract | CKind::View | CKind::Surface)
            && n.rows.is_empty()
            && self.m.inside(&n.id).next().is_none()
            && self.chips_of(&n.id, None).is_empty()
    }

    /// What's written beside the name, and the lines under it.
    fn head(&self, i: usize) -> (String, Vec<String>) {
        let n = &self.m.nodes[i];
        if n.kind == CKind::View && n.package.is_none() {
            let asks = n.attrs.iter().find_map(|a| permission(a));
            let rest: Vec<&str> = n.attrs.iter().filter(|a| permission(a).is_none()).map(String::as_str).collect();
            return (asks.unwrap_or_default(), if rest.is_empty() { Vec::new() } else { vec![rest.join(" ")] });
        }
        let notes: Vec<String> =
            note_lines(n).iter().filter(|l| n.kind != CKind::Component || l.starts_with('@')).cloned().collect();
        match notes.as_slice() {
            // Its frame says what it is.
            [one]
                if self.tight(i)
                    && n.package.is_none()
                    && wide(&n.label, "a-t a-b") + wide(one, "a-s") + 2.0 * PAD + 16.0 <= MAX_W =>
            {
                (one.clone(), Vec::new())
            }
            _ => (beside(n), notes),
        }
    }

    /// What a view as a whole calls (`uses`), written after its name: ` · ProductApi`.
    fn uses(&self, i: usize) -> String {
        let n = &self.m.nodes[i];
        if n.kind != CKind::View {
            return String::new();
        }
        let mut names: Vec<String> = Vec::new();
        for l in self.m.links.iter().filter(|l| l.kind == LinkKind::Calls && l.from == n.id && l.from_row.is_none()) {
            let to = self.m.target(l);
            if !names.contains(&to) {
                names.push(to);
            }
        }
        if names.is_empty() {
            String::new()
        } else {
            format!(" · {}", names.join(", "))
        }
    }

    /// The small print of a table's row: its machine, and who else writes it.
    fn aside(&self, n: &CNode, r: &CRow) -> Vec<String> {
        let mut v = match &r.states {
            Some(s) if r.machine.len() > STEPS => vec![s.clone()],
            _ => r.machine.clone(),
        };
        v.extend(self.m.written(n, r, false));
        v
    }

    /// How wide a box wants to be.
    fn want(&self, i: usize) -> f64 {
        let n = &self.m.nodes[i];
        let (kind, notes) = self.head(i);
        let mut w = wide(&n.label, "a-t a-b") + wide(&self.uses(i), "a-s") + wide(&kind, "a-s") + 2.0 * PAD + 16.0;
        let names = n.rows.iter().map(|r| wide(&r.text, "a-r")).fold(0.0, f64::max);
        for r in &n.rows {
            let more = match n.kind {
                CKind::Store => {
                    let chips = self
                        .chips_of(&n.id, Some(&r.id))
                        .iter()
                        .map(|c| chip_w(&self.m.promises[*c].name))
                        .fold(0.0, f64::max);
                    self.aside(n, r).iter().map(|t| wide(t, "a-s")).fold(chips, f64::max)
                }
                CKind::View => {
                    r.detail.as_ref().map_or(0.0, |g| wide(g, "a-s") + 12.0)
                        + leads(r).map_or(0.0, |o| wide(&o, "a-s") + 4.0)
                        + if r.mark == Mark::Bad { wide("✗ ", "a-r") } else { 0.0 }
                }
                CKind::Package => asks(r).map_or(0.0, |a| wide(&a, "a-s")),
                _ => r.gives.as_ref().map_or(0.0, |g| wide(g, "a-s")),
            };
            let own = if n.kind == CKind::Store { names } else { wide(&r.text, "a-r") };
            let side = own + if more > 0.0 { more + 14.0 } else { 0.0 } + 2.0 * PAD;
            // What it returns goes on the next line rather than make the box too wide.
            let below = r.gives.is_some() && side > MAX_W;
            w = w.max(if below { own.max(more + 12.0) + 2.0 * PAD } else { side });
        }
        for l in &notes {
            w = w.max(wide(l, "a-s").min(230.0) + 2.0 * PAD);
        }
        let chips = self.chips_of(&n.id, None);
        // Room for a few chips side by side.
        let three: f64 = chips.iter().take(3).map(|c| chip_w(&self.m.promises[*c].name) + 5.0).sum();
        w = w.max(three.min(230.0) + 2.0 * PAD);
        for j in self.inside(i) {
            w = w.max(self.want(j) + 2.0 * PAD);
        }
        w.clamp(MIN_W, if n.kind == CKind::View { VIEW_W } else { MAX_W })
    }

    /// Chips from (`x`, `y`), wrapped to `w`. When `out` is `None`, measures only.
    fn chips(&self, mut out: Option<&mut String>, on: &str, ids: &[usize], x: f64, y: f64, w: f64) -> f64 {
        if ids.is_empty() {
            return 0.0;
        }
        let shown = if ids.len() > CHIPS { CHIPS - 1 } else { ids.len() };
        let (mut cx, mut cy) = (x, y);
        let mut place = |cw: f64| {
            if cx + cw > x + w && cx > x {
                cx = x;
                cy += CHIP_H + 4.0;
            }
            let at = (cx, cy);
            cx += cw + 5.0;
            at
        };
        let max_chars = ((w - 14.0) / 5.6).max(0.0) as usize;
        for i in &ids[..shown] {
            let p = &self.m.promises[*i];
            let name = trunc(&p.name, max_chars);
            let cw = chip_w(&name);
            let (px, py) = place(cw);
            if let Some(out) = out.as_deref_mut() {
                let bad = p.mark == Mark::Bad;
                let part = if self.m.partial(p, on) { " part" } else { "" };
                let mut tip = promise_tip(p);
                if !part.is_empty() {
                    let who: Vec<String> = p.binds.iter().map(|b| self.m.called(b, None)).collect();
                    let _ = write!(tip, "\nonly {}", who.join(", "));
                }
                let _ = write!(out, "<g class=\"fg-p\" data-p=\"{i}\"><title>{}</title><rect class=\"a-promise{part}{}\" x=\"{px:.1}\" y=\"{py:.1}\" width=\"{cw:.1}\" height=\"{CHIP_H}\" rx=\"8.5\"/>", esc(&tip), if bad { " bad" } else { "" });
                text_el(out, px + cw / 2.0, py + 12.0, if bad { "a-pt a-bad" } else { "a-pt" }, "middle", &name);
                out.push_str("</g>");
            }
        }
        if shown < ids.len() {
            let more = format!("+{}", ids.len() - shown);
            let (px, py) = place(chip_w(&more));
            if let Some(out) = out {
                let rest: Vec<&str> = ids[shown..].iter().map(|i| self.m.promises[*i].name.as_str()).collect();
                let _ = write!(out, "<g><title>{}</title>", esc(&rest.join(", ")));
                text_el(out, px + 4.0, py + 12.0, "a-pt", "start", &more);
                out.push_str("</g>");
            }
        }
        cy + CHIP_H - y
    }

    /// Measures how tall box `i` will be at width `w` without allocating SVG markup.
    fn measure(&self, i: usize, w: f64) -> f64 {
        self.layout_box(None, i, 0.0, 0.0, w)
    }

    /// Draws box `i` at (`x`, `y`) and records where its parts landed.
    fn put(&self, out: &mut String, at: &mut Places, i: usize, x: f64, y: f64, w: f64) -> f64 {
        self.layout_box(Some((out, at)), i, x, y, w)
    }

    /// Shared layout/drawing for a box so measurement and rendering can never disagree.
    fn layout_box(&self, mut target: Option<(&mut String, &mut Places)>, i: usize, x: f64, y: f64, w: f64) -> f64 {
        let n = &self.m.nodes[i];
        let drawing = target.is_some();
        let mut body = String::new();
        let inner = w - 2.0 * PAD;
        let (kind, notes) = self.head(i);
        if drawing {
            if n.kind == CKind::View {
                // Its name first, then what it uses, then who may open it, as far as there's room.
                let name = trunc(&n.label, (inner / 7.0) as usize);
                let left = inner - wide(&name, "a-t a-b");
                let uses = fitted(
                    &self.uses(i),
                    left - if kind.is_empty() { 0.0 } else { (wide(&kind, "a-s") + 8.0).min(ASKS_W) },
                );
                let _ =
                    write!(body, "<text class=\"a-t a-b\" x=\"{:.1}\" y=\"{:.1}\">{}", x + PAD, y + 20.0, esc(&name));
                if !uses.is_empty() {
                    let _ = write!(body, "<tspan class=\"a-s\">{}</tspan>", esc(&uses));
                }
                body.push_str("</text>");
                let kind = fitted(&kind, left - wide(&uses, "a-s") - 8.0);
                text_el(&mut body, x + w - PAD, y + 20.0, "a-s", "end", &kind);
            } else {
                let room = ((inner - wide(&kind, "a-s") - 10.0) / 7.0).max(8.0) as usize;
                text_el(&mut body, x + PAD, y + 20.0, "a-t a-b", "start", &trunc(&n.label, room));
                text_el(&mut body, x + w - PAD, y + 20.0, "a-s", "end", &kind);
            }
        }
        let mut cy = y + 30.0;
        let most = if n.kind == CKind::Sketch { 4 } else { 2 };
        let notes: Vec<String> = notes
            .iter()
            .flat_map(|l| wrap_words(l, (inner * l.chars().count() as f64 / wide(l, "a-s").max(1.0)) as usize, most))
            .collect();
        for l in &notes {
            if drawing {
                text_el(&mut body, x + PAD, cy + 5.0, "a-s", "start", l);
            }
            cy += 14.0;
        }
        if !n.rows.is_empty() {
            let store = n.kind == CKind::Store;
            let names = n.rows.iter().map(|r| wide(&r.text, "a-r")).fold(0.0, f64::max).min(inner * 0.6) + 14.0;
            for r in &n.rows {
                let chips = if store { self.chips_of(&n.id, Some(&r.id)) } else { Vec::new() };
                let mut inside = String::new();
                let (tx, tw) = (x + PAD + names, inner - names);
                let mut h = 0.0;
                let aside = if store { self.aside(n, r) } else { Vec::new() };
                for t in &aside {
                    for l in wrap_words(t, (tw / 5.6).max(0.0) as usize, 3) {
                        if drawing {
                            text_el(&mut inside, tx, cy + 15.0 + h, "a-s", "start", &l);
                        }
                        h += 13.0;
                    }
                }
                if !aside.is_empty() && !chips.is_empty() {
                    h += 6.0;
                }
                h += self.chips(drawing.then_some(&mut inside), &n.id, &chips, tx, cy + 2.5 + h, tw);
                // What it returns goes at the end of the line, or on the next when that's full.
                let gives = r.gives.as_deref().map(|g| trunc(g, (inner / 5.8) as usize));
                let below = gives.as_ref().is_some_and(|g| wide(&r.text, "a-r") + wide(g, "a-s") + 14.0 > inner);
                let h = if store {
                    (h + if chips.is_empty() { 8.0 } else { 5.0 }).max(22.0)
                } else if below {
                    ROW_H + 14.0
                } else {
                    ROW_H
                };
                if let Some((_, at)) = target.as_mut() {
                    let mid = if store { cy + 11.0 } else { cy + ROW_H / 2.0 };
                    let bad = r.mark == Mark::Bad;
                    let sep = if store {
                        format!("<path class=\"a-sep\" d=\"M{x:.1},{cy:.1} H{:.1}\"/>", x + w)
                    } else {
                        String::new()
                    };
                    let _ = write!(body, "<g class=\"fg-r\" data-row=\"{}\"><title>{}</title>{sep}<rect class=\"a-rowhit\" x=\"{:.1}\" y=\"{cy:.1}\" width=\"{:.1}\" height=\"{h:.1}\"/>", esc(&r.id), esc(&row_tip(n, r)), x + 1.0, w - 2.0);
                    let name = if bad { format!("✗ {}", r.text) } else { r.text.clone() };
                    let name_room = if store && (!aside.is_empty() || !chips.is_empty()) { names - 8.0 } else { inner };
                    let name = trunc(&name, (name_room / 6.6).max(6.0) as usize);
                    text_el(&mut body, x + PAD, mid + 4.0, if bad { "a-r a-bad" } else { "a-r" }, "start", &name);
                    if let Some(g) = &gives {
                        text_el(
                            &mut body,
                            if below { x + PAD + 12.0 } else { x + w - PAD },
                            mid + if below { 18.0 } else { 4.0 },
                            "a-s",
                            if below { "start" } else { "end" },
                            g,
                        );
                    }
                    if n.kind == CKind::View {
                        // When it's offered, and where it leads: the line shows on selection.
                        let to = fitted(&leads(r).unwrap_or_default(), inner - wide(&name, "a-r") - 8.0);
                        let left = ((inner - wide(&name, "a-r") - 10.0 - wide(&to, "a-s")) / 5.6).max(0.0) as usize;
                        let when = r
                            .detail
                            .as_ref()
                            .filter(|_| left >= 7)
                            .map(|g| trunc(&format!("[{g}]"), left - 1))
                            .unwrap_or_default();
                        text_el(&mut body, x + w - PAD, mid + 4.0, "a-s", "end", format!("{when} {to}").trim());
                    }
                    if n.kind == CKind::Package {
                        let asks = fitted(&asks(r).unwrap_or_default(), inner - wide(&name, "a-r") - 8.0);
                        text_el(&mut body, x + w - PAD, mid + 4.0, "a-s", "end", &asks);
                    }
                    body.push_str("</g>");
                    body.push_str(&inside);
                    at.rows.insert(r.id.clone(), mid);
                }
                cy += h;
            }
            cy += if store { 2.0 } else { 6.0 };
        }
        let mut kids = String::new();
        let children = self.inside(i);
        let has_children = !children.is_empty();
        for j in children {
            let h = match target.as_mut() {
                Some((_, at)) => self.layout_box(Some((&mut kids, at)), j, x + PAD, cy, inner),
                None => self.layout_box(None, j, x + PAD, cy, inner),
            };
            cy += h + 7.0;
        }
        let chips = self.chips_of(&n.id, None);
        if !chips.is_empty() {
            let h = self.chips(drawing.then_some(&mut kids), &n.id, &chips, x + PAD, cy + 1.0, inner);
            cy += h + 8.0;
        }
        // A box with only a name is the same all round.
        let lone = n.rows.is_empty() && notes.is_empty() && !has_children && chips.is_empty();
        let least = 14.0 + (self.outs[i] as f64 * OUT_GAP).max(self.ins[i] as f64 * 9.0);
        let h = (cy + if lone { 0.0 } else { 3.0 } - y).max(least);
        if let Some((out, at)) = target {
            let bad = if n.mark == Mark::Bad { " bad" } else { "" };
            let mut tip = format!(
                "{} {}",
                match n.kind {
                    CKind::Component => "component",
                    CKind::View => "view",
                    _ => kind.as_str(),
                },
                n.label
            );
            for l in n.note.iter().chain(&n.doc) {
                tip = format!("{tip}\n{l}");
            }
            let _ = write!(out, "<g class=\"fg-n\" data-id=\"{}\"><title>{}</title>", esc(&n.id), esc(&tip));
            let (class, rx) = match n.kind {
                CKind::External => ("a-node a-frame ext", 8.0),
                CKind::Contract | CKind::Surface => ("a-node a-frame", 8.0),
                CKind::Sketch => ("a-node a-frame sketch", 8.0),
                _ => ("a-node", 4.0),
            };
            if n.kind == CKind::Package {
                // A folder's tab, as UML draws a package.
                let _ = write!(out, "<path class=\"a-node{bad}\" d=\"M{:.1},{y:.1} v-6 h44 l6,6\"/>", x + 6.0);
            }
            let _ = write!(out, "<rect class=\"{class}{bad}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{rx}\"/>{body}</g>{kids}");
            at.boxes.insert(i, Rect { x, y, w, h });
        }
        h
    }
}

/// A `@requires` without its wrapper: `MANAGE_ORDERS`, or the first of several and `+n`.
fn permission(attr: &str) -> Option<String> {
    let inner = attr.strip_prefix("@requires(")?.strip_suffix(')')?;
    let (mut deep, mut from, mut any) = (0i32, 0, Vec::new());
    for (i, c) in inner.char_indices() {
        match c {
            '(' => deep += 1,
            ')' => deep -= 1,
            '|' if deep == 0 && inner[i..].starts_with("||") => {
                any.push(inner[from..i].trim());
                from = i + 2;
            }
            _ => {}
        }
    }
    any.push(inner[from..].trim());
    Some(if any.len() > 1 { format!("{} +{}", any[0], any.len() - 1) } else { any[0].to_string() })
}

/// What a contract in its package's box asks for.
fn asks(r: &CRow) -> Option<String> {
    let d = r.detail.as_ref()?;
    let from = d.find("@requires(")?;
    let mut deep = 0i32;
    let end = d[from..].find(|c| {
        deep += i32::from(c == '(') - i32::from(c == ')');
        c == ')' && deep == 0
    })?;
    permission(&d[from..=from + end])
}

/// Where a view's action leads: `→ Orders`, or the operation it calls.
fn leads(r: &CRow) -> Option<String> {
    r.opens.as_ref().map(|o| format!("→ {o}")).or_else(|| r.calls.clone())
}

/// As much of `s` as `w` has room for. Too little to tell anything is left out.
fn fitted(s: &str, w: f64) -> String {
    if wide(s, "a-s") <= w {
        return s.to_string();
    }
    let (mut used, mut n) = (wide("…", "a-s"), 0);
    for c in s.chars() {
        used += wide(c.encode_utf8(&mut [0; 4]), "a-s");
        if used > w {
            break;
        }
        n += 1;
    }
    if n < 4 {
        String::new()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// What's written beside the name: what it is, or a component's parameters.
fn beside(n: &CNode) -> String {
    match (n.kind, &n.package) {
        (CKind::Component, None) => n.note.first().filter(|l| !l.starts_with('@')).cloned().unwrap_or_default(),
        _ => kind_text(n),
    }
}

fn chip_w(name: &str) -> f64 {
    wide(name, "a-pt") + 14.0
}

fn promise_tip(p: &Promise) -> String {
    let mut s = format!("{} {}\n{}", p.kind.word(), p.name, p.says);
    if p.group.starts_with("where") || p.group.starts_with("given") {
        let _ = write!(s, "\n{}", p.group);
    }
    if let Some(u) = &p.under {
        let _ = write!(s, "\nunder {u}");
    }
    if let Some(t) = &p.tol {
        let _ = write!(s, "\ntol {t}");
    }
    s
}

fn row_tip(n: &CNode, r: &CRow) -> String {
    let mut s = match (n.kind, &r.detail) {
        (CKind::View, Some(g)) => format!("{} [{g}]", r.text),
        (CKind::Package, Some(d)) => format!("contract {}\n{d}", r.text),
        (_, Some(d)) => d.clone(),
        (_, None) => r.text.clone(),
    };
    if let Some(o) = &r.opens {
        let _ = write!(s, "\nopens {o}");
    }
    if let Some(c) = &r.calls {
        let _ = write!(s, "\ncalls {c}");
    }
    for o in &r.ops {
        let _ = write!(s, "\n{o}");
    }
    for w in &r.writers {
        let _ = write!(s, "\nwritten by {} in {}", w.names.join(", "), w.package);
    }
    for l in r.doc.iter().chain(&r.states).chain(&r.machine) {
        let _ = write!(s, "\n{l}");
    }
    s
}

fn link_class(k: LinkKind) -> &'static str {
    match k {
        LinkKind::Calls | LinkKind::Writes | LinkKind::Reads | LinkKind::Opens => "a-e",
        LinkKind::Provides => "a-e dash",
        LinkKind::Check | LinkKind::Via => "a-e check",
        LinkKind::Never => "a-e never",
    }
}

/// What's written on a line.
fn link_text(l: &CLink) -> String {
    let s = match (l.kind, l.label.as_str()) {
        // Its row says which operation, and an arrow with no name is a call.
        (LinkKind::Calls, _) if l.to_row.is_some() => String::new(),
        (LinkKind::Calls, "") if l.from_row.is_some() => String::new(),
        (LinkKind::Calls, "") => "calls".into(),
        (LinkKind::Calls, x) => x.into(),
        (LinkKind::Writes, x) => format!("writes {x}"),
        (LinkKind::Reads, x) => format!("reads {x}"),
        (LinkKind::Provides, "") => "also provides".into(),
        (LinkKind::Provides, x) => format!("provides {x}"),
        (LinkKind::Opens, _) => String::new(),
        (LinkKind::Check | LinkKind::Never | LinkKind::Via, x) => x.into(),
    };
    trunc(s.trim(), 34)
}

/// The map drawn as SVG. A box is a `<g class="fg-n" data-id>`, a row in it a `<g class="fg-r"
/// data-row>`, a chip a `<g class="fg-p" data-p>` (its index in `promises`), a note a `<g
/// class="fg-note" data-note>`, and a line a `<path class="fg-e" data-from data-to>`, so an
/// editor can highlight and follow them.
pub fn svg(m: &ContractMap, standalone: bool) -> String {
    let mut s = Svg::new();
    let n = m.nodes.len();
    let index: BTreeMap<&str, usize> = m.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let unit = |i: usize| m.nodes[i].inside.as_ref().map_or(i, |x| index[x.as_str()]);
    let ends: Vec<(usize, usize)> = m.links.iter().map(|l| (index[l.from.as_str()], index[l.to.as_str()])).collect();
    let (mut outs, mut ins) = (vec![0; n], vec![0; n]);
    for (l, (a, b)) in m.links.iter().zip(&ends) {
        if l.from_row.is_none() && l.kind != LinkKind::Never && !l.quiet {
            outs[*a] += 1;
        }
        if l.to_row.is_none() && l.kind != LinkKind::Never && !l.quiet {
            ins[*b] += 1;
        }
    }
    let d = Drawer { m, lined: m.lined_promises(), outs, ins };

    // What's linked to nothing else goes below, several across, so it doesn't stretch the map.
    let mut units: Vec<usize> =
        (0..n).filter(|i| unit(*i) == *i && !m.nodes[*i].quiet && !m.nodes[*i].unreached()).collect();
    let seats = seats(m);
    units.sort_by_key(|i| seats.get(m.nodes[*i].id.as_str()).copied());
    let mut linked: BTreeSet<usize> =
        ends.iter().filter(|(a, b)| unit(*a) != unit(*b)).flat_map(|(a, b)| [unit(*a), unit(*b)]).collect();
    linked.extend((0..n).filter(|i| m.nodes[*i].fixed && !m.nodes[*i].quiet));
    // With any step between views, all of them have a place.
    if m.links.iter().any(|l| l.kind == LinkKind::Opens) {
        linked.extend((0..n).filter(|i| m.nodes[*i].depth.is_some()));
    }
    linked.retain(|i| !m.nodes[*i].unreached());
    // A line of a view that's only listed finds its own way.
    let stray = |k: usize| m.nodes[ends[k].0].unreached() || m.nodes[ends[k].1].unreached();
    let loose: Vec<usize> = units.iter().copied().filter(|i| !linked.contains(i)).collect();
    let used: BTreeSet<usize> = linked.iter().map(|i| m.nodes[*i].col).collect();
    let cols = used.len();
    let col_of = |i: usize| used.iter().position(|c| *c == m.nodes[unit(i)].col).unwrap_or(0);

    // ------------------------------------------------------------ columns
    // Lines between two things of one column (or of one contract) bend out on its right, each
    // past the label of the one before. Screens that open each other do on the left.
    let texts: Vec<String> = m
        .links
        .iter()
        .enumerate()
        .map(|(k, l)| {
            if m.nodes[ends[k].0].kind == CKind::Package && l.kind == LinkKind::Calls && m.view != "system" {
                String::new()
            } else {
                link_text(l)
            }
        })
        .collect();
    let label_w = |k: usize| if texts[k].is_empty() { 0.0 } else { wide(&texts[k], "a-s") + 8.0 };
    let is_loop = |k: usize| {
        let (a, b) = ends[k];
        !stray(k)
            && !matches!(m.links[k].kind, LinkKind::Never | LinkKind::Opens)
            && (unit(a) == unit(b)
                || (linked.contains(&unit(a)) && linked.contains(&unit(b)) && col_of(a) == col_of(b)))
    };
    let is_nav = |k: usize| !stray(k) && m.links[k].kind == LinkKind::Opens && col_of(ends[k].0) == col_of(ends[k].1);
    let widths: Vec<f64> =
        (0..cols).map(|c| linked.iter().filter(|i| col_of(**i) == c).map(|i| d.want(*i)).fold(0.0, f64::max)).collect();
    let loops_w =
        |ks: &[usize]| if ks.is_empty() { 0.0 } else { 14.0 + ks.iter().map(|k| label_w(*k) + 26.0).sum::<f64>() };
    let col_loops: Vec<Vec<usize>> = (0..cols)
        .map(|c| {
            (0..ends.len())
                .filter(|k| is_loop(*k) && linked.contains(&unit(ends[*k].0)) && col_of(ends[*k].0) == c)
                .collect()
        })
        .collect();
    let site = |c: usize| linked.iter().any(|i| col_of(*i) == c && m.nodes[*i].depth.is_some());
    let mut xs = Vec::new();
    let mut lanes: Vec<f64> = Vec::new();
    let mut x = 16.0;
    for c in 0..cols {
        let navs = (0..ends.len()).filter(|k| is_nav(*k) && col_of(ends[*k].0) == c).count();
        // Between two columns of views there's room already.
        if navs > 0 && !(c > 0 && site(c - 1)) {
            x += 34.0;
        }
        xs.push(x);
        let loops = loops_w(&col_loops[c]);
        lanes.push(loops);
        // A label is written along the start of its line, before the line turns.
        let labels = (0..ends.len())
            .filter(|k| {
                !is_loop(*k)
                    && !is_nav(*k)
                    && !stray(*k)
                    && m.links[*k].kind != LinkKind::Never
                    && linked.contains(&unit(ends[*k].0))
            })
            .filter(|k| {
                let (a, b) = (col_of(ends[*k].0), col_of(ends[*k].1));
                (a == c && b > a) || (a == c + 1 && b < a)
            })
            .map(label_w)
            .fold(0.0, f64::max);
        x += widths[c]
            + loops
            + if c + 1 == cols {
                16.0
            } else if site(c) && site(c + 1) {
                VIEW_GAP
            } else {
                labels + 64.0
            };
    }
    s.w = if cols > 0 { x } else { 16.0 };

    // ------------------------------------------------------------ boxes
    let nevers: Vec<usize> = (0..ends.len()).filter(|k| m.links[*k].kind == LinkKind::Never).collect();
    let top = TOP + if nevers.is_empty() { 0.0 } else { nevers.len() as f64 * 15.0 + 12.0 };
    let mut at = Places::default();
    let mut drawn = String::new();
    let mut bottom = vec![top; cols];
    let mut in_col: Vec<Vec<usize>> = vec![Vec::new(); cols];
    // How tall each column is with nothing but its gaps: lining views up with what opens them
    // doesn't make the map taller than that.
    let columns: Vec<Vec<usize>> =
        (0..cols).map(|c| units.iter().copied().filter(|i| linked.contains(i) && col_of(*i) == c).collect()).collect();
    let gap = |c: usize, i: usize, j: usize| {
        if d.tight(i) && d.tight(j) {
            8.0
        } else if site(c) {
            VIEW_V_GAP
        } else {
            V_GAP
        }
    };
    let mut tall: Vec<Vec<f64>> = Vec::new();
    for (c, column) in columns.iter().enumerate() {
        // From each box to the foot of its column.
        let mut below: Vec<f64> = Vec::new();
        for (k, i) in column.iter().enumerate().rev() {
            let h = d.measure(*i, widths[c]);
            below.push(h + column.get(k + 1).map_or(0.0, |j| gap(c, *i, *j) + below.last().copied().unwrap_or(0.0)));
        }
        below.reverse();
        tall.push(below);
    }
    let foot = top + tall.iter().filter_map(|b| b.first()).copied().fold(0.0, f64::max);
    for c in 0..cols {
        for (k, i) in columns[c].iter().copied().enumerate() {
            // Level with what leads to it, where the column has room.
            let from: Vec<f64> = ends
                .iter()
                .enumerate()
                .filter(|(k, (a, b))| {
                    unit(*b) == i && col_of(*a) < c && m.links[*k].kind != LinkKind::Never && d.outs[*a] <= 3
                })
                .filter_map(|(k, (a, _))| {
                    let r = at.boxes.get(a)?;
                    Some(m.links[k].from_row.as_ref().and_then(|x| at.rows.get(x)).copied().unwrap_or(r.y + r.h / 2.0))
                })
                .collect();
            // Boxes of one line sit close together.
            let close = in_col[c].last().is_some_and(|j| d.tight(*j)) && d.tight(i);
            let low = in_col[c].last().map_or(top, |j| bottom[c] - V_GAP + gap(c, *j, i));
            let level = if from.is_empty() { top } else { from.iter().sum::<f64>() / from.len() as f64 - 20.0 };
            let y = match &m.nodes[i].opened_by {
                // Beside the action that opens it, where the column has room.
                Some(a) => {
                    let row = a.row.as_ref().and_then(|r| at.rows.get(r)).copied();
                    low.max(row.map_or(top, |y| y - ROW_H).min(foot - tall[c][k]))
                }
                None => low.max(if in_col[c].is_empty() || close { top } else { level }),
            };
            let h = d.put(&mut drawn, &mut at, i, xs[c], y, widths[c]);
            bottom[c] = y + h + V_GAP;
            in_col[c].push(i);
        }
    }
    let mut height = bottom.iter().copied().fold(top, f64::max);
    if cols == 0 {
        height = top;
    }
    // Columns shorter than the tallest are fine: what's read first is at the top.
    if !loose.is_empty() {
        let room = |i: usize| {
            let ks: Vec<usize> = (0..ends.len()).filter(|k| is_loop(*k) && unit(ends[*k].0) == i).collect();
            loops_w(&ks)
        };
        let w = loose.iter().map(|i| d.want(*i)).fold(0.0, f64::max);
        let cell = w + loose.iter().map(|i| room(*i)).fold(0.0, f64::max) + 22.0;
        let across = (((s.w - 16.0).max(1040.0) / cell) as usize).clamp(1, loose.len().min(4));
        let mut low = vec![height; across];
        for i in &loose {
            // The shortest pile, leftmost first.
            let c = (0..across).min_by(|a, b| low[*a].total_cmp(&low[*b])).unwrap_or(0);
            let h = d.put(&mut drawn, &mut at, *i, 16.0 + c as f64 * cell, low[c], w);
            low[c] += h + 18.0;
        }
        height = low.into_iter().fold(height, f64::max);
        s.w = s.w.max(16.0 + across as f64 * cell);
    }
    // What has nothing to show but its name: in a row, so it doesn't take a box each. Views
    // not reached are listed the same way, with what they do in their tip.
    let lost: Vec<usize> = (0..n).filter(|i| m.nodes[*i].unreached()).collect();
    let quiet: Vec<usize> = (0..n).filter(|i| m.nodes[*i].quiet).collect();
    for (title, strip) in [(UNREACHED, &lost), (QUIET, &quiet)].into_iter().filter(|(_, strip)| !strip.is_empty()) {
        s.w = s.w.max(520.0);
        let (x0, mut y) = (16.0 + wide(title, "a-s") + 14.0, height);
        let mut x = x0;
        text_el(&mut drawn, 16.0, y + 14.0, "a-s", "start", title);
        for i in strip {
            let nd = &m.nodes[*i];
            let w = wide(&nd.label, "a-s") + 18.0;
            if x + w > s.w - 16.0 && x > x0 {
                x = x0;
                y += 26.0;
            }
            let what = match nd.kind {
                CKind::Component => "component",
                CKind::View => "view",
                _ => "frame",
            };
            let mut tip: Vec<String> = [format!("{what} {}", nd.label)]
                .into_iter()
                .chain(nd.note.iter().cloned())
                .chain(nd.doc.iter().cloned())
                .collect();
            tip.extend(
                nd.rows.iter().map(|r| format!("{} {}", r.text, leads(r).unwrap_or_default()).trim().to_string()),
            );
            let bad = if nd.mark == Mark::Bad { " bad" } else { "" };
            let _ = write!(drawn, "<g class=\"fg-n\" data-id=\"{}\"><title>{}</title><rect class=\"a-node{bad}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"20\" rx=\"4\"/>", esc(&nd.id), esc(&tip.join("\n")));
            text_el(&mut drawn, x + w / 2.0, y + 14.0, "a-s", "middle", &nd.label);
            drawn.push_str("</g>");
            at.boxes.insert(*i, Rect { x, y, w, h: 20.0 });
            x += w + 7.0;
        }
        height = y + 20.0 + 18.0;
    }
    if m.is_empty() {
        s.text(
            16.0,
            40.0,
            "a-s",
            "start",
            "Nothing to draw in this package: no contracts, components, views or stores.",
        );
        height = 60.0;
        s.w = 480.0;
    }

    // ------------------------------------------------------------ ports
    // A line from or to a row meets the row. The rest are spread along the side they use, in
    // the order of where they lead, so they don't cross at the box.
    let side = |k: usize| -> (bool, bool) {
        let (a, b) = (col_of(ends[k].0), col_of(ends[k].1));
        if is_loop(k) {
            (true, true)
        } else if is_nav(k) {
            (false, false)
        } else {
            (a < b, a > b)
        }
    };
    type Ports = BTreeMap<(usize, bool, bool), Vec<(f64, usize)>>;
    let mut ports: Ports = BTreeMap::new();
    let mut ends_at: BTreeMap<(usize, bool), (f64, f64)> = BTreeMap::new();
    let side_x = |r: Rect, right: bool| if right { r.right() } else { r.x };
    for (k, l) in m.links.iter().enumerate().filter(|(k, l)| l.kind != LinkKind::Never && !stray(*k)) {
        let (a, b) = ends[k];
        let (sa, sb) = side(k);
        for (i, other, right, row, start) in [(a, b, sa, &l.from_row, true), (b, a, sb, &l.to_row, false)] {
            match row.as_ref().and_then(|r| at.rows.get(r)) {
                Some(y) => {
                    ends_at.insert((k, start), (side_x(at.boxes[&i], right), *y));
                }
                None => ports.entry((i, right, start)).or_default().push((at.boxes[&other].y, k)),
            }
        }
    }
    for ((i, right, start), mut list) in ports {
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let r = at.boxes[&i];
        let gap = if start { OUT_GAP } else { 9.0 };
        let span = (gap * (list.len() - 1) as f64).min(r.h - 10.0);
        // By its name, on a tall box; in the middle of a short one.
        let first = if r.h > 60.0 && span < r.h - 34.0 { r.y + 16.0 } else { r.y + (r.h - span) / 2.0 };
        // Lines that end on the side others start from keep clear of them.
        let nudge = if right && !start { 7.0 } else { 0.0 };
        for (j, (_, k)) in list.iter().enumerate() {
            let step = if list.len() > 1 { span / (list.len() - 1) as f64 } else { 0.0 };
            ends_at.insert((*k, start), (side_x(r, right), first + step * j as f64 - nudge));
        }
    }

    // ------------------------------------------------------------ lines
    let mut lines = String::new();
    let mut labels = String::new();
    let mut line = |k: usize, path: String, text: Option<(f64, f64, &str)>| {
        let l = &m.links[k];
        let verb = match l.kind {
            LinkKind::Calls => "calls",
            LinkKind::Writes => "writes",
            LinkKind::Reads => "reads",
            LinkKind::Opens => "opens",
            LinkKind::Provides => "also provides",
            LinkKind::Check => "is checked against",
            LinkKind::Never => "must never use",
            LinkKind::Via => "may use only through something:",
        };
        let mut tip = format!("{} {verb} {}", m.called(&l.from, l.from_row.as_deref()), m.target(l));
        match l.promise {
            Some(p) => {
                let _ = write!(tip, "\n{}", promise_tip(&m.promises[p]));
            }
            None if !l.label.is_empty() && l.to_row.is_none() => {
                let _ = write!(tip, ": {}", l.label);
            }
            None => {}
        }
        if let Some(d) = l.detail.as_ref().filter(|_| l.promise.is_none()) {
            let _ = write!(tip, "\n{d}");
        }
        let bad = l.mark == Mark::Bad;
        // A promise about two things has no direction; one provider checked against another does.
        let arrow = l.kind != LinkKind::Check || l.from_row.is_none();
        let row = |r: &Option<String>, name: &str| {
            r.as_ref().map(|r| format!(" data-{name}=\"{}\"", esc(r))).unwrap_or_default()
        };
        let data = format!(
            "data-from=\"{}\" data-to=\"{}\"{}{}{}",
            esc(&l.from),
            esc(&l.to),
            row(&l.from_row, "from-row"),
            row(&l.to_row, "to-row"),
            l.promise.map(|p| format!(" data-p=\"{p}\"")).unwrap_or_default()
        );
        let hidden = if l.quiet { " nav" } else { "" };
        let _ = write!(
            lines,
            "<path class=\"{}{hidden}{} fg-e\" {data} d=\"{path}\"{}><title>{}</title></path>",
            link_class(l.kind),
            if bad { " bad" } else { "" },
            if !arrow {
                ""
            } else if bad {
                " marker-end=\"url(#arb)\""
            } else {
                " marker-end=\"url(#ar)\""
            },
            esc(&tip)
        );
        if let Some((x, y, anchor)) = text {
            let _ = write!(labels, "<g class=\"fg-e{hidden}\" {data}><title>{}</title>", esc(&tip));
            let t = if l.kind == LinkKind::Never { format!("✕ never: {}", texts[k]) } else { texts[k].clone() };
            let class = match l.kind {
                _ if bad => "a-s a-bad a-halo",
                LinkKind::Check | LinkKind::Via => "a-pt a-halo",
                _ => "a-s a-halo",
            };
            text_el(&mut labels, x, y, class, anchor, &t);
            labels.push_str("</g>");
        }
    };
    let curve = |from: (f64, f64), to: (f64, f64)| {
        let dir = if to.0 >= from.0 { 1.0 } else { -1.0 };
        let dx = ((to.0 - from.0).abs() / 2.0).max(24.0) * dir;
        format!(" C{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}", from.0 + dx, from.1, to.0 - dx, to.1, to.0, to.1)
    };
    // How far down a gap between two boxes is already taken by lines passing through.
    let mut taken: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for k in
        (0..ends.len()).filter(|k| !is_loop(*k) && !is_nav(*k) && !stray(*k) && m.links[*k].kind != LinkKind::Never)
    {
        let (a, b) = ends[k];
        let (from, to) = (ends_at[&(k, true)], ends_at[&(k, false)]);
        let (ca, cb) = (col_of(a), col_of(b));
        let ahead = ca < cb;
        // Straight past the loops, under its label, then across.
        let base = if ahead { xs[ca] + widths[ca] + lanes[ca] } else { xs[ca] };
        let turn = if ahead { base + label_w(k) + 6.0 } else { base - label_w(k) - 6.0 };
        let mut path = format!("M{:.1},{:.1} H{turn:.1}", from.0, from.1);
        let mut cur = (turn, from.1);
        let between: Vec<usize> = if ahead { (ca + 1..cb).collect() } else { (cb + 1..ca).rev().collect() };
        for c in between {
            let Some(&first_box) = in_col[c].first() else { continue };
            // Through the gap nearest to where the line would go.
            let wantd = (cur.1 + to.1) / 2.0;
            let mut gaps: Vec<f64> = vec![at.boxes[&first_box].y - 10.0];
            gaps.extend(in_col[c].iter().map(|i| at.boxes[i].bottom() + 7.0));
            let g = (0..gaps.len())
                .min_by(|x, y| (gaps[*x] - wantd).abs().total_cmp(&(gaps[*y] - wantd).abs()))
                .unwrap_or(0);
            let used = taken.entry((c, g)).or_default();
            let y = gaps[g] + (*used).min(3) as f64 * 4.0;
            *used += 1;
            let (near, far) =
                if ahead { (xs[c] - 4.0, xs[c] + widths[c] + lanes[c]) } else { (xs[c] + widths[c] + 4.0, xs[c]) };
            path.push_str(&curve(cur, (near, y)));
            let _ = write!(path, " H{far:.1}");
            cur = (far, y);
        }
        path.push_str(&curve(cur, to));
        let text = (!texts[k].is_empty()).then_some(if ahead {
            (base + 6.0, from.1 - 4.0, "start")
        } else {
            (base - 6.0, from.1 - 4.0, "end")
        });
        line(k, path, text);
    }
    // Loops on the right: the shortest inside.
    let mut groups: BTreeMap<(bool, usize), Vec<usize>> = BTreeMap::new();
    for k in (0..ends.len()).filter(|k| is_loop(*k)) {
        let u = unit(ends[k].0);
        groups.entry(if linked.contains(&u) { (true, col_of(u)) } else { (false, u) }).or_default().push(k);
    }
    for ((in_column, g), mut ks) in groups {
        let span = |k: &usize| (ends_at[&(*k, true)].1 - ends_at[&(*k, false)].1).abs();
        ks.sort_by(|a, b| span(a).total_cmp(&span(b)).then(a.cmp(b)));
        let mut apex = 14.0 + if in_column { xs[g] + widths[g] } else { at.boxes[&g].right() };
        for k in ks {
            let (from, to) = (ends_at[&(k, true)], ends_at[&(k, false)]);
            // Out, down and back, with round corners: clear of the labels of those inside it.
            let turn = ((from.1 - to.1).abs() / 2.0).min(8.0);
            let dy = if to.1 >= from.1 { turn } else { -turn };
            let path = format!(
                "M{:.1},{:.1} H{:.1} Q{apex:.1},{:.1} {apex:.1},{:.1} V{:.1} Q{apex:.1},{:.1} {:.1},{:.1} H{:.1}",
                from.0,
                from.1,
                apex - turn,
                from.1,
                from.1 + dy,
                to.1 - dy,
                to.1,
                apex - turn,
                to.1,
                to.0
            );
            let mid = (from.1 + to.1) / 2.0;
            line(k, path, (!texts[k].is_empty()).then_some((apex + 5.0, mid + 4.0, "start")));
            apex += label_w(k) + 26.0;
        }
    }
    // Screens that open each other, on the left.
    for k in (0..ends.len()).filter(|k| is_nav(*k)) {
        let (from, to) = (ends_at[&(k, true)], ends_at[&(k, false)]);
        let hx = from.0.min(to.0) - 18.0 - ((from.1 - to.1).abs() / 30.0).min(24.0);
        line(
            k,
            format!("M{:.1},{:.1} C{hx:.1},{:.1} {hx:.1},{:.1} {:.1},{:.1}", from.0, from.1, from.1, to.1, to.0, to.1),
            None,
        );
    }
    // From a view that's only listed: up out of the strip.
    for k in (0..ends.len()).filter(|k| stray(*k) && m.links[*k].kind != LinkKind::Never) {
        let (a, b) = (at.boxes[&ends[k].0], at.boxes[&ends[k].1]);
        let from = (a.x + a.w / 2.0, a.y);
        let right = b.x < from.0;
        let y = m.links[k].to_row.as_ref().and_then(|r| at.rows.get(r)).copied().unwrap_or(b.y + (b.h / 2.0).min(16.0));
        let to = (side_x(b, right), y);
        let out = if right { to.0 + 60.0 } else { to.0 - 60.0 };
        line(
            k,
            format!(
                "M{:.1},{:.1} C{:.1},{:.1} {out:.1},{:.1} {:.1},{:.1}",
                from.0,
                from.1,
                from.0,
                from.1 - 60.0,
                to.1,
                to.0,
                to.1
            ),
            None,
        );
    }
    // Prohibitions over the top, down the gap beside a box that isn't the first of its column.
    for (j, k) in nevers.iter().enumerate() {
        let lane = TOP + 4.0 + j as f64 * 15.0;
        let rise = |i: usize, row: &Option<String>| -> (f64, String, String) {
            let r = at.boxes[&i];
            let free = !at.boxes.iter().any(|(o, b)| *o != i && b.y < r.y && b.x < r.right() && b.right() > r.x);
            if free && row.is_none() {
                let x = r.x + r.w / 2.0 + j as f64 * 6.0;
                (x, format!("{:.1}", r.y), String::new())
            } else {
                let y = row.as_ref().and_then(|x| at.rows.get(x)).copied().unwrap_or(r.y + 14.0);
                (r.x - 12.0 - j as f64 * 4.0, format!("{y:.1}"), format!("{:.1}", r.x))
            }
        };
        let ((ax, ay, ain), (bx, by, bin)) =
            (rise(ends[*k].0, &m.links[*k].from_row), rise(ends[*k].1, &m.links[*k].to_row));
        let start = if ain.is_empty() { format!("M{ax:.1},{ay}") } else { format!("M{ain},{ay} H{ax:.1}") };
        let end = if bin.is_empty() { String::new() } else { format!(" H{bin}") };
        line(*k, format!("{start} V{lane:.1} H{bx:.1} V{by}{end}"), Some(((ax + bx) / 2.0, lane + 4.0, "middle")));
    }
    s.body.push_str(&drawn);
    s.body.push_str(&lines);
    s.body.push_str(&labels);

    // ------------------------------------------------------------ notes and key
    s.w = s.w.max(if m.notes.is_empty() { 360.0 } else { 520.0 });
    let mut y = height - 4.0;
    for (i, nt) in m.notes.iter().enumerate() {
        let bad = nt.mark == Mark::Bad;
        let body = wrap_words(&nt.text, ((s.w - 100.0) / 5.5) as usize, 3);
        let h = body.len() as f64 * 14.0 + 8.0;
        let _ = write!(s.body, "<g class=\"fg-note\" data-note=\"{i}\"><title>{}</title><rect class=\"a-note{}\" x=\"16\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{h:.1}\" rx=\"4\"/>", esc(&nt.text), if bad { " bad" } else { "" }, s.w - 32.0);
        text_el(&mut s.body, 24.0, y + 15.0, if bad { "a-s a-b a-bad" } else { "a-s a-b" }, "start", nt.kind);
        for (j, l) in body.iter().enumerate() {
            text_el(&mut s.body, 84.0, y + 15.0 + j as f64 * 14.0, "a-s", "start", l);
        }
        s.body.push_str("</g>");
        y += h + 5.0;
    }
    s.h = y + 4.0;
    key_to(&mut s, m, &d.lined);
    let _ = write!(
        s.body,
        "<style>{MAP_STYLE}{}</style>",
        if m.nodes.iter().any(|n| n.kind == CKind::View) { SITE_STYLE } else { "" }
    );
    s.finish(
        &if m.view == "system" { "The system".to_string() } else { format!("Contracts of {}", m.package) },
        standalone,
    )
}

/// The key under the drawing: only the marks it uses.
fn key_to(s: &mut Svg, m: &ContractMap, lined: &BTreeSet<usize>) {
    let node = |k: &[CKind]| m.nodes.iter().any(|n| k.contains(&n.kind) && !n.quiet);
    let part = m
        .nodes
        .iter()
        .any(|n| n.kind.frame() && m.chips_with(lined, &n.id, None).iter().any(|i| m.partial(&m.promises[*i], &n.id)));
    let system = m.view == "system";
    let link = |k: &[LinkKind]| m.links.iter().any(|l| k.contains(&l.kind));
    let items: Vec<(&str, &str)> = [
        (node(&[CKind::Contract, CKind::Surface]), "frame", "a contract, its providers inside"),
        (node(&[CKind::External]), "ext", "provided outside the system"),
        (
            node(&[CKind::Component, CKind::View, CKind::Store]),
            "box",
            if system { "holds data" } else { "does work or holds data" },
        ),
        (node(&[CKind::Package]), "pkg", if system { "a subsystem or package" } else { "another package" }),
        (node(&[CKind::Sketch]), "sketch", "a prototype"),
        (link(&[LinkKind::Calls, LinkKind::Writes, LinkKind::Reads]), "a-e", "calls, writes, reads"),
        (link(&[LinkKind::Provides]), "a-e dash", if system { "provides its contract" } else { "also provides" }),
        (m.links.iter().any(|l| l.mark == Mark::Bad), "a-e bad", "goes up a layer"),
        (link(&[LinkKind::Via]), "a-e check arrow", "only through something"),
        (
            m.links.iter().any(|l| l.kind == LinkKind::Check && l.from_row.is_none()),
            "a-e check arrow",
            "checked against",
        ),
        (
            m.links.iter().any(|l| l.kind == LinkKind::Check && l.from_row.is_some()),
            "a-e check",
            "a promise about both",
        ),
        (link(&[LinkKind::Never]), "a-e never", "✕ must never use"),
        (
            m.nodes.iter().any(|n| {
                !m.chips_with(lined, &n.id, None).is_empty()
                    || n.rows.iter().any(|r| !m.chips_with(lined, &n.id, Some(&r.id)).is_empty())
            }),
            "chip",
            "a named promise about it",
        ),
        (part, "part", "for some providers only"),
    ]
    .into_iter()
    .filter(|x| x.0)
    .map(|x| (x.1, x.2))
    .collect();
    let (mut x, mut y) = (16.0, s.h + 8.0);
    let full = s.w;
    for (k, what) in &items {
        let w = 42.0 + wide(what, "a-s") + 18.0;
        if x + w > full && x > 16.0 {
            x = 16.0;
            y += 21.0;
        }
        let _ = match *k {
            "frame" => write!(s.body, "<rect class=\"a-frame\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"4\"/>"),
            "ext" => write!(s.body, "<rect class=\"a-frame ext\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"4\"/>"),
            "box" => write!(s.body, "<rect class=\"a-node\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"3\"/>"),
            "sketch" => write!(s.body, "<rect class=\"a-frame sketch\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"4\"/>"),
            "pkg" => write!(s.body, "<path class=\"a-node\" d=\"M{:.1},{:.1} v-4 h10 l4,4\"/><rect class=\"a-node\" x=\"{x:.1}\" y=\"{:.1}\" width=\"30\" height=\"11\" rx=\"2\"/>", x + 3.0, y + 4.0, y + 4.0),
            "part" => write!(s.body, "<rect class=\"a-promise part\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"7.5\"/>"),
            "chip" => write!(s.body, "<rect class=\"a-promise\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"30\" height=\"15\" rx=\"7.5\"/>"),
            line => write!(s.body, "<path class=\"{line}\" d=\"M{x:.1},{0:.1} H{1:.1}\"{2}/>", y + 7.5, x + 30.0, match line { "a-e check" => "", "a-e bad" => " marker-end=\"url(#arb)\"", _ => " marker-end=\"url(#ar)\"" }),
        };
        text_el(&mut s.body, x + 37.0, y + 11.5, "a-s", "start", what);
        x += w;
    }
    s.h = if items.is_empty() { s.h } else { y + 24.0 };
}

/// The promise tables as HTML, in the classes of `render::html`.
pub fn tables_html(m: &ContractMap) -> String {
    let mut o = String::new();
    for t in m.tables.iter() {
        o.push_str("<div class=\"tw\"><table><thead><tr>");
        let _ = write!(o, "<th>{}</th><th>Says</th>", esc(&t.title));
        for p in &t.providers {
            let _ = write!(o, "<th class=\"c\">{}</th>", esc(&m.called(p, None)));
        }
        o.push_str("</tr></thead><tbody>");
        let mut group: Option<&str> = None;
        for i in &t.rows {
            let p = &m.promises[*i];
            if group != Some(&p.group) {
                let _ = write!(
                    o,
                    "<tr><td colspan=\"{}\"><span class=\"muted\">{}</span></td></tr>",
                    t.providers.len() + 2,
                    esc(&p.group)
                );
                group = Some(&p.group);
            }
            let more: Vec<String> =
                [p.under.as_ref().map(|u| format!("under {u}")), p.tol.as_ref().map(|t| format!("tol {t}"))]
                    .into_iter()
                    .flatten()
                    .collect();
            let _ = write!(
                o,
                "<tr><td class=\"name{}\">{}</td><td>{}",
                if p.mark == Mark::Bad { " bad" } else { "" },
                esc(&p.name),
                esc(&p.says)
            );
            if !more.is_empty() {
                let _ = write!(o, "<span class=\"n\">{}</span>", esc(&more.join(" · ")));
            }
            o.push_str("</td>");
            for c in &t.providers {
                let _ = write!(o, "<td class=\"c\">{}</td>", if p.binds.contains(c) { "●" } else { "–" });
            }
            o.push_str("</tr>");
        }
        o.push_str("</tbody></table></div>");
    }
    o
}
