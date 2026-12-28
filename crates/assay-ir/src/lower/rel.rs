//! Relational forms (`increasing`, `decreasing`, `convex`, `concave`, `homogeneous`, `slope`):
//! inlining `let`s and perturbing input paths while respecting inner binders.

use super::{Cx, Lw};
use crate::*;
use assay_syntax::ast;

impl<'a, 'n> Lw<'a, 'n> {
    /// The relational forms: `e` as a function of the inputs at `paths`. Each path must be a
    /// generated input or a field of one (`m.spot`). With `scale`, each input is multiplied by the
    /// variable; otherwise it is replaced by it. `let`s are inlined, so the function
    /// recomputes them from the varied input.
    pub(super) fn vary(
        &mut self,
        whole: &ast::Expr,
        e: &ast::Expr,
        paths: &[&ast::Expr],
        cx: &Cx,
        scale: bool,
    ) -> Option<(String, Vec<Expr>, Expr)> {
        let var =
            ["x", "k", "t", "x1", "x2"].iter().find(|v| cx.local(v).is_none()).copied().unwrap_or("x_").to_string();
        let var = if scale && var == "x" {
            if cx.local("k").is_none() {
                "k".to_string()
            } else {
                var
            }
        } else {
            var
        };
        let body = inline(&self.expr(e, cx), &cx.lets);
        let mut at = Vec::new();
        let mut f = body;
        for p in paths {
            let lowered = self.expr(p, cx);
            let Some(path) = lowered.path().filter(|p| cx.gens.contains(&p[0])) else {
                let o = self.origin(whole.span.start);
                self.note(format!(
                    "{}:{}: `{}` varies `{}`, which isn't a generated input or a field of one (like `m.spot`), so it isn't lowered",
                    o.file,
                    o.line,
                    self.src(whole.span),
                    self.src(p.span)
                ));
                return None;
            };
            let to = if scale {
                Expr::Arith { arith: ArithOp::Mul, a: Box::new(Expr::var(&var)), b: Box::new(lowered.clone()) }
            } else {
                Expr::var(&var)
            };
            f = perturb(&f, &path, &to);
            at.push(lowered);
        }
        Some((var, at, f))
    }
}

/// Replaces each free `let` variable by its value, recursively (using only prior bindings
/// `lets[..idx]` to avoid infinite recursion on shadowed `let`s, and stopping whenever an
/// inner binder shadows a name).
fn inline(e: &Expr, lets: &[(String, Expr)]) -> Expr {
    let mut shadowed = Vec::new();
    inline_inner(e, lets, &mut shadowed)
}

fn inline_inner(e: &Expr, lets: &[(String, Expr)], shadowed: &mut Vec<String>) -> Expr {
    match e {
        Expr::Var { name } => {
            if shadowed.iter().any(|s| s == name) {
                return e.clone();
            }
            if let Some(idx) = lets.iter().rposition(|(n, _)| n == name) {
                return inline(&lets[idx].1, &lets[..idx]);
            }
            e.clone()
        }
        Expr::Forall { var, coll, pred } => {
            let coll = Box::new(inline_inner(coll, lets, shadowed));
            shadowed.push(var.clone());
            let pred = Box::new(inline_inner(pred, lets, shadowed));
            shadowed.pop();
            Expr::Forall { var: var.clone(), coll, pred }
        }
        Expr::Filter { coll, row, pred } => {
            let coll = Box::new(inline_inner(coll, lets, shadowed));
            shadowed.push(row.clone());
            let pred = Box::new(inline_inner(pred, lets, shadowed));
            shadowed.pop();
            Expr::Filter { coll, row: row.clone(), pred }
        }
        Expr::Let { name, value, body } => {
            let value = Box::new(inline_inner(value, lets, shadowed));
            shadowed.push(name.clone());
            let body = Box::new(inline_inner(body, lets, shadowed));
            shadowed.pop();
            Expr::Let { name: name.clone(), value, body }
        }
        Expr::Implies { a, b } => {
            let la = inline_inner(a, lets, shadowed);
            let mark = shadowed.len();
            a.collect_is_binds(shadowed);
            let lb = inline_inner(b, lets, shadowed);
            shadowed.truncate(mark);
            Expr::Implies { a: Box::new(la), b: Box::new(lb) }
        }
        Expr::Rel { rel, var, at, f } => {
            let at = Box::new(inline_inner(at, lets, shadowed));
            shadowed.push(var.clone());
            let f = Box::new(inline_inner(f, lets, shadowed));
            shadowed.pop();
            Expr::Rel { rel: rel.clone(), var: var.clone(), at, f }
        }
        Expr::Slope { var, at, f } => {
            let at = Box::new(inline_inner(at, lets, shadowed));
            shadowed.push(var.clone());
            let f = Box::new(inline_inner(f, lets, shadowed));
            shadowed.pop();
            Expr::Slope { var: var.clone(), at, f }
        }
        Expr::Homogeneous { var, at, f } => {
            let at = at.iter().map(|x| inline_inner(x, lets, shadowed)).collect();
            shadowed.push(var.clone());
            let f = Box::new(inline_inner(f, lets, shadowed));
            shadowed.pop();
            Expr::Homogeneous { var: var.clone(), at, f }
        }
        _ => e.map_children(&mut |c| inline_inner(c, lets, shadowed)),
    }
}

