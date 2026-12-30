//! Which tables a string of SQL reads and writes: a small scanner for a few keywords, not a
//! SQL parser.
//!
//! `INSERT INTO t`, `UPDATE t`, `DELETE FROM t`, `MERGE INTO t` and `REPLACE INTO t` write `t`;
//! `FROM t` and `JOIN t` (and `USING t` of a `DELETE` or `MERGE`) read it. `UPDATE t SET a = …`
//! writes column `t.a`; every other form of column stays at the table.
//!
//! The scanner **fails closed**: whenever it meets something it can't read as one of those
//! (a statement it doesn't know, a table named by a placeholder or a function, text with no
//! SQL in it) it returns `None`, and the caller keeps the coarse "any table" fact. It may
//! name a read too many (`FROM` in an odd place), never leave a write out. Any write keyword in
//! a form it doesn't fully recognise (`UPDATE LOW_PRIORITY t`, `UPDATE a, b SET …`,
//! `SELECT … INTO t`, `REPLACE t SELECT …`) is unreadable, never skipped.
//!
//! The dialect isn't known, so a string or comment that one dialect would end differently
//! from another makes the whole text unreadable (a `\` in a string, `#`, `--x`, `/*!`, a nested
//! `/*`). A schema-qualified name (`audit.orders`) is unreadable too: schemas are not yet
//! supported. SQL functions, procedures and triggers are out of scope: what a function's body
//! does isn't seen (`SELECT purge_orders() FROM a` reads `a`).

use std::collections::HashSet;

/// One table access in a piece of SQL.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Access {
    pub write: bool,
    pub table: String,
    /// Only for a write: the column `UPDATE … SET` names.
    pub column: Option<String>,
}

impl Access {
    /// The effect in the spec's words: `db.read(orders)`, `db.write(orders.status)`.
    pub fn effect(&self) -> String {
        let op = if self.write { "write" } else { "read" };
        match &self.column {
            Some(c) => format!("db.{op}({}.{c})", self.table),
            None => format!("db.{op}({})", self.table),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A bare word, upper-cased: a keyword or an unquoted name (SQL folds unquoted names).
    Word(String),
    /// A quoted name (`"t"`, `` `t` ``, `[t]`), as written inside the quotes.
    Quoted(String),
    /// A string literal or a number: data, whatever it holds.
    Data,
    /// `$1`, `?`, `:name`, `@name`: a value supplied later.
    Param,
    Punct(char),
}

/// Lexes `sql`. Returns `None` for anything whose meaning depends on the SQL dialect, so that
/// every dialect agrees on what is left: a `\` in a string, a `#`, a `--` not followed by
/// white space, a `/*` inside a block comment, `/*! … */`. (PostgreSQL and SQLite don't escape
/// with `\`, MySQL does; MySQL has `#` comments and `/*! … */` code; MySQL needs a space after
/// `--`; only PostgreSQL nests block comments.) Real SQL can't hide in a "string" or a
/// "comment" the scanner reads differently from the database.
fn lex(sql: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        match ch {
            _ if ch.is_whitespace() => i += 1,
            '#' => return None,
            '-' if next == Some('-') => {
                if !c.get(i + 2).is_none_or(|n| n.is_whitespace()) {
                    return None;
                }
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                if c.get(i + 2) == Some(&'!') {
                    return None;
                }
                i += 2;
                loop {
                    match (c.get(i), c.get(i + 1)) {
                        (Some('/'), Some('*')) => return None,
                        (Some('*'), Some('/')) => {
                            i += 2;
                            break;
                        }
                        (Some(_), _) => i += 1,
                        (None, _) => return None, // unterminated
                    }
                }
            }
            '\'' | '"' => {
                // A string (or, in `"…"`, a quoted name): doubled quotes are one, a `\` is
                // not read at all.
                let name_quote = ch == '"';
                i += 1;
                let mut name = String::new();
                loop {
                    match c.get(i) {
                        Some(&q) if q == ch && c.get(i + 1) == Some(&ch) => {
                            name.push(ch);
                            i += 2;
                        }
                        Some(&q) if q == ch => {
                            i += 1;
                            break;
                        }
                        Some('\\') | None => return None,
                        Some(&x) => {
                            name.push(x);
                            i += 1;
                        }
                    }
                }
                if !name_quote {
                    out.push(Tok::Data);
                } else if name.is_empty() {
                    return None;
                } else {
                    out.push(Tok::Quoted(name));
                }
            }
            '`' | '[' => {
                let close = if ch == '[' { ']' } else { '`' };
                i += 1;
                let mut name = String::new();
                loop {
                    match c.get(i) {
                        Some(&q) if q == close && close != ']' && c.get(i + 1) == Some(&close) => {
                            name.push(close);
                            i += 2;
                        }
                        Some(&q) if q == close => {
                            i += 1;
                            break;
                        }
                        Some(&x) => {
                            name.push(x);
                            i += 1;
                        }
                        None => return None,
                    }
                }
                // `[` is also an array subscript in PostgreSQL; with nothing to read inside, it
                // is not a name.
                if name.is_empty() {
                    return None;
                }
                out.push(Tok::Quoted(name));
            }
            '$' => {
                // `$1` is a parameter; `$tag$ … $tag$` a string.
                let mut j = i + 1;
                while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_') {
                    j += 1;
                }
                if j > i + 1 && c[i + 1..j].iter().all(|d| d.is_ascii_digit()) {
                    out.push(Tok::Param);
                    i = j;
                } else if c.get(j) == Some(&'$') {
                    // Searched on the characters in place: each tag is found once, so the
                    // whole lex stays linear.
                    let tag = &c[i..=j];
                    let from = j + 1;
                    let at = c[from..].windows(tag.len()).position(|w| w == tag)?;
                    i = from + at + tag.len();
                    out.push(Tok::Data);
                } else {
                    return None;
                }
            }
            '?' => {
                out.push(Tok::Param);
                i += 1;
            }
            ':' | '@'
                if next.is_some_and(|n| n.is_alphabetic() || n == '_') && c.get(i.wrapping_sub(1)) != Some(&ch) =>
            {
                // `:name`, but not `::` (a cast).
                i += 1;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                out.push(Tok::Param);
            }
            _ if ch.is_alphabetic() || ch == '_' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$') {
                    i += 1;
                }
                // SQL folds ASCII letters only: `dıstinct` (dotless i) is not `DISTINCT`.
                out.push(Tok::Word(c[start..i].iter().collect::<String>().to_ascii_uppercase()));
            }
            _ if ch.is_ascii_digit() => {
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '.' || c[i] == '_') {
                    i += 1;
                }
                out.push(Tok::Data);
            }
            _ => {
                out.push(Tok::Punct(ch));
                i += 1;
            }
        }
    }
    Some(out)
}

