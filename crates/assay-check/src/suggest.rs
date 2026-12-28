//! Near names, for "did you mean": a misspelt name is usually an edit or two from the one meant.

/// Edits (insert, delete, substitute, or swap two neighbours) from `a` to `b`, by character.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // Three rows of the table: two back, for a swap.
    let mut d2 = vec![0; b.len() + 1];
    let mut d1: Vec<usize> = (0..=b.len()).collect();
    let mut d0 = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        d0[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d0[j] = (d1[j] + 1).min(d0[j - 1] + 1).min(d1[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d0[j] = d0[j].min(d2[j - 2] + 1);
            }
        }
        std::mem::swap(&mut d2, &mut d1);
        std::mem::swap(&mut d1, &mut d0);
    }
    d1[b.len()]
}

/// The candidate nearest `name` when it's near enough to be the one meant: the same but for
/// case, or within a third of the name's length (at least one edit). Ties go to the first.
pub fn closest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).max(1);
    let lower = name.to_lowercase();
    let mut best: Option<(usize, &str)> = None;
    for c in candidates {
        if c == name || c.is_empty() {
            continue;
        }
        let d = if c.to_lowercase() == lower { 0 } else { distance(name, c) };
        if d <= limit && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("price", "price"), 0);
        assert_eq!(distance("prcie", "price"), 1);
        assert_eq!(distance("pirce", "price"), 1);
        assert_eq!(distance("pric", "price"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
    }

    #[test]
    fn closest_names() {
        let names = ["Order", "OrderId", "total", "status"];
        assert_eq!(closest("Ordr", names), Some("Order"));
        assert_eq!(closest("order", names), Some("Order"));
        assert_eq!(closest("totl", names), Some("total"));
        assert_eq!(closest("stauts", names), Some("status"));
        assert_eq!(closest("xyz", names), None);
        assert_eq!(closest("Order", names), None);
        // Short names allow one edit only.
        assert_eq!(closest("ab", ["xy"]), None);
    }
}
