//! Layout algorithms for the contract map: view sitemap steps, column seating, and graph ranks.

use super::model::{Anchor, CKind, CLink, CNode, ContractMap, LinkKind};
use std::collections::{BTreeMap, BTreeSet};

/// The fewest steps from any of `roots` to each thing the `edges` lead to, and the edge that
/// gets there first. Breadth first, in the order given; what's in `seen` stays as it is.
pub(crate) fn first_ways<'a>(
    seen: &mut BTreeMap<&'a str, (usize, Option<usize>)>,
    roots: &[&'a str],
    edges: &[(&'a str, &'a str)],
) {
    let mut queue: Vec<&str> = Vec::new();
    for r in roots {
        if !seen.contains_key(r) {
            seen.insert(r, (0, None));
            queue.push(r);
        }
    }
    let mut i = 0;
    while let Some(cur) = queue.get(i).copied() {
        let next = seen[cur].0 + 1;
        for (k, (_, to)) in edges.iter().enumerate().filter(|(_, (from, _))| *from == cur) {
            if !seen.contains_key(to) {
                seen.insert(to, (next, Some(k)));
                queue.push(to);
            }
        }
        i += 1;
    }
}

/// How each view is reached. Ways in are the `@entry` views, and any that another package opens.
/// In a package with no `@entry`, they're the views no other view opens.
pub(super) fn steps(m: &mut ContractMap, entries: &[String]) {
    let views: Vec<&CNode> = m.nodes.iter().filter(|n| n.kind == CKind::View).collect();
    let is_view = |id: &str| views.iter().any(|n| n.id == id);
    let opens: Vec<&CLink> = m.links.iter().filter(|l| l.kind == LinkKind::Opens).collect();
    let between: Vec<&CLink> = opens.iter().copied().filter(|l| is_view(&l.from)).collect();
    let edges: Vec<(&str, &str)> = between.iter().map(|l| (l.from.as_str(), l.to.as_str())).collect();
    let here: Vec<&str> = views.iter().filter(|n| n.package.is_none()).map(|n| n.id.as_str()).collect();
    let mut seen = BTreeMap::new();
    let roots: Vec<&str> = if entries.is_empty() {
        here.iter().copied().filter(|v| !edges.iter().any(|(from, to)| to == v && from != v)).collect()
    } else {
        entries.iter().map(String::as_str).collect()
    };
    first_ways(&mut seen, &roots, &edges);
    let outside: Vec<&str> =
        here.iter().copied().filter(|v| opens.iter().any(|l| l.to == *v && !is_view(&l.from))).collect();
    first_ways(&mut seen, &outside, &edges);
    if entries.is_empty() {
        // Views that only open each other: the first declared stands for a way in.
        for v in &here {
            first_ways(&mut seen, &[v], &edges);
        }
    }
    let found: Vec<(String, usize, Option<Anchor>)> = seen
        .into_iter()
        .map(|(id, (d, way))| {
            (id.to_string(), d, way.map(|k| Anchor { node: between[k].from.clone(), row: between[k].from_row.clone() }))
        })
        .collect();
    for (id, d, way) in found {
        if let Some(n) = m.nodes.iter_mut().find(|n| n.id == id) {
            (n.depth, n.opened_by) = (Some(d), way);
        }
    }
}

/// The views column by column, each column in the order of the views that open them, then of
/// the actions that do. Ways in are as declared.
pub(super) fn seats(m: &ContractMap) -> BTreeMap<&str, usize> {
    let mut at: BTreeMap<&str, usize> = BTreeMap::new();
    for d in 0..=m.nodes.iter().filter_map(|n| n.depth).max().unwrap_or(0) {
        let mut column: Vec<&CNode> = m.nodes.iter().filter(|n| n.depth == Some(d)).collect();
        column.sort_by_key(|n| (n.opened_by.as_ref().and_then(|a| at.get(a.node.as_str()).copied()), m.way_in(n)));
        for n in column {
            at.insert(&n.id, at.len());
        }
    }
    at
}