/// Words that end a table's alias, so a bare word after a table isn't taken for one.
const NOT_ALIAS: &[&str] = &[
    "WHERE",
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "CROSS",
    "NATURAL",
    "OUTER",
    "ON",
    "USING",
    "GROUP",
    "ORDER",
    "LIMIT",
    "UNION",
    "SET",
    "RETURNING",
    "HAVING",
    "OFFSET",
    "FOR",
    "INTERSECT",
    "EXCEPT",
    "WINDOW",
    "FETCH",
    "WHEN",
    "VALUES",
    "SELECT",
    "LATERAL",
    "TABLESAMPLE",
    "FROM",
    "INTO",
    "DELETE",
    "UPDATE",
    "INSERT",
    "MERGE",
    "WITH",
    "LOCK",
    "STRAIGHT_JOIN",
    "PARTITION",
    "INDEXED",
    "NOT",
];

/// How a statement may start. Anything else (DDL, `COPY`, `CALL`, `PRAGMA`, `TRUNCATE`…) is
/// not read.
const STARTS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "WITH", "VALUES"];

/// The functions whose `FROM` is not a table's.
const FROM_FUNCTIONS: &[&str] = &["EXTRACT", "SUBSTRING", "TRIM", "OVERLAY", "POSITION"];

/// Words after a write keyword that change what it does (`UPDATE LOW_PRIORITY t`, `UPDATE IGNORE t`,
/// `DELETE TOP (n)`): not read.
const MODIFIERS: &[&str] = &["LOW_PRIORITY", "DELAYED", "HIGH_PRIORITY", "IGNORE", "QUICK", "TOP"];

/// Words that end a list of tables (`FROM a, b`) at the same bracket depth.
const ENDS_FROM: &[&str] = &[
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "WINDOW",
    "FOR",
    "RETURNING",
    "SET",
    "UPDATE",
    "VALUES",
    "SELECT",
];

/// How deep subqueries in a table list nest before the scanner gives up.
const MAX_DEPTH: usize = 24;

/// One level of brackets in the main loop.
struct Frame {
    /// `(` of `EXTRACT(… FROM …)` and the like: its `FROM` is not a table's.
    function: bool,
    /// A `FROM` list is open at this level: a `,` the scanner didn't follow would hide a table.
    in_from: bool,
}

struct Scan {
    t: Vec<Tok>,
    i: usize,
    out: Vec<Access>,
    /// Names a `WITH` defines: reading one isn't reading a table.
    ctes: HashSet<String>,
    /// The names of the enclosing statement, restored at each `;`.
    inherited: HashSet<String>,
    depth: usize,
}