/// `e` with the input at `path` (`m.spot`) set to `to`: every free use of `m` becomes
/// `m with { spot: to }`. Stops substituting when entering a binder that shadows `path[0]`.
fn perturb(e: &Expr, path: &[String], to: &Expr) -> Expr {
    fn build(base: Expr, rest: &[String], to: &Expr) -> Expr {
        let value = if rest.len() == 1 {
            to.clone()
        } else {
            build(Expr::Field { of: Box::new(base.clone()), name: rest[0].clone() }, &rest[1..], to)
        };
        Expr::Update { of: Box::new(base), fields: vec![Named { name: rest[0].clone(), value }] }
    }
    let root = &path[0];
    match e {
        Expr::Var { name } if name == root => {
            if path.len() == 1 {
                to.clone()
            } else {
                build(e.clone(), &path[1..], to)
            }
        }
        Expr::Forall { var, coll, pred } => Expr::Forall {
            var: var.clone(),
            coll: Box::new(perturb(coll, path, to)),
            pred: Box::new(if var == root { (**pred).clone() } else { perturb(pred, path, to) }),
        },
        Expr::Filter { coll, row, pred } => Expr::Filter {
            coll: Box::new(perturb(coll, path, to)),
            row: row.clone(),
            pred: Box::new(if row == root { (**pred).clone() } else { perturb(pred, path, to) }),
        },
        Expr::Let { name, value, body } => Expr::Let {
            name: name.clone(),
            value: Box::new(perturb(value, path, to)),
            body: Box::new(if name == root { (**body).clone() } else { perturb(body, path, to) }),
        },
        Expr::Implies { a, b } => Expr::Implies {
            a: Box::new(perturb(a, path, to)),
            b: Box::new(if a.is_binds(root) { (**b).clone() } else { perturb(b, path, to) }),
        },
        Expr::Rel { rel, var, at, f } => Expr::Rel {
            rel: rel.clone(),
            var: var.clone(),
            at: Box::new(perturb(at, path, to)),
            f: Box::new(if var == root { (**f).clone() } else { perturb(f, path, to) }),
        },
        Expr::Slope { var, at, f } => Expr::Slope {
            var: var.clone(),
            at: Box::new(perturb(at, path, to)),
            f: Box::new(if var == root { (**f).clone() } else { perturb(f, path, to) }),
        },
        Expr::Homogeneous { var, at, f } => Expr::Homogeneous {
            var: var.clone(),
            at: at.iter().map(|x| perturb(x, path, to)).collect(),
            f: Box::new(if var == root { (**f).clone() } else { perturb(f, path, to) }),
        },
        _ => e.map_children(&mut |c| perturb(c, path, to)),
    }
}
