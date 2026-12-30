//! Checks SARIF output against the required properties of SARIF 2.1.0 (no schema download: the
//! `required` lists for the pieces `assay` writes), and that every path is relative. Shared by
//! the unit tests and `tests/sarif.rs`.

#![allow(dead_code)]

fn need(bad: &mut Vec<String>, at: &str, v: &serde_json::Value, keys: &[&str]) {
    for k in keys {
        if v.get(*k).is_none() {
            bad.push(format!("{at}: missing `{k}`"));
        }
    }
}

/// What is wrong with `doc`, one line each; empty if it is fine.
pub fn sarif_problems(doc: &serde_json::Value) -> Vec<String> {
    let mut bad = Vec::new();
    need(&mut bad, "log", doc, &["version", "runs"]);
    if doc["version"] != "2.1.0" {
        bad.push("log: version isn't 2.1.0".into());
    }
    let runs = doc["runs"].as_array().cloned().unwrap_or_default();
    for (i, run) in runs.iter().enumerate() {
        need(&mut bad, &format!("runs[{i}]"), run, &["tool"]);
        need(&mut bad, &format!("runs[{i}].tool"), &run["tool"], &["driver"]);
        need(&mut bad, &format!("runs[{i}].tool.driver"), &run["tool"]["driver"], &["name"]);
        for (j, r) in run["tool"]["driver"]["rules"].as_array().into_iter().flatten().enumerate() {
            need(&mut bad, &format!("rules[{j}]"), r, &["id"]);
        }
        let ids: Vec<&str> =
            run["tool"]["driver"]["rules"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_str()).collect();
        for (j, r) in run["results"].as_array().into_iter().flatten().enumerate() {
            let at = format!("results[{j}]");
            need(&mut bad, &at, r, &["message"]);
            need(&mut bad, &format!("{at}.message"), &r["message"], &["text"]);
            if !["error", "warning", "note", "none"].contains(&r["level"].as_str().unwrap_or("")) {
                bad.push(format!("{at}: level isn't error, warning, note or none"));
            }
            if !r["ruleId"].as_str().is_some_and(|id| ids.contains(&id)) {
                bad.push(format!("{at}: ruleId isn't one of the run's rules"));
            }
            let places = r["locations"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(r["relatedLocations"].as_array().into_iter().flatten());
            for (k, l) in places.enumerate() {
                let p = &l["physicalLocation"];
                need(&mut bad, &format!("{at} location {k}"), p, &["artifactLocation", "region"]);
                match p["artifactLocation"]["uri"].as_str() {
                    None => bad.push(format!("{at} location {k}: no uri")),
                    Some(u) if u.starts_with('/') || u.contains(':') || u.contains('\\') => {
                        bad.push(format!("{at} location {k}: `{u}` isn't a relative path"))
                    }
                    Some(_) => {}
                }
                if p["region"]["startLine"].as_u64().is_none_or(|n| n < 1) {
                    bad.push(format!("{at} location {k}: startLine must be 1 or more"));
                }
            }
            for s in r["suppressions"].as_array().into_iter().flatten() {
                if s["kind"] != "inSource" && s["kind"] != "external" {
                    bad.push(format!("{at}: suppression kind isn't inSource or external"));
                }
            }
        }
    }
    bad
}