impl Scan {
    fn word(&self, at: usize) -> Option<&str> {
        match self.t.get(at) {
            Some(Tok::Word(w)) => Some(w),
            _ => None,
        }
    }

    fn is_punct(&self, at: usize, p: char) -> bool {
        self.t.get(at) == Some(&Tok::Punct(p))
    }

    /// Whether what follows is the end of the text or one of the words and marks.
    fn next_is(&self, words: &[&str], puncts: &[char]) -> bool {
        match self.t.get(self.i) {
            None => true,
            Some(Tok::Word(w)) => words.contains(&w.as_str()),
            Some(Tok::Punct(p)) => puncts.contains(p),
            Some(_) => false,
        }
    }

    /// A table reference at `self.i`: a bare `name`, quoted or not. `Ok(None)`: a subquery's
    /// `(`. `Err`: can't be read, which includes a schema-qualified name (`audit.orders`:
    /// schemas are not yet supported) and `U&"…"`.
    fn table(&mut self) -> Result<Option<String>, ()> {
        if self.is_punct(self.i, '(') {
            return Ok(None);
        }
        let name = match self.t.get(self.i) {
            Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) => w.to_ascii_lowercase(),
            Some(Tok::Quoted(q)) => q.clone(),
            _ => return Err(()),
        };
        self.i += 1;
        if self.is_punct(self.i, '.') || self.is_punct(self.i, '&') {
            return Err(());
        }
        Ok(Some(name))
    }

    /// Skip a table's alias: `AS x`, `x`, and the column list some SQL puts after it.
    fn alias(&mut self) {
        if self.word(self.i) == Some("AS") {
            self.i += 1;
            if matches!(self.t.get(self.i), Some(Tok::Word(_) | Tok::Quoted(_))) {
                self.i += 1;
            }
        } else if let Some(Tok::Word(w)) = self.t.get(self.i) {
            if !NOT_ALIAS.contains(&w.as_str()) {
                self.i += 1;
            }
        } else if matches!(self.t.get(self.i), Some(Tok::Quoted(_))) {
            self.i += 1;
        }
    }

    fn read(&mut self, t: String) {
        if !self.ctes.contains(&t) {
            self.out.push(Access { write: false, table: t, column: None });
        }
    }

    /// The index of the `)` that closes the `(` at `open`.
    fn closing(&self, open: usize) -> Result<usize, ()> {
        let mut depth = 0usize;
        for (k, t) in self.t.iter().enumerate().skip(open) {
            match t {
                Tok::Punct('(') => depth += 1,
                Tok::Punct(')') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(k);
                    }
                }
                _ => {}
            }
        }
        Err(())
    }

    /// A parenthesised statement at `self.i` (a subquery, a CTE's body), scanned on its own;
    /// leaves `self.i` after its `)`.
    fn group(&mut self) -> Result<(), ()> {
        let end = self.closing(self.i)?;
        if self.depth >= MAX_DEPTH || end == self.i + 1 {
            return Err(());
        }
        let mut child = Scan {
            t: self.t[self.i + 1..end].to_vec(),
            i: 0,
            out: Vec::new(),
            ctes: self.ctes.clone(),
            inherited: self.ctes.clone(),
            depth: self.depth + 1,
        };
        child.run(false)?;
        self.out.append(&mut child.out);
        self.i = end + 1;
        Ok(())
    }

    /// `FROM a [alias], b …` or `JOIN a [alias]`: one or more tables, or subqueries.
    fn tables(&mut self, several: bool) -> Result<(), ()> {
        loop {
            // `FROM ONLY t`.
            if self.word(self.i) == Some("ONLY") {
                self.i += 1;
            }
            if self.is_punct(self.i, '(') {
                self.group()?;
            } else {
                let name = self.table()?.ok_or(())?;
                // A function in the table's place (`generate_series(…)`) isn't a table.
                if self.is_punct(self.i, '(') {
                    return Err(());
                }
                self.read(name);
            }
            self.alias();
            if several && self.is_punct(self.i, ',') {
                self.i += 1;
                continue;
            }
            return Ok(());
        }
    }

    /// After `SET`: the columns assigned, read ahead without moving `self.i`, so the main loop
    /// still reads every expression (a subquery in it reads tables). `None` when a form isn't
    /// `column = expression`.
    fn columns(&self) -> Option<Vec<String>> {
        let mut j = self.i;
        let mut cols = Vec::new();
        loop {
            let mut name = match self.t.get(j) {
                Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) => w.to_ascii_lowercase(),
                Some(Tok::Quoted(q)) => q.clone(),
                _ => return None,
            };
            j += 1;
            // `t.a = …` and `schema.t.a = …` name the column last.
            while self.t.get(j) == Some(&Tok::Punct('.')) {
                j += 1;
                name = match self.t.get(j) {
                    Some(Tok::Word(w)) => w.to_ascii_lowercase(),
                    Some(Tok::Quoted(q)) => q.clone(),
                    _ => return None,
                };
                j += 1;
            }
            // `a[1] = …`, `a.b = …` of a composite, `(a, b) = …` aren't plain columns.
            if self.t.get(j) != Some(&Tok::Punct('=')) {
                return None;
            }
            j += 1;
            cols.push(name);
            // The expression ends at a comma or a clause keyword outside any bracket.
            let mut depth = 0i32;
            loop {
                match self.t.get(j) {
                    None => return Some(cols),
                    Some(Tok::Punct('(' | '[' | '{')) => depth += 1,
                    Some(Tok::Punct(')' | ']' | '}')) => {
                        if depth == 0 {
                            return Some(cols);
                        }
                        depth -= 1;
                    }
                    Some(Tok::Punct(';')) if depth == 0 => return Some(cols),
                    Some(Tok::Punct(',')) if depth == 0 => break,
                    // `a IS [NOT] DISTINCT FROM b` is part of the expression.
                    Some(Tok::Word(w)) if w == "FROM" && self.word(j - 1) == Some("DISTINCT") => {}
                    Some(Tok::Word(w))
                        if depth == 0
                            && matches!(w.as_str(), "WHERE" | "FROM" | "RETURNING" | "ORDER" | "LIMIT" | "OFFSET") =>
                    {
                        return Some(cols);
                    }
                    _ => {}
                }
                j += 1;
            }
            j += 1; // the comma
        }
    }

    /// `WITH [RECURSIVE] name [(cols)] AS [[NOT] MATERIALIZED] (statement), …` at the start of a
    /// statement; leaves `self.i` at the statement they belong to. The names hold until the next `;`.
    fn with_clause(&mut self) -> Result<(), ()> {
        self.i += 1;
        let recursive = self.word(self.i) == Some("RECURSIVE");
        if recursive {
            self.i += 1;
        }
        loop {
            let name = match self.t.get(self.i) {
                Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) => w.to_ascii_lowercase(),
                Some(Tok::Quoted(q)) => q.clone(),
                _ => return Err(()),
            };
            self.i += 1;
            if self.is_punct(self.i, '(') {
                self.i = self.closing(self.i)? + 1;
            }
            if self.word(self.i) != Some("AS") {
                return Err(());
            }
            self.i += 1;
            if self.word(self.i) == Some("NOT") {
                self.i += 1;
            }
            if self.word(self.i) == Some("MATERIALIZED") {
                self.i += 1;
            }
            if !self.is_punct(self.i, '(') {
                return Err(());
            }
            // Only a recursive CTE can read itself; otherwise the name is a real table inside.
            if recursive {
                self.ctes.insert(name.clone());
            }
            self.group()?;
            self.ctes.insert(name);
            if self.is_punct(self.i, ',') {
                self.i += 1;
            } else {
                return Ok(());
            }
        }
    }

    /// After a write's target (and alias): the next token must be one that can follow it, or the
    /// statement has a form the scanner doesn't know (`UPDATE a, b SET …`, `DELETE FROM a, b`).
    fn after_target(&self, words: &[&str], puncts: &[char]) -> Result<(), ()> {
        if self.next_is(words, puncts) {
            Ok(())
        } else {
            Err(())
        }
    }

    fn run(&mut self, need_tables: bool) -> Result<(), ()> {
        let mut frames = vec![Frame { function: false, in_from: false }];
        let mut statement_start = true;
        let mut kind = String::new(); // the statement's first word, for `USING`
        let mut seen = false;
        while self.i < self.t.len() {
            if statement_start {
                match &self.t[self.i] {
                    Tok::Punct(';') => {
                        self.i += 1;
                        self.ctes = self.inherited.clone();
                        continue;
                    }
                    Tok::Punct('(') => {} // `(SELECT …) UNION …`
                    Tok::Word(w) if STARTS.contains(&w.as_str()) => {}
                    _ => return Err(()),
                }
                if self.word(self.i) == Some("WITH") {
                    self.with_clause()?;
                    match self.t.get(self.i) {
                        Some(Tok::Word(w)) if STARTS.contains(&w.as_str()) && w != "WITH" => {}
                        Some(Tok::Punct('(')) => {}
                        _ => return Err(()),
                    }
                }
                statement_start = false;
                kind = self.word(self.i).unwrap_or("").to_string();
            }
            let tok = self.t[self.i].clone();
            let prev = if self.i > 0 { self.word(self.i - 1).map(str::to_string) } else { None };
            match tok {
                Tok::Punct(';') if frames.len() == 1 => {
                    statement_start = true;
                    frames[0].in_from = false;
                    self.i += 1;
                    self.ctes = self.inherited.clone();
                }
                // A list of tables the scanner didn't follow (after `JOIN … ON …`): a table in it
                // would be missed.
                Tok::Punct(',') if frames.last().is_some_and(|f| f.in_from) => return Err(()),
                Tok::Punct('(') => {
                    let function = prev.as_deref().is_some_and(|p| FROM_FUNCTIONS.contains(&p));
                    frames.push(Frame { function, in_from: false });
                    self.i += 1;
                }
                Tok::Punct(')') => {
                    frames.pop();
                    if frames.is_empty() {
                        return Err(());
                    }
                    self.i += 1;
                }
                Tok::Word(w) => {
                    self.i += 1;
                    let prev = prev.as_deref();
                    if ENDS_FROM.contains(&w.as_str()) {
                        frames.last_mut().expect("a frame").in_from = false;
                    }
                    match w.as_str() {
                        // `WHEN … THEN UPDATE SET …` / `DELETE` / `INSERT …` of a `MERGE` act on
                        // the table it merges into, already a write.
                        "UPDATE" | "DELETE" | "INSERT" if prev == Some("THEN") && kind == "MERGE" => {}
                        "FROM" if !frames.last().is_some_and(|f| f.function) && prev != Some("DISTINCT") => {
                            seen = true;
                            self.tables(true)?;
                            frames.last_mut().expect("a frame").in_from = true;
                        }
                        "JOIN" => {
                            seen = true;
                            self.tables(false)?;
                            frames.last_mut().expect("a frame").in_from = true;
                        }
                        "USING" if matches!(kind.as_str(), "DELETE" | "MERGE") => {
                            // `USING (SELECT …)` is a source; `JOIN b USING (id)` a column list.
                            let source = !self.is_punct(self.i, '(')
                                || matches!(self.word(self.i + 1), Some(w) if STARTS.contains(&w));
                            if source {
                                seen = true;
                                self.tables(true)?;
                                frames.last_mut().expect("a frame").in_from = true;
                            }
                        }
                        // An `INTO` no `INSERT`, `REPLACE` or `MERGE` owns: `SELECT … INTO t` creates
                        // and fills a table.
                        "INTO" => return Err(()),
                        // `REPLACE(…)` is a function.
                        "REPLACE" if self.is_punct(self.i, '(') => {}
                        "INSERT" | "REPLACE" => {
                            // `INSERT [OR x] INTO t`, `INSERT IGNORE INTO t`, `REPLACE INTO t`. Any
                            // other modifier, and `INSERT t` / `REPLACE t` (no `INTO`), is a form
                            // not read.
                            if self.word(self.i) == Some("OR") {
                                self.i += 2;
                            }
                            if self.word(self.i) == Some("IGNORE") {
                                self.i += 1;
                            }
                            if self.word(self.i) != Some("INTO") {
                                return Err(());
                            }
                            self.i += 1;
                            let t = self.table()?.ok_or(())?;
                            self.alias();
                            self.after_target(&["VALUES", "SELECT", "DEFAULT", "WITH", "SET"], &['(', ';'])?;
                            seen = true;
                            self.out.push(Access { write: true, table: t, column: None });
                        }
                        "MERGE" => {
                            if self.word(self.i) != Some("INTO") {
                                return Err(());
                            }
                            self.i += 1;
                            let t = self.table()?.ok_or(())?;
                            self.alias();
                            self.after_target(&["USING"], &[])?;
                            seen = true;
                            self.out.push(Access { write: true, table: t, column: None });
                        }
                        // `FOR UPDATE` and `ON CONFLICT DO UPDATE` aren't statements.
                        "UPDATE" if !matches!(prev, Some("FOR" | "DO" | "KEY" | "NO")) => {
                            if self.word(self.i) == Some("OR") {
                                self.i += 2;
                            }
                            if self.word(self.i).is_some_and(|m| MODIFIERS.contains(&m)) {
                                return Err(());
                            }
                            if self.word(self.i) == Some("ONLY") {
                                self.i += 1;
                            }
                            let t = self.table()?.ok_or(())?;
                            self.alias();
                            // `UPDATE a, b SET …` and `UPDATE a JOIN b … SET …` write other tables.
                            if self.word(self.i) != Some("SET") {
                                return Err(());
                            }
                            seen = true;
                            self.i += 1;
                            match self.columns() {
                                Some(cols) => {
                                    for c in cols {
                                        self.out.push(Access { write: true, table: t.clone(), column: Some(c) });
                                    }
                                }
                                None => self.out.push(Access { write: true, table: t, column: None }),
                            }
                        }
                        "DELETE" if prev != Some("ON") => {
                            if self.word(self.i) != Some("FROM") {
                                return Err(());
                            }
                            self.i += 1;
                            if self.word(self.i) == Some("ONLY") {
                                self.i += 1;
                            }
                            let t = self.table()?.ok_or(())?;
                            self.alias();
                            // `DELETE FROM t1, t2 USING …` deletes from both.
                            self.after_target(&["WHERE", "USING", "RETURNING", "ORDER", "LIMIT"], &[';'])?;
                            seen = true;
                            self.out.push(Access { write: true, table: t, column: None });
                        }
                        _ => {}
                    }
                }
                _ => self.i += 1,
            }
        }
        if frames.len() != 1 || (need_tables && !seen) {
            Err(())
        } else {
            Ok(())
        }
    }
}

