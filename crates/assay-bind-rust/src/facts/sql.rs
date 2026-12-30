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
//! name a read too many (`FROM` in an odd place), never leave a write out.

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

fn lex(sql: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        match ch {
            _ if ch.is_whitespace() => i += 1,
            '-' if next == Some('-') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                // Block comments nest (PostgreSQL).
                let mut depth = 1;
                i += 2;
                while depth > 0 {
                    match (c.get(i), c.get(i + 1)) {
                        (Some('/'), Some('*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        (Some(_), _) => i += 1,
                        (None, _) => return None, // unterminated
                    }
                }
            }
            '\'' => {
                i += 1;
                loop {
                    match c.get(i) {
                        Some('\'') if c.get(i + 1) == Some(&'\'') => i += 2,
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some('\\') => i += 2,
                        Some(_) => i += 1,
                        None => return None,
                    }
                }
                out.push(Tok::Data);
            }
            '"' | '`' | '[' => {
                let close = match ch {
                    '[' => ']',
                    q => q,
                };
                let start = i + 1;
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
                // `[` is also an array subscript in PostgreSQL; with nothing to read inside, it is
                // not a name.
                if name.is_empty() || (ch == '[' && i - start == 0) {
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
                    let tag: String = c[i..=j].iter().collect();
                    let rest: String = c[j + 1..].iter().collect();
                    let end = rest.find(&tag)?;
                    i = j + 1 + rest[..end].chars().count() + tag.chars().count();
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
                out.push(Tok::Word(c[start..i].iter().collect::<String>().to_uppercase()));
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

struct Scan {
    t: Vec<Tok>,
    i: usize,
    out: Vec<Access>,
    /// Names a `WITH` defines: reading one isn't reading a table.
    ctes: Vec<String>,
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

    /// A table reference at `self.i`: `name`, `schema.name`, `db.schema.name`, quoted or not.
    /// `Ok(None)`: a subquery's `(`, whose inside is scanned on its own. `Err`: can't be read.
    fn table(&mut self) -> Result<Option<String>, ()> {
        if self.is_punct(self.i, '(') {
            return Ok(None);
        }
        let mut last = None;
        loop {
            let name = match self.t.get(self.i) {
                Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) || last.is_some() => w.to_lowercase(),
                Some(Tok::Quoted(q)) => q.clone(),
                _ => return Err(()),
            };
            self.i += 1;
            last = Some(name);
            if self.is_punct(self.i, '.') {
                self.i += 1;
            } else {
                break;
            }
        }
        Ok(last)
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

    fn read(&mut self, name: Option<String>) {
        if let Some(t) = name {
            if !self.ctes.contains(&t) {
                self.out.push(Access { write: false, table: t, column: None });
            }
        }
    }

    /// `FROM a [alias], b …` or `JOIN a [alias]`: one or more tables.
    fn tables(&mut self, several: bool) -> Result<(), ()> {
        loop {
            // `FROM ONLY t`, `FROM LATERAL (…)`.
            if self.word(self.i) == Some("ONLY") {
                self.i += 1;
            }
            let name = self.table()?;
            // A function in the table's place (`generate_series(…)`) isn't a table.
            if name.is_some() && self.is_punct(self.i, '(') {
                return Err(());
            }
            self.read(name.clone());
            if name.is_some() {
                self.alias();
            } else {
                return Ok(()); // a subquery: the main loop reads inside it
            }
            if several && self.is_punct(self.i, ',') {
                self.i += 1;
                continue;
            }
            return Ok(());
        }
    }

    /// After `SET`: the columns assigned, up to the clause that ends the list. `None` when a
    /// form isn't `column = expression`.
    fn columns(&mut self) -> Option<Vec<String>> {
        let mut cols = Vec::new();
        loop {
            let mut name = match self.t.get(self.i) {
                Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) => w.to_lowercase(),
                Some(Tok::Quoted(q)) => q.clone(),
                _ => return None,
            };
            self.i += 1;
            // `t.a = …` and `schema.t.a = …` name the column last.
            while self.is_punct(self.i, '.') {
                self.i += 1;
                name = match self.t.get(self.i) {
                    Some(Tok::Word(w)) => w.to_lowercase(),
                    Some(Tok::Quoted(q)) => q.clone(),
                    _ => return None,
                };
                self.i += 1;
            }
            // `a[1] = …`, `a.b = …` of a composite, `(a, b) = …` aren't plain columns.
            if !self.is_punct(self.i, '=') {
                return None;
            }
            self.i += 1;
            cols.push(name);
            // The expression ends at a comma or a clause keyword outside any bracket.
            let mut depth = 0i32;
            loop {
                match self.t.get(self.i) {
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
                    Some(Tok::Word(w))
                        if depth == 0
                            && matches!(w.as_str(), "WHERE" | "FROM" | "RETURNING" | "ORDER" | "LIMIT" | "OFFSET") =>
                    {
                        return Some(cols);
                    }
                    _ => {}
                }
                self.i += 1;
            }
            self.i += 1; // the comma
        }
    }

    fn run(&mut self) -> Result<(), ()> {
        // CTE names first, so that reading one isn't taken for a table. `name AS (`, also
        // `name AS MATERIALIZED (` and `name(cols) AS (`.
        for k in 1..self.t.len() {
            if self.word(k) == Some("AS") {
                let mut after = k + 1;
                if matches!(self.word(after), Some("MATERIALIZED" | "NOT")) {
                    after += if self.word(after) == Some("NOT") { 2 } else { 1 };
                }
                if self.is_punct(after, '(') {
                    if let Some(Tok::Word(w)) = self.t.get(k - 1) {
                        self.ctes.push(w.to_lowercase());
                    } else if let Some(Tok::Quoted(q)) = self.t.get(k - 1) {
                        self.ctes.push(q.clone());
                    }
                }
            }
        }
        // `(` of a function whose `FROM` isn't a table's, innermost last.
        let mut parens: Vec<bool> = Vec::new();
        let mut statement_start = true;
        let mut kind = String::new(); // the statement's first write word, for `USING`
        let mut seen = false;
        while self.i < self.t.len() {
            let tok = self.t[self.i].clone();
            if statement_start {
                match &tok {
                    Tok::Punct(';') => {
                        self.i += 1;
                        continue;
                    }
                    Tok::Punct('(') => {} // `(SELECT …) UNION …`
                    Tok::Word(w) if STARTS.contains(&w.as_str()) => {}
                    _ => return Err(()),
                }
                statement_start = false;
                kind = self.word(self.i).unwrap_or("").to_string();
            }
            let prev = if self.i > 0 { self.word(self.i - 1).map(str::to_string) } else { None };
            match tok {
                Tok::Punct(';') if parens.is_empty() => {
                    statement_start = true;
                    self.i += 1;
                }
                Tok::Punct('(') => {
                    let function = prev.as_deref().is_some_and(|p| FROM_FUNCTIONS.contains(&p));
                    parens.push(function);
                    self.i += 1;
                }
                Tok::Punct(')') => {
                    parens.pop();
                    self.i += 1;
                }
                Tok::Word(w) => {
                    self.i += 1;
                    let prev = prev.as_deref();
                    match w.as_str() {
                        // `WHEN … THEN UPDATE SET …` / `DELETE` / `INSERT …` of a `MERGE` act on
                        // the table it merges into, already a write.
                        "UPDATE" | "DELETE" | "INSERT" if prev == Some("THEN") && kind == "MERGE" => {}
                        "FROM" if parens.last() != Some(&true) && prev != Some("DISTINCT") => {
                            seen = true;
                            self.tables(true)?;
                        }
                        "JOIN" => {
                            seen = true;
                            self.tables(false)?;
                        }
                        "USING" if matches!(kind.as_str(), "DELETE" | "MERGE") && !self.is_punct(self.i, '(') => {
                            seen = true;
                            self.tables(true)?;
                        }
                        "USING" if matches!(kind.as_str(), "DELETE" | "MERGE") => {}
                        "INSERT" | "REPLACE" => {
                            // `INSERT [OR x] INTO t`, `REPLACE INTO t`; `REPLACE(…)` is a function.
                            if self.word(self.i) == Some("OR") {
                                self.i += 2;
                            }
                            if self.word(self.i) == Some("IGNORE") {
                                self.i += 1;
                            }
                            if self.word(self.i) == Some("INTO") {
                                self.i += 1;
                                let t = self.table()?.ok_or(())?;
                                seen = true;
                                self.out.push(Access { write: true, table: t, column: None });
                            } else if w == "INSERT" {
                                return Err(());
                            }
                        }
                        "MERGE" if self.word(self.i) == Some("INTO") => {
                            self.i += 1;
                            let t = self.table()?.ok_or(())?;
                            seen = true;
                            self.out.push(Access { write: true, table: t, column: None });
                        }
                        // `FOR UPDATE` and `ON CONFLICT DO UPDATE` aren't statements.
                        "UPDATE" if !matches!(prev, Some("FOR" | "DO" | "KEY" | "NO")) => {
                            if self.word(self.i) == Some("OR") {
                                self.i += 2;
                            }
                            if self.word(self.i) == Some("ONLY") {
                                self.i += 1;
                            }
                            let t = self.table()?.ok_or(())?;
                            seen = true;
                            self.alias();
                            if self.word(self.i) == Some("SET") {
                                self.i += 1;
                                match self.columns() {
                                    Some(cols) => {
                                        for c in cols {
                                            self.out.push(Access { write: true, table: t.clone(), column: Some(c) });
                                        }
                                    }
                                    None => self.out.push(Access { write: true, table: t, column: None }),
                                }
                            } else {
                                self.out.push(Access { write: true, table: t, column: None });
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
                            seen = true;
                            self.out.push(Access { write: true, table: t, column: None });
                            self.alias();
                        }
                        // `DO UPDATE SET` inside an upsert: the columns are the table's.
                        "SET" if prev.is_none() => {}
                        _ => {}
                    }
                }
                _ => self.i += 1,
            }
        }
        if seen {
            Ok(())
        } else {
            Err(())
        }
    }
}

/// The tables a piece of SQL reads and writes, sorted and without repeats; `None` when
/// the scanner can't say (the caller then keeps the coarse "any table" fact).
pub fn scan(sql: &str) -> Option<Vec<Access>> {
    let mut s = Scan { t: lex(sql)?, i: 0, out: Vec::new(), ctes: Vec::new() };
    s.run().ok()?;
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
        assert_eq!(e("SELECT 1 /* DELETE FROM b /* nested */ still comment */ FROM a"), ["db.read(a)"]);
        assert_eq!(e("SELECT 'INSERT INTO b; it''s' FROM a"), ["db.read(a)"]);
        // Nothing but a comment: no SQL to read.
        assert_eq!(effects("-- INSERT INTO b\n"), None);
        assert_eq!(effects("/* INSERT INTO b */"), None);
    }

    #[test]
    fn quoted_names_and_schemas() {
        assert_eq!(e(r#"INSERT INTO "Orders" VALUES (1)"#), ["db.write(Orders)"]);
        assert_eq!(e("UPDATE `orders` SET `a` = 1"), ["db.write(orders.a)"]);
        assert_eq!(e("SELECT * FROM [dbo].[orders]"), ["db.read(orders)"]);
        assert_eq!(e("SELECT * FROM public.Orders"), ["db.read(orders)"]);
        assert_eq!(e(r#"DELETE FROM "app"."orders""#), ["db.write(orders)"]);
        assert_eq!(e("SELECT * FROM db.sch.orders o"), ["db.read(orders)"]);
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
}