/// Drop back-edges to earlier-declared nodes when they close a cycle, producing a DAG.
fn acyclic_edges(next: &[BTreeSet<usize>]) -> Vec<Vec<usize>> {
    let reaches = |from: usize, to: usize| {
        let (mut seen, mut todo) = (BTreeSet::new(), vec![from]);
        while let Some(x) = todo.pop() {
            if x == to {
                return true;
            }
            if seen.insert(x) {
                todo.extend(next[x].iter().copied());
            }
        }
        false
    };
    (0..next.len()).map(|a| next[a].iter().copied().filter(|b| *b > a || !reaches(*b, a)).collect()).collect()
}

/// Longest path from sources in a DAG.
fn longest_path_ranks(kept: &[Vec<usize>]) -> Vec<usize> {
    let n = kept.len();
    let mut rank = vec![0usize; n];
    for _ in 0..n {
        for a in 0..n {
            for &b in &kept[a] {
                rank[b] = rank[b].max(rank[a] + 1);
            }
        }
    }
    rank
}

/// Pull each node as close to the nearest node it calls as its current rank allows, keeping lines short.
fn pull_towards_targets(kept: &[Vec<usize>], rank: &mut [usize]) {
    let n = kept.len();
    for _ in 0..n {
        for a in 0..n {
            if let Some(r) = kept[a].iter().map(|b| rank[*b]).min() {
                rank[a] = rank[a].max(r.saturating_sub(1));
            }
        }
    }
}

/// Which column each thing is in: a caller left of what it calls, as close as it can be, and
/// what the system touches (stores, externals) last. A contract and its providers move as one.
/// Views come first, by their steps from a way in, and everything else is right of them.
pub(crate) fn columns(m: &mut ContractMap) {
    let n = m.nodes.len();
    let index: BTreeMap<String, usize> = m.nodes.iter().enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
    let unit: Vec<usize> = (0..n).map(|i| m.nodes[i].inside.as_ref().map_or(i, |x| index[x])).collect();
    let mut next: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    let caller: Vec<bool> =
        m.nodes.iter().map(|x| x.kind == CKind::Package && !m.links.iter().any(|l| l.to == x.id)).collect();
    let deepest = m.nodes.iter().filter_map(|n| n.depth).max();
    // Views, and the packages that use this one, have columns of their own.
    let apart: Vec<bool> = (0..n)
        .map(|i| deepest.is_some() && (caller[i] || m.nodes[i].depth.is_some() || m.nodes[i].unreached()))
        .collect();
    for l in m
        .links
        .iter()
        .filter(|l| matches!(l.kind, LinkKind::Calls | LinkKind::Writes | LinkKind::Reads) && !apart[index[&l.from]])
    {
        let (a, b) = (unit[index[&l.from]], unit[index[&l.to]]);
        if a != b {
            next[a].insert(b);
        }
    }
    let kept = acyclic_edges(&next);
    let last = |i: usize| {
        unit[i] == i
            && kept[i].is_empty()
            && next[i].is_empty()
            && matches!(m.nodes[i].kind, CKind::Store | CKind::External)
    };
    let mut rank = longest_path_ranks(&kept);
    let others = (0..n).filter(|i| unit[*i] == *i && !last(*i) && !apart[*i]).map(|i| rank[i] + 1).max().unwrap_or(0);
    for i in (0..n).filter(|i| last(*i)) {
        rank[i] = others;
    }
    pull_towards_targets(&kept, &mut rank);
    // Other packages are callers from outside: all on the left.
    for i in (0..n).filter(|i| caller[*i]) {
        rank[i] = 0;
    }
    if let Some(deepest) = deepest {
        let first = usize::from(caller.contains(&true));
        for i in 0..n {
            rank[i] = match m.nodes[i].depth {
                Some(d) => first + d,
                None if caller[i] => 0,
                None if m.nodes[i].unreached() => first,
                None => first + deepest + 1 + rank[i],
            };
        }
    }
    // Leave out columns nothing is in.
    let used: BTreeSet<usize> = (0..n).map(|i| rank[unit[i]]).collect();
    for i in 0..n {
        let r = rank[unit[i]];
        m.nodes[i].col = used.iter().position(|x| *x == r).unwrap_or(0);
    }
}