/// The tables a piece of SQL reads and writes, sorted and without repeats; `None` when
/// the scanner can't say (the caller then keeps the coarse "any table" fact).
pub fn scan(sql: &str) -> Option<Vec<Access>> {
    let mut s = Scan { t: lex(sql)?, i: 0, out: Vec::new(), ctes: HashSet::new(), inherited: HashSet::new(), depth: 0 };
    s.run(true).ok()?;
    if s.out.is_empty() {
        return None;
    }
    // A write to `t.a` and to `t` as a whole: the whole table is the fact.
    s.out.sort();
    s.out.dedup();
    Some(s.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effects(sql: &str) -> Option<Vec<String>> {
        scan(sql).map(|a| a.iter().map(Access::effect).collect())
    }

    fn e(sql: &str) -> Vec<String> {
        effects(sql).unwrap_or_else(|| panic!("coarse: {sql}"))
    }

    #[test]
    fn each_statement_kind() {
        assert_eq!(e("INSERT INTO orders (id) VALUES ($1)"), ["db.write(orders)"]);
        assert_eq!(e("insert into orders values (1)"), ["db.write(orders)"]);
        assert_eq!(e("UPDATE orders SET status = 'paid' WHERE id = $1"), ["db.write(orders.status)"]);
        assert_eq!(e("DELETE FROM orders WHERE id = $1"), ["db.write(orders)"]);
        assert_eq!(
            e("MERGE INTO stock s USING incoming i ON s.id = i.id WHEN MATCHED THEN UPDATE SET q = 1"),
            ["db.read(incoming)", "db.write(stock)"]
        );
        assert_eq!(e("REPLACE INTO kv (k, v) VALUES (?, ?)"), ["db.write(kv)"]);
        assert_eq!(e("INSERT OR REPLACE INTO kv VALUES (1, 2)"), ["db.write(kv)"]);
        assert_eq!(e("SELECT id FROM orders WHERE total > 5"), ["db.read(orders)"]);
        assert_eq!(e("SELECT o.id FROM orders o JOIN stock s ON s.id = o.sid"), ["db.read(orders)", "db.read(stock)"]);
        assert_eq!(
            e("SELECT * FROM a, b AS bb LEFT OUTER JOIN c USING (id)"),
            ["db.read(a)", "db.read(b)", "db.read(c)"]
        );
        assert_eq!(e("DELETE FROM a USING b WHERE a.id = b.id"), ["db.read(b)", "db.write(a)"]);
        assert_eq!(e("INSERT INTO t SELECT * FROM u"), ["db.read(u)", "db.write(t)"]);
    }

    #[test]
    fn columns_only_for_update_set() {
        assert_eq!(
            e("UPDATE t SET a = 1, b = lower(c), d = (SELECT 1) WHERE x = 1"),
            ["db.write(t.a)", "db.write(t.b)", "db.write(t.d)"]
        );
        assert_eq!(e("UPDATE t SET (a, b) = (1, 2)"), ["db.write(t)"]);
        assert_eq!(e("UPDATE t SET a[1] = 2"), ["db.write(t)"]);
        assert_eq!(e("INSERT INTO t (a) VALUES (1)"), ["db.write(t)"]);
        assert_eq!(e("UPDATE t SET a = $1 FROM u WHERE u.id = t.id"), ["db.read(u)", "db.write(t.a)"]);
        assert_eq!(e("INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 2"), ["db.write(t)"]);
    }

    #[test]
    fn comments_and_strings_are_not_sql() {
        assert_eq!(e("SELECT 1 FROM a -- INSERT INTO b\n"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 /* DELETE FROM b */ FROM a"), ["db.read(a)"]);
        // Only PostgreSQL nests comments: a nested one is unreadable.
        assert_eq!(effects("SELECT 1 /* DELETE FROM b /* nested */ still comment */ FROM a"), None);
        assert_eq!(e("SELECT 'INSERT INTO b; it''s' FROM a"), ["db.read(a)"]);
        // Nothing but a comment: no SQL to read.
        assert_eq!(effects("-- INSERT INTO b\n"), None);
        assert_eq!(effects("/* INSERT INTO b */"), None);
    }

    #[test]
    fn quoted_names_and_schemas() {
        assert_eq!(e(r#"INSERT INTO "Orders" VALUES (1)"#), ["db.write(Orders)"]);
        assert_eq!(e("UPDATE `orders` SET `a` = 1"), ["db.write(orders.a)"]);
        assert_eq!(e("SELECT * FROM [orders]"), ["db.read(orders)"]);
        assert_eq!(e("SELECT * FROM Orders"), ["db.read(orders)"]);
        // Schemas are not yet supported: a qualified name is any table.
        for sql in [
            "SELECT * FROM [dbo].[orders]",
            "SELECT * FROM public.Orders",
            r#"DELETE FROM "app"."orders""#,
            "SELECT * FROM db.sch.orders o",
            "INSERT INTO audit.orders VALUES (1)",
            "UPDATE public.orders SET a = 1",
            "SELECT * FROM a JOIN audit.orders ON true",
        ] {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
    }

    #[test]
    fn what_is_not_a_table_read() {
        assert_eq!(e("SELECT EXTRACT(year FROM created) FROM orders"), ["db.read(orders)"]);
        assert_eq!(e("SELECT a IS DISTINCT FROM b FROM orders"), ["db.read(orders)"]);
        assert_eq!(e("WITH x AS (SELECT * FROM a) SELECT * FROM x"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM (SELECT * FROM a) q"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a FOR UPDATE"), ["db.read(a)"]);
        assert_eq!(e("SELECT replace(a, 'x', 'y') FROM t"), ["db.read(t)"]);
        assert_eq!(e("SELECT 1 FROM a; INSERT INTO b VALUES (1)"), ["db.read(a)", "db.write(b)"]);
    }

    #[test]
    fn what_stays_coarse() {
        for sql in [
            "",
            "hello world",
            "SELECT 1",
            "TRUNCATE orders",
            "SELECT 1 FROM a; TRUNCATE b",
            "SELECT * FROM a; DROP TABLE b",
            "CREATE TABLE t (id int)",
            "INSERT INTO {} VALUES (1)",
            "INSERT INTO $1 VALUES (1)",
            "SELECT * FROM generate_series(1, 3)",
            "SELECT * FROM {table}",
            "SELECT * FROM ?",
            "UPDATE SET a = 1",
            "INSERT t VALUES (1)",
            "DELETE orders",
            "SELECT 'unterminated FROM a",
            "SELECT /* unterminated FROM a",
            "COPY orders FROM stdin",
        ] {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
    }

    /// Each of these is real SQL under one dialect and a string or comment under another.
    #[test]
    fn h1_dialect_dependent_text_stays_coarse() {
        for sql in [
            r"WITH r AS (SELECT 1 FROM a WHERE x = '\'), d AS (DELETE FROM b RETURNING 1) SELECT 1 FROM r --",
            "SELECT 1 FROM a WHERE x = 'a\\'b'",
            "/* /* */ DELETE FROM b; -- */ SELECT 1 FROM a",
            "SELECT 1 FROM a # (\n; DELETE FROM b",
            "SELECT 1 FROM a WHERE 1=1--1 ; DELETE FROM b",
            "SELECT 1 FROM a /*! ; DELETE FROM b */",
            "SELECT 1 FROM a WHERE x = \"\\\"\" ; DELETE FROM b; -- \"",
            "SELECT 1 FROM a WHERE x = E'\\x27'",
        ] {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
        // `--` followed by white space or the end is a comment in every dialect.
        assert_eq!(e("SELECT 1 FROM a --\n"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a --"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a /*+ hint */"), ["db.read(a)"]);
    }

    #[test]
    fn h3_write_forms_the_scanner_doesnt_know_are_unreadable() {
        for sql in [
            "REPLACE orders SELECT * FROM staging",
            "REPLACE LOW_PRIORITY INTO orders SELECT * FROM staging",
            "UPDATE LOW_PRIORITY t SET a = 1",
            "UPDATE IGNORE t SET a = 1",
            "UPDATE a JOIN b ON a.id = b.id SET b.y = 1",
            "UPDATE a, b SET b.y = 1",
            "UPDATE t",
            "DELETE FROM t1, t2 USING t1 JOIN t2 ON t1.id = t2.id",
            "DELETE LOW_PRIORITY FROM t",
            "SELECT * INTO archive FROM orders",
            "MERGE t USING u ON t.id = u.id WHEN MATCHED THEN DELETE",
            "INSERT LOW_PRIORITY INTO t VALUES (1)",
            "INSERT INTO t PARTITION (p) VALUES (1)",
        ] {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
        assert_eq!(e("REPLACE INTO kv VALUES (1)"), ["db.write(kv)"]);
        assert_eq!(e("INSERT INTO t DEFAULT VALUES"), ["db.write(t)"]);
    }

    #[test]
    fn h4_is_distinct_from_in_a_set_expression() {
        assert_eq!(e("UPDATE t SET a = x IS DISTINCT FROM y, b = 2"), ["db.write(t.a)", "db.write(t.b)"]);
        assert_eq!(
            e("UPDATE t SET a = x IS NOT DISTINCT FROM y, b = 2 WHERE id = 1"),
            ["db.write(t.a)", "db.write(t.b)"]
        );
    }

    #[test]
    fn m1_a_name_the_scanner_cant_read_is_unreadable() {
        for sql in
            [r#"INSERT INTO U&"\006Frders" VALUES (1)"#, "INSERT INTO t x y VALUES (1)", r#"SELECT * FROM U&"x""#]
        {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
    }

    #[test]
    fn m2_tables_after_a_subquery_or_a_join_are_read() {
        assert_eq!(e("SELECT * FROM (SELECT * FROM a) q, secrets"), ["db.read(a)", "db.read(secrets)"]);
        assert_eq!(
            e("SELECT * FROM a, (SELECT * FROM b) q, secrets"),
            ["db.read(a)", "db.read(b)", "db.read(secrets)"]
        );
        assert_eq!(e("SELECT * FROM a, (SELECT 1 FROM b) q"), ["db.read(a)", "db.read(b)"]);
        for sql in [
            "SELECT * FROM (secrets CROSS JOIN a)",
            "SELECT * FROM a JOIN b ON a.id = b.id, c",
            "SELECT * FROM a JOIN b USING (id), secrets",
            "SELECT * FROM (SELECT 1) q",
        ] {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
        // A window named like a table hides nothing, and a CTE stops at its statement.
        assert_eq!(e("SELECT 1 FROM orders WINDOW orders AS (ORDER BY id)"), ["db.read(orders)"]);
        assert_eq!(
            e("WITH orders AS (SELECT 1 FROM a) SELECT * FROM orders; SELECT * FROM orders"),
            ["db.read(a)", "db.read(orders)"]
        );
        assert_eq!(e("WITH x AS (SELECT * FROM a), y AS (SELECT * FROM x) SELECT * FROM y"), ["db.read(a)"]);
        assert_eq!(e("WITH d AS (DELETE FROM b RETURNING 1) SELECT 1 FROM a"), ["db.read(a)", "db.write(b)"]);
        // A subquery in a SET expression is read.
        assert_eq!(e("UPDATE t SET a = (SELECT x FROM secrets) WHERE id = 1"), ["db.read(secrets)", "db.write(t.a)"]);
    }

    #[test]
    fn l1_many_dollar_quotes_lex_in_linear_time() {
        let sql = format!("SELECT 1 FROM a WHERE x = '{}'", "$a$$a$".repeat(200_000));
        let start = std::time::Instant::now();
        let _ = scan(&sql);
        let many = format!("SELECT 1 FROM a WHERE {}", "$a$ $a$ ".repeat(100_000));
        assert!(scan(&many).is_some());
        assert!(start.elapsed().as_secs() < 5, "lexing is not linear");
    }

    #[test]
    fn deeply_nested_subqueries_dont_overflow() {
        let sql = format!("{}SELECT 1 FROM a{}", "SELECT * FROM (".repeat(5000), ")".repeat(5000));
        assert_eq!(effects(&sql), None);
        let sql = format!("SELECT * FROM {}SELECT 1 FROM a{}", "(".repeat(5000), ")".repeat(5000));
        assert!(effects(&sql).is_some());
    }

    #[test]
    fn l5_only_ascii_letters_fold() {
        // `ı` (dotless i) upper-cases to `I` in Unicode, but is no letter of `DISTINCT` in SQL.
        assert_eq!(effects("SELECT a d\u{131}stinct FROM secrets"), Some(vec!["db.read(secrets)".to_string()]));
    }

    #[test]
    fn l4_functions_are_out_of_scope() {
        assert_eq!(e("SELECT purge_orders() FROM a"), ["db.read(a)"]);
    }
}
