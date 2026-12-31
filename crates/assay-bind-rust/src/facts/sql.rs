//! Which tables a string of SQL reads and writes: a scanner for a small accepted subset of SQL,
//! not a SQL parser.
//!
//! **The subset is an allow-list.** A fact is read only from SQL the scanner fully understands:
//! exactly one statement (one optional closing `;`), which is
//!
//! - `SELECT … FROM a [alias] [, b …] [JOIN c …]`, with subqueries in `FROM` and in expressions,
//! - `INSERT INTO t [(columns)] VALUES … | SELECT …`,
//! - `UPDATE t SET col = <simple expression>, … [FROM …] [WHERE …]`,
//! - `DELETE FROM t [WHERE …]`,
//!
//! with unquoted or double-quoted names (ASCII letters, digits and `_`), single-quoted strings
//! with `''` escapes, `--` and `/* */` comments, and the parameters `?`, `$n` and `:name`.
//! Anything else makes the whole text **unreadable**, and the caller keeps the coarse "any table"
//! fact: `$` other than `$n`, `[`, `]`, `{`, `}`, `@`, `#`, `` ` ``, `&`, a backslash, `\r` or any
//! other control character, a character outside ASCII (outside a string or a comment),
//! `E'`/`N'`/`X'`/`U&` prefixes, a schema-qualified name, `WITH`, `MERGE`, `REPLACE`, `UNION`,
//! `INTERSECT`, `EXCEPT`, `USING`, `INTO` outside `INSERT INTO`, `RETURNING`, `ON CONFLICT`,
//! `EXECUTE`, `PREPARE`, `COPY`, `TABLE`, DDL, a subquery in `SET`, more than one statement. The
//! subset grows only with a test for each addition.
//!
//! Unreadable is the safe answer: a table list that has to allow "any table" fails, so a project
//! with complex SQL gets a false alarm, never a silent pass. SQL functions, procedures and
//! triggers are out of scope: what a function's body does isn't seen (`SELECT purge_orders() FROM
//! a` reads `a`).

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
    /// A quoted name (`"t"`) as written, or any word after a `.` (always a name, never a keyword,
    /// in lower case).
    Quoted(String),
    /// A string literal or a number: data, whatever it holds.
    Data,
    /// `$1`, `?`, `:name`: a value supplied later.
    Param,
    Punct(char),
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Lexes `sql` by an allow-list of characters and forms. `None` for anything outside the subset,
/// so that the scanner and every dialect agree on what is code, string and comment.
fn lex(sql: &str) -> Option<Vec<Tok>> {
    if sql.chars().any(|c| (c.is_control() && !matches!(c, '\t' | '\n' | '\x0c')) || c == '\u{feff}') {
        return None;
    }
    // MySQL's `/*! … */` and MariaDB's `/*M! … */` run their text: any such comment, wherever it
    // is, makes the text unreadable.
    let lower = sql.to_ascii_lowercase();
    if lower.contains("/*!") || lower.contains("/*m!") {
        return None;
    }
    let c: Vec<char> = sql.chars().collect();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        // A word, number or `&` glued to a quote is a prefixed string or name (`E'…'`, `U&"…"`).
        let glued = i > 0 && (is_name_char(c[i - 1]) || c[i - 1] == '&');
        match ch {
            ' ' | '\t' | '\n' | '\x0c' => i += 1,
            '-' if next == Some('-') => {
                // MySQL needs white space after `--`; every dialect has it as a comment then.
                if !c.get(i + 2).is_none_or(|n| matches!(n, ' ' | '\t' | '\n')) {
                    return None;
                }
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                // Only plain `/* … */` and `/*+ hint */`: the first character is white space, a
                // letter, a digit or `+`.
                if !c.get(i + 2).is_some_and(|n| n.is_ascii_alphanumeric() || matches!(n, ' ' | '\t' | '\n' | '+')) {
                    return None;
                }
                i += 2;
                loop {
                    match (c.get(i), c.get(i + 1)) {
                        (Some('/'), Some('*')) => return None, // only PostgreSQL nests
                        (Some('*'), Some('/')) => {
                            i += 2;
                            break;
                        }
                        (Some(_), _) => i += 1,
                        (None, _) => return None,
                    }
                }
            }
            '\'' => {
                if glued {
                    return None;
                }
                i += 1;
                loop {
                    match c.get(i) {
                        Some('\'') if c.get(i + 1) == Some(&'\'') => i += 2,
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some('\\') | None => return None,
                        Some(_) => i += 1,
                    }
                }
                out.push(Tok::Data);
            }
            '"' => {
                if glued {
                    return None;
                }
                let start = i + 1;
                let mut j = start;
                while c.get(j).is_some_and(|&x| is_name_char(x)) {
                    j += 1;
                }
                if j == start || c.get(j) != Some(&'"') {
                    return None;
                }
                // `"a""b"` is the one name `a"b`.
                if c.get(j + 1) == Some(&'"') {
                    return None;
                }
                out.push(Tok::Quoted(c[start..j].iter().collect()));
                i = j + 1;
            }
            '$' => {
                let mut j = i + 1;
                while c.get(j).is_some_and(|d| d.is_ascii_digit()) {
                    j += 1;
                }
                if j == i + 1 || c.get(j).is_some_and(|&x| is_name_char(x) || x == '$') {
                    return None;
                }
                out.push(Tok::Param);
                i = j;
            }
            '?' => {
                out.push(Tok::Param);
                i += 1;
            }
            ':' if next.is_some_and(|n| n.is_ascii_alphabetic() || n == '_')
                && i.checked_sub(1).map(|p| c[p]) != Some(':') =>
            {
                i += 1;
                while c.get(i).is_some_and(|&x| is_name_char(x)) {
                    i += 1;
                }
                out.push(Tok::Param);
            }
            _ if ch.is_ascii_alphabetic() || ch == '_' => {
                let start = i;
                while c.get(i).is_some_and(|&x| is_name_char(x)) {
                    i += 1;
                }
                if c.get(i).is_some_and(|&x| x == '$' || !x.is_ascii()) {
                    return None;
                }
                let word: String = c[start..i].iter().collect();
                // After a `.` a word is a name, whatever it spells.
                if out.last() == Some(&Tok::Punct('.')) {
                    out.push(Tok::Quoted(word.to_ascii_lowercase()));
                } else {
                    out.push(Tok::Word(word.to_ascii_uppercase()));
                }
            }
            _ if ch.is_ascii_digit() => {
                // `digits [. digits] [e [+|-] digits]`, and then white space, `,`, `)`, `;` or the
                // end: PostgreSQL before 15 reads `1INTO` as `1 INTO`, so anything glued is unreadable.
                while c.get(i).is_some_and(|x| x.is_ascii_digit()) {
                    i += 1;
                }
                if c.get(i) == Some(&'.') {
                    i += 1;
                    while c.get(i).is_some_and(|x| x.is_ascii_digit()) {
                        i += 1;
                    }
                }
                if matches!(c.get(i), Some('e' | 'E')) {
                    i += 1;
                    if matches!(c.get(i), Some('+' | '-')) {
                        i += 1;
                    }
                    let digits = i;
                    while c.get(i).is_some_and(|x| x.is_ascii_digit()) {
                        i += 1;
                    }
                    if i == digits {
                        return None;
                    }
                }
                if !c.get(i).is_none_or(|n| matches!(n, ' ' | '\t' | '\n' | '\x0c' | ',' | ')' | ';')) {
                    return None;
                }
                out.push(Tok::Data);
            }
            '(' | ')' | ',' | ';' | '.' | '*' | '=' | '<' | '>' | '+' | '-' | '/' | '%' | '!' | '|' | '~' | '^'
            | ':' => {
                out.push(Tok::Punct(ch));
                i += 1;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// SQL reserved and clause words: never an alias. An alias is `AS` and an identifier outside this
/// list, or a bare identifier outside it.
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
    "DEFAULT",
    "AND",
    "OR",
    "IS",
    "IN",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "CASE",
    "THEN",
    "ELSE",
    "END",
    "EXISTS",
    "ALL",
    "ANY",
    "SOME",
    "DISTINCT",
    "AS",
    "BY",
    "ONLY",
    "ASC",
    "DESC",
    "NULL",
    "TRUE",
    "FALSE",
    "ESCAPE",
    "OF",
];

/// The functions whose `FROM` is not a table's.
const FROM_FUNCTIONS: &[&str] = &["EXTRACT", "SUBSTRING", "TRIM", "OVERLAY", "POSITION"];

/// Words that start a clause: a `FROM` list ends at them.
const CLAUSES: &[&str] = &["WHERE", "GROUP", "ORDER", "HAVING", "LIMIT", "OFFSET", "FETCH", "WINDOW", "FOR"];

/// Words after which another word is an operand or a keyword's argument, never the end of an
/// expression: a clause word there is a column named like one, which the scanner doesn't read.
const OPERATOR_WORDS: &[&str] = &[
    "ON", "AND", "OR", "NOT", "BY", "AS", "IN", "IS", "LIKE", "ILIKE", "BETWEEN", "THEN", "ELSE", "WHEN", "CASE",
    "DISTINCT", "ALL", "ANY", "SOME", "EXISTS", "FROM", "JOIN", "SET", "WHERE", "SELECT", "HAVING", "LIMIT", "OFFSET",
    "WINDOW", "FOR", "GROUP", "ORDER", "ONLY", "INTO", "VALUES", "USING", "FETCH",
];

/// Words the subset doesn't have, wherever they are: the whole text is unreadable.
const UNREADABLE: &[&str] = &[
    "WITH",
    "MERGE",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "USING",
    "INTO",
    "RETURNING",
    "CONFLICT",
    "EXECUTE",
    "EXEC",
    "PREPARE",
    "COPY",
    "TABLE",
    "SET",
    "INSERT",
    "DELETE",
    "STRAIGHT_JOIN",
    "CALL",
    "DO",
    "TRUNCATE",
    "CREATE",
    "ALTER",
    "DROP",
    "GRANT",
    "REVOKE",
    "LATERAL",
    "LOW_PRIORITY",
    "DELAYED",
    "HIGH_PRIORITY",
    "IGNORE",
    "QUICK",
    "TOP",
];

/// How many subqueries in a table list nest before the scanner gives up.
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

    /// Whether the token before `at` can end an operand: a clause word there is a clause.
    fn operand_before(&self, at: usize) -> bool {
        match at.checked_sub(1).and_then(|p| self.t.get(p)) {
            Some(Tok::Quoted(_) | Tok::Data | Tok::Param | Tok::Punct(')') | Tok::Punct('*')) => true,
            Some(Tok::Word(w)) => !OPERATOR_WORDS.contains(&w.as_str()),
            _ => false,
        }
    }

    /// A table reference at `self.i`: a bare `name`, quoted or not. `Ok(None)`: a subquery's `(`.
    /// `Err`: can't be read, which includes a schema-qualified name (`audit.orders`: schemas are
    /// not yet supported).
    fn table(&mut self) -> Result<Option<String>, ()> {
        if self.is_punct(self.i, '(') {
            return Ok(None);
        }
        let name = match self.t.get(self.i) {
            Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) && !UNREADABLE.contains(&w.as_str()) => {
                w.to_ascii_lowercase()
            }
            Some(Tok::Quoted(q)) => q.clone(),
            _ => return Err(()),
        };
        self.i += 1;
        if self.is_punct(self.i, '.') {
            return Err(());
        }
        Ok(Some(name))
    }

    /// Skip a table's alias: `AS x` or `x`, where `x` is an identifier outside `NOT_ALIAS` and
    /// `UNREADABLE` (or a quoted name). `Err` for `AS` and then anything else.
    fn alias(&mut self) -> Result<(), ()> {
        let plain = |w: &String| !NOT_ALIAS.contains(&w.as_str()) && !UNREADABLE.contains(&w.as_str());
        if self.word(self.i) == Some("AS") {
            self.i += 1;
            match self.t.get(self.i) {
                Some(Tok::Word(w)) if plain(w) => self.i += 1,
                Some(Tok::Quoted(_)) => self.i += 1,
                _ => return Err(()),
            }
        } else if let Some(Tok::Word(w)) = self.t.get(self.i) {
            if plain(w) {
                self.i += 1;
            }
        } else if matches!(self.t.get(self.i), Some(Tok::Quoted(_))) {
            self.i += 1;
        }
        Ok(())
    }

    /// A clause word (`WHERE`, `OFFSET`, `FOR` …) must be followed by what starts that clause.
    /// SQLite lets `OFFSET`, `FOR` and `WINDOW` be table names or aliases, so `FROM a offset, b`
    /// reads `b` as well: a clause word that is followed by anything else is unreadable.
    fn clause_follows(&self, w: &str, at: usize) -> bool {
        let next = self.t.get(at + 1);
        match w {
            "GROUP" | "ORDER" => self.word(at + 1) == Some("BY"),
            "OFFSET" => matches!(next, Some(Tok::Data | Tok::Param)),
            "FOR" => matches!(self.word(at + 1), Some("UPDATE" | "SHARE" | "NO" | "KEY")),
            "FETCH" => matches!(self.word(at + 1), Some("FIRST" | "NEXT")),
            "LIMIT" => matches!(next, Some(Tok::Data | Tok::Param)) || self.word(at + 1) == Some("ALL"),
            "WINDOW" => matches!(next, Some(Tok::Word(_) | Tok::Quoted(_))) && self.word(at + 2) == Some("AS"),
            // WHERE, HAVING: an expression follows.
            _ => next.is_some() && !matches!(next, Some(Tok::Punct(',' | ')' | ';'))),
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

    /// A parenthesised `SELECT` at `self.i` (a subquery in a `FROM` list), scanned on its own;
    /// leaves `self.i` after its `)`.
    fn group(&mut self) -> Result<(), ()> {
        let end = self.closing(self.i)?;
        if self.depth >= MAX_DEPTH || end == self.i + 1 || self.word(self.i + 1) != Some("SELECT") {
            return Err(());
        }
        let mut child = Scan { t: self.t[self.i + 1..end].to_vec(), i: 0, out: Vec::new(), depth: self.depth + 1 };
        child.body("SELECT")?;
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
                self.out.push(Access { write: false, table: name, column: None });
            }
            self.alias()?;
            if several && self.is_punct(self.i, ',') {
                self.i += 1;
                continue;
            }
            return Ok(());
        }
    }

    /// After `SET`: the columns assigned, read ahead without moving `self.i` (the main loop still
    /// reads every expression). `Ok(None)` when an assignment isn't `column = expression`: the
    /// whole table is written. `Err` when the list can't be read to its end, or holds a subquery.
    fn columns(&self) -> Result<Option<Vec<String>>, ()> {
        let mut j = self.i;
        let mut depth = 0i32;
        let mut pieces: Vec<(usize, usize)> = Vec::new();
        let mut from = j;
        loop {
            match self.t.get(j) {
                None => break,
                Some(Tok::Punct('(')) => depth += 1,
                Some(Tok::Punct(')')) => {
                    if depth == 0 {
                        return Err(());
                    }
                    depth -= 1;
                }
                Some(Tok::Punct(',')) if depth == 0 => {
                    pieces.push((from, j));
                    from = j + 1;
                }
                // `a IS [NOT] DISTINCT FROM b` is part of the expression.
                Some(Tok::Word(w)) if w == "FROM" && self.word(j - 1) == Some("DISTINCT") => {}
                Some(Tok::Word(w)) if depth == 0 && (w == "WHERE" || w == "FROM") => {
                    if !self.operand_before(j) {
                        return Err(());
                    }
                    break;
                }
                Some(Tok::Word(w)) if w == "SELECT" || w == "RETURNING" || CLAUSES.contains(&w.as_str()) => {
                    return Err(());
                }
                _ => {}
            }
            j += 1;
        }
        if depth != 0 {
            return Err(());
        }
        pieces.push((from, j));
        let mut cols = Vec::new();
        for (s, e) in pieces {
            let name = match self.t.get(s) {
                Some(Tok::Word(w)) if !NOT_ALIAS.contains(&w.as_str()) => w.to_ascii_lowercase(),
                Some(Tok::Quoted(q)) => q.clone(),
                _ => return Ok(None),
            };
            // `t.a = …` (a composite's field in one dialect, a column in another), `(a, b) = …`
            // are not plain columns.
            if s + 1 >= e || self.t.get(s + 1) != Some(&Tok::Punct('=')) {
                return Ok(None);
            }
            cols.push(name);
        }
        Ok(Some(cols))
    }

    /// After a write's target (and alias): the next token must be one that can follow it, or the
    /// statement has a form the scanner doesn't know (`UPDATE a, b SET …`, `DELETE FROM a, b`).
    fn after_target(&self, words: &[&str], puncts: &[char]) -> Result<(), ()> {
        let ok = match self.t.get(self.i) {
            None => true,
            Some(Tok::Word(w)) => words.contains(&w.as_str()),
            Some(Tok::Punct(p)) => puncts.contains(p),
            Some(_) => false,
        };
        if ok {
            Ok(())
        } else {
            Err(())
        }
    }

    /// One whole statement of the subset.
    fn statement(&mut self) -> Result<(), ()> {
        let kind = self.word(0).ok_or(())?.to_string();
        match kind.as_str() {
            "SELECT" => {}
            "INSERT" => {
                self.i = 1;
                if self.word(self.i) != Some("INTO") {
                    return Err(());
                }
                self.i += 1;
                let t = self.table()?.ok_or(())?;
                self.alias()?;
                self.after_target(&["VALUES", "SELECT", "DEFAULT"], &['('])?;
                self.out.push(Access { write: true, table: t, column: None });
            }
            "UPDATE" => {
                self.i = 1;
                if self.word(self.i) == Some("ONLY") {
                    self.i += 1;
                }
                let t = self.table()?.ok_or(())?;
                self.alias()?;
                if self.word(self.i) != Some("SET") {
                    return Err(());
                }
                self.i += 1;
                match self.columns()? {
                    Some(cols) => {
                        for c in cols {
                            self.out.push(Access { write: true, table: t.clone(), column: Some(c) });
                        }
                    }
                    None => self.out.push(Access { write: true, table: t, column: None }),
                }
            }
            "DELETE" => {
                self.i = 1;
                if self.word(self.i) != Some("FROM") {
                    return Err(());
                }
                self.i += 1;
                if self.word(self.i) == Some("ONLY") {
                    self.i += 1;
                }
                let t = self.table()?.ok_or(())?;
                self.alias()?;
                self.after_target(&["WHERE"], &[])?;
                self.out.push(Access { write: true, table: t, column: None });
            }
            _ => return Err(()),
        }
        self.body(&kind)
    }

    /// The rest of a statement (or a subquery): reads every `FROM` and `JOIN`, refuses what the
    /// subset doesn't have. `kind` is the first word of the statement.
    fn body(&mut self, kind: &str) -> Result<(), ()> {
        let mut frames = vec![Frame { function: false, in_from: false }];
        let mut seen = false;
        while self.i < self.t.len() {
            let at = self.i;
            let tok = self.t[at].clone();
            let prev = at.checked_sub(1).and_then(|p| self.word(p)).map(str::to_string);
            self.i += 1;
            match tok {
                // A list of tables the scanner didn't follow (after `JOIN … ON …`): a table in it
                // would be missed.
                Tok::Punct(',') if frames.last().is_some_and(|f| f.in_from) => return Err(()),
                Tok::Punct(';') => return Err(()),
                Tok::Punct('(') => {
                    let function = prev.as_deref().is_some_and(|p| FROM_FUNCTIONS.contains(&p));
                    frames.push(Frame { function, in_from: false });
                }
                Tok::Punct(')') => {
                    frames.pop();
                    if frames.is_empty() {
                        return Err(());
                    }
                }
                Tok::Word(w) => {
                    let frame = frames.len() - 1;
                    let w = w.as_str();
                    if UNREADABLE.contains(&w) {
                        return Err(());
                    }
                    match w {
                        _ if CLAUSES.contains(&w) => {
                            if !self.operand_before(at) || !self.clause_follows(w, at) {
                                return Err(());
                            }
                            frames[frame].in_from = false;
                        }
                        "UPDATE" => {
                            let before = at.checked_sub(2).and_then(|p| self.word(p));
                            if !(prev.as_deref() == Some("FOR")
                                || (prev.as_deref() == Some("KEY") && before == Some("NO")))
                            {
                                return Err(());
                            }
                        }
                        "FROM" if !frames[frame].function && prev.as_deref() != Some("DISTINCT") => {
                            seen = true;
                            self.tables(true)?;
                            frames[frame].in_from = true;
                        }
                        "JOIN" => {
                            seen = true;
                            self.tables(false)?;
                            frames[frame].in_from = true;
                        }
                        // A subquery starts after a `(`; a statement starts with it; an `INSERT`
                        // takes one after its target.
                        "SELECT" => {
                            let open = at == 0 || matches!(self.t.get(at - 1), Some(Tok::Punct('(')));
                            if !(open || (kind == "INSERT" && frames.len() == 1)) {
                                return Err(());
                            }
                            frames[frame].in_from = false;
                        }
                        // SQLite reads `x IN name` as `x IN (SELECT * FROM name)`.
                        "IN" if !self.is_punct(self.i, '(') => return Err(()),
                        // `REPLACE(…)` is a function; the statement is not.
                        "REPLACE" if !self.is_punct(self.i, '(') => return Err(()),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if frames.len() != 1 || (kind == "SELECT" && self.depth == 0 && !seen) {
            Err(())
        } else {
            Ok(())
        }
    }
}

/// The tables a piece of SQL reads and writes, sorted and without repeats; `None` when the text
/// is not in the subset (the caller then keeps the coarse "any table" fact).
pub fn scan(sql: &str) -> Option<Vec<Access>> {
    let mut t = lex(sql)?;
    // One statement: a single closing `;` is allowed, no other.
    if t.last() == Some(&Tok::Punct(';')) {
        t.pop();
    }
    let mut s = Scan { t, i: 0, out: Vec::new(), depth: 0 };
    s.statement().ok()?;
    if s.out.is_empty() {
        return None;
    }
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

    fn coarse(sqls: &[&str]) {
        for sql in sqls {
            assert_eq!(effects(sql), None, "{sql:?} should stay coarse");
        }
    }

    #[test]
    fn each_statement_kind() {
        assert_eq!(e("INSERT INTO orders (id) VALUES ($1)"), ["db.write(orders)"]);
        assert_eq!(e("insert into orders values (1)"), ["db.write(orders)"]);
        assert_eq!(e("UPDATE orders SET status = 'paid' WHERE id = $1"), ["db.write(orders.status)"]);
        assert_eq!(e("DELETE FROM orders WHERE id = $1;"), ["db.write(orders)"]);
        assert_eq!(e("SELECT id FROM orders WHERE total > 5"), ["db.read(orders)"]);
        assert_eq!(e("SELECT o.id FROM orders o JOIN stock s ON s.id = o.sid"), ["db.read(orders)", "db.read(stock)"]);
        assert_eq!(
            e("SELECT * FROM a, b AS bb LEFT OUTER JOIN c ON a.id = c.id"),
            ["db.read(a)", "db.read(b)", "db.read(c)"]
        );
        assert_eq!(e("INSERT INTO t SELECT * FROM u"), ["db.read(u)", "db.write(t)"]);
        assert_eq!(e("INSERT INTO t (a) SELECT x FROM u"), ["db.read(u)", "db.write(t)"]);
        assert_eq!(e("SELECT 1 FROM a WHERE x = :name AND y = ?"), ["db.read(a)"]);
        assert_eq!(e("SELECT $1::int FROM a"), ["db.read(a)"]);
    }

    /// Forms that were readable before the allow-list and are now unreadable: the PR body lists them.
    #[test]
    fn the_subset_is_an_allow_list_these_are_coarse() {
        coarse(&[
            "MERGE INTO stock s USING incoming i ON s.id = i.id WHEN MATCHED THEN UPDATE SET q = 1",
            "REPLACE INTO kv (k, v) VALUES (?, ?)",
            "INSERT OR REPLACE INTO kv VALUES (1, 2)",
            "SELECT * FROM a LEFT OUTER JOIN c USING (id)",
            "DELETE FROM a USING b WHERE a.id = b.id",
            "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 2",
            "WITH x AS (SELECT * FROM a) SELECT * FROM x",
            "WITH d AS (DELETE FROM b RETURNING 1) SELECT 1 FROM a",
            "SELECT 1 FROM a; INSERT INTO b VALUES (1)",
            "UPDATE t SET a = (SELECT x FROM secrets) WHERE id = 1",
            "SELECT * FROM [orders]",
            "UPDATE `orders` SET `a` = 1",
        ]);
    }

    #[test]
    fn columns_only_for_update_set() {
        assert_eq!(
            e("UPDATE t SET a = 1, b = lower(c), d = f(1, 2) WHERE x = 1"),
            ["db.write(t.a)", "db.write(t.b)", "db.write(t.d)"]
        );
        assert_eq!(e("UPDATE t SET (a, b) = (1, 2)"), ["db.write(t)"]);
        assert_eq!(e("INSERT INTO t (a) VALUES (1)"), ["db.write(t)"]);
        assert_eq!(e("UPDATE t SET a = $1 FROM u WHERE u.id = t.id"), ["db.read(u)", "db.write(t.a)"]);
        assert_eq!(e("UPDATE t SET a = x IS DISTINCT FROM y, b = 2"), ["db.write(t.a)", "db.write(t.b)"]);
        // N12: a dotted target is a composite field in one dialect: the table.
        assert_eq!(e("UPDATE t SET x.a = 1"), ["db.write(t)"]);
        // N6: a keyword after a `.` is a name; one that isn't is unreadable.
        assert_eq!(e("UPDATE t SET a = t.where, b = 2"), ["db.write(t.a)", "db.write(t.b)"]);
        assert_eq!(
            e("UPDATE t SET a = t.order, b = t.limit, c = t.returning"),
            ["db.write(t.a)", "db.write(t.b)", "db.write(t.c)"]
        );
        coarse(&["UPDATE t SET a = offset, b = 2", "UPDATE t SET a = where, b = 2", "UPDATE t SET a = 1 RETURNING a"]);
    }

    #[test]
    fn comments_and_strings_are_not_sql() {
        assert_eq!(e("SELECT 1 FROM a -- INSERT INTO b\n"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 /* DELETE FROM b */ FROM a"), ["db.read(a)"]);
        assert_eq!(e("SELECT 'INSERT INTO b; it''s' FROM a"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a --\n"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a --"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a /*+ hint */"), ["db.read(a)"]);
        coarse(&["-- INSERT INTO b\n", "/* INSERT INTO b */"]);
    }

    #[test]
    fn quoted_names_and_schemas() {
        assert_eq!(e(r#"INSERT INTO "Orders" VALUES (1)"#), ["db.write(Orders)"]);
        assert_eq!(e("SELECT * FROM Orders"), ["db.read(orders)"]);
        // Schemas are not yet supported: a qualified name is any table.
        coarse(&[
            "SELECT * FROM public.Orders",
            r#"DELETE FROM "app"."orders""#,
            "SELECT * FROM db.sch.orders o",
            "INSERT INTO audit.orders VALUES (1)",
            "UPDATE public.orders SET a = 1",
            "SELECT * FROM a JOIN audit.orders ON true",
        ]);
        // N13: a quoted name that isn't plain letters, digits and `_` is unreadable.
        coarse(&[
            r#"INSERT INTO "orders.status" VALUES (1)"#,
            r#"INSERT INTO "a,b" VALUES (1)"#,
            r#"INSERT INTO "a)b" VALUES (1)"#,
            r#"INSERT INTO "a""b" VALUES (1)"#,
            r#"INSERT INTO "" VALUES (1)"#,
            r#"INSERT INTO "ordërs" VALUES (1)"#,
        ]);
    }

    #[test]
    fn what_is_not_a_table_read() {
        assert_eq!(e("SELECT EXTRACT(year FROM created) FROM orders"), ["db.read(orders)"]);
        assert_eq!(e("SELECT a IS DISTINCT FROM b FROM orders"), ["db.read(orders)"]);
        assert_eq!(e("SELECT * FROM (SELECT * FROM a) q"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a FOR UPDATE"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a FOR NO KEY UPDATE"), ["db.read(a)"]);
        assert_eq!(e("SELECT replace(a, 'x', 'y') FROM t"), ["db.read(t)"]);
        assert_eq!(e("SELECT 1 FROM t WHERE id IN (SELECT id FROM s)"), ["db.read(s)", "db.read(t)"]);
    }

    #[test]
    fn what_stays_coarse() {
        coarse(&[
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
            "EXECUTE p",
            "PREPARE p AS SELECT 1 FROM a",
            "SELECT * FROM (SELECT 1) q",
            "(SELECT 1 FROM a)",
            "SELECT 1 FROM a;;",
        ]);
    }

    /// Each of these is real SQL under one dialect and a string or comment under another.
    #[test]
    fn h1_dialect_dependent_text_stays_coarse() {
        coarse(&[
            r"WITH r AS (SELECT 1 FROM a WHERE x = '\'), d AS (DELETE FROM b RETURNING 1) SELECT 1 FROM r --",
            "SELECT 1 FROM a WHERE x = 'a\\'b'",
            "/* /* */ DELETE FROM b; -- */ SELECT 1 FROM a",
            "SELECT 1 FROM a # (\n; DELETE FROM b",
            "SELECT 1 FROM a WHERE 1=1--1 ; DELETE FROM b",
            "SELECT 1 FROM a /*! ; DELETE FROM b */",
            "SELECT 1 FROM a WHERE x = \"\\\"\" ; DELETE FROM b; -- \"",
            "SELECT 1 FROM a WHERE x = E'\\x27'",
            "SELECT 1 FROM a WHERE x = N'x'",
            "SELECT 1 FROM a WHERE x = U&'x'",
            "SELECT 1 FROM a WHERE x = X'41'",
            "SELECT 1 FROM a WHERE x = B'1'",
            r#"SELECT 1 FROM U&"x""#,
        ]);
    }

    /// N3: `$tag$` is a string only in PostgreSQL.
    #[test]
    fn n3_dollar_quotes() {
        coarse(&[
            "UPDATE t SET a = $x$, b = $x$ WHERE id = 1",
            "INSERT INTO a VALUES ($x$); DELETE FROM b; INSERT INTO a VALUES ($x$)",
            "SELECT $$ FROM a",
            "SELECT 1 FROM a WHERE x = $1a",
            "SELECT 1 FROM a WHERE x = $",
        ]);
        assert_eq!(e("SELECT 1 FROM a WHERE x = $1 AND y = $2"), ["db.read(a)"]);
    }

    /// N4: `[…]` is a quoted name in one dialect and a subscript in another.
    #[test]
    fn n4_brackets() {
        coarse(&[
            "WITH r AS (SELECT 1 FROM a WHERE ('{}'::jsonb)['k]'] IS NULL), d AS (DELETE FROM b RETURNING 1) SELECT 1 FROM r -- ') SELECT 1 FROM r",
            "SELECT a[1] FROM t",
            "SELECT * FROM [t]",
            "SELECT 1 FROM t WHERE x = {1}",
        ]);
    }

    /// N5: PostgreSQL ends a `--` comment at `\r`.
    #[test]
    fn n5_carriage_return() {
        coarse(&[
            "WITH r AS (SELECT 1 FROM a), d AS (SELECT 1 FROM a -- \r), e AS (DELETE FROM b RETURNING 1\n) SELECT 1 FROM r",
            "SELECT 1 FROM a\r\nWHERE x = 1",
            "SELECT 1 FROM a\u{0}",
        ]);
    }

    /// N7: a clause word used as a column name doesn't hide a table list's tail.
    #[test]
    fn n7_keywords_as_columns() {
        coarse(&[
            "SELECT * FROM a JOIN b ON b.select = 1, secrets",
            "SELECT * FROM a JOIN b ON set = 1, secrets",
            "SELECT * FROM a JOIN b ON values = 1, secrets",
            "SELECT * FROM a JOIN b ON offset = 1, secrets",
            "SELECT * FROM a JOIN b ON x = 1 AND limit = 2, secrets",
        ]);
        assert_eq!(e("SELECT x.distinct FROM secrets x JOIN a ON true"), ["db.read(a)", "db.read(secrets)"]);
        assert_eq!(e("SELECT * FROM a JOIN b ON b.where = 1 WHERE a.x = 2"), ["db.read(a)", "db.read(b)"]);
    }

    /// N8: only ASCII white space separates tokens.
    #[test]
    fn n8_non_ascii() {
        coarse(&[
            "UPDATE t SET a = WHERE\u{A0}x, b = 2",
            "SELECT 1 FROM a --\u{3000}x\n; DELETE FROM b",
            "SELECT 1\u{A0}FROM a",
            "SELECT 1 FROM ordërs",
        ]);
        // Non-ASCII in a string or a comment is data.
        assert_eq!(e("SELECT 'é' FROM a /* ü */"), ["db.read(a)"]);
    }

    /// N9, N10, N11: `TABLE`, `MERGE INTO ONLY`, `DELETE … USING (join)`.
    #[test]
    fn n9_n10_n11_forms_the_subset_has_not() {
        coarse(&[
            "SELECT id FROM a UNION TABLE secrets",
            "SELECT 1 FROM a WHERE x IN (TABLE secrets)",
            "INSERT INTO t TABLE s",
            "MERGE INTO ONLY orders o USING s ON o.id = s.id WHEN MATCHED THEN DELETE",
            "DELETE FROM t USING (secrets JOIN c ON true) WHERE true",
            "SELECT 1 FROM a STRAIGHT_JOIN secrets",
            "SELECT 1 FROM a UNION SELECT 1 FROM secrets",
            "SELECT 1 FROM a INTERSECT SELECT 1 FROM secrets",
            "SELECT 1 FROM a EXCEPT SELECT 1 FROM secrets",
            "SELECT * INTO archive FROM orders",
            "DELETE FROM t WHERE x = 1 RETURNING *",
            "INSERT INTO t VALUES (1) RETURNING id",
            "UPDATE LOW_PRIORITY t SET a = 1",
            "UPDATE a JOIN b ON a.id = b.id SET b.y = 1",
            "UPDATE a, b SET b.y = 1",
            "UPDATE t",
            "DELETE FROM t1, t2 WHERE true",
            "DELETE LOW_PRIORITY FROM t",
            "INSERT LOW_PRIORITY INTO t VALUES (1)",
            "INSERT INTO t PARTITION (p) VALUES (1)",
            "SELECT * FROM a, LATERAL (SELECT 1 FROM secrets) s",
            "SELECT * FROM (secrets CROSS JOIN a)",
            "SELECT * FROM a JOIN b ON a.id = b.id, c",
            "SELECT * FROM a JOIN b USING (id), secrets",
            "SELECT * FROM a WHERE x = 1 `1; DELETE FROM b; SELECT 1 `1",
            "SELECT 1 FROM a WHERE (x & 1) = 1",
            "SELECT @v FROM a",
        ]);
        assert_eq!(e("INSERT INTO t DEFAULT VALUES"), ["db.write(t)"]);
    }

    #[test]
    fn m2_tables_after_a_subquery_or_a_join_are_read() {
        assert_eq!(e("SELECT * FROM (SELECT * FROM a) q, secrets"), ["db.read(a)", "db.read(secrets)"]);
        assert_eq!(
            e("SELECT * FROM a, (SELECT * FROM b) q, secrets"),
            ["db.read(a)", "db.read(b)", "db.read(secrets)"]
        );
        // A `WINDOW` clause isn't in the subset.
        coarse(&["SELECT 1 FROM orders WINDOW orders AS (ORDER BY id)"]);
    }

    /// N14: no clone per group, so many groups lex and scan in linear time. L1: long inputs of
    /// every token kind.
    #[test]
    fn l1_n14_long_inputs_scan_in_linear_time() {
        let start = std::time::Instant::now();
        let many = format!("SELECT 1 FROM a WHERE {}", "(x = 1) AND ".repeat(100_000) + "y = 2");
        assert!(scan(&many).is_some());
        let groups = format!("SELECT 1 FROM a WHERE x IN ({})", "(SELECT 1 FROM b), ".repeat(20_000) + "1");
        assert!(scan(&groups).is_some());
        let strings = format!("SELECT 1 FROM a WHERE x = '{}'", "$a$$a$".repeat(200_000));
        let _ = scan(&strings);
        let dollars = format!("SELECT 1 FROM a WHERE {}", "$a$ $a$ ".repeat(100_000));
        assert_eq!(effects(&dollars), None);
        // 60 s, not 5 s: a debug build on a loaded machine is slow, and the quadratic case this catches
        // needs ~10^9-10^10 copies. TODO: count steps instead of timing.
        assert!(start.elapsed().as_secs() < 60, "scanning is not linear");
    }

    #[test]
    fn deeply_nested_subqueries_dont_overflow() {
        let sql = format!("{}SELECT 1 FROM a{}", "SELECT * FROM (".repeat(5000), ")".repeat(5000));
        assert_eq!(effects(&sql), None);
        let sql = format!("SELECT * FROM {}SELECT 1 FROM a{}", "(".repeat(5000), ")".repeat(5000));
        assert_eq!(effects(&sql), None);
        let sql = format!("SELECT 1 FROM a WHERE {}1{}", "(".repeat(100_000), ")".repeat(100_000));
        assert!(effects(&sql).is_some());
    }

    #[test]
    fn l5_only_ascii_letters_fold() {
        // `ı` (dotless i) is no letter of `DISTINCT` in SQL: outside the subset anyway.
        assert_eq!(effects("SELECT a d\u{131}stinct FROM secrets"), None);
    }

    #[test]
    fn l4_functions_are_out_of_scope() {
        assert_eq!(e("SELECT purge_orders() FROM a"), ["db.read(a)"]);
    }

    /// Round 4 (P2–P5): each fails on f2121ad.
    #[test]
    fn p2_numbers_with_glued_words_are_unreadable() {
        coarse(&[
            "SELECT 1INTO archive FROM orders",
            "SELECT 1 FROM a WHERE x IN (SELECT 1FROM secrets)",
            "INSERT INTO t SELECT 1FROM secrets",
            "SELECT 1 FROM a WHERE x = .5FROM",
            "SELECT 0x1F FROM a",
            "SELECT 1_000 FROM a",
            "SELECT 1e FROM a",
            "SELECT 1.FROM a",
        ]);
        assert_eq!(e("SELECT 1.5 FROM a"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1e5 FROM a"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a LIMIT 5"), ["db.read(a)"]);
    }

    #[test]
    fn p3_executable_comments_are_unreadable() {
        coarse(&[
            "UPDATE t SET a = 1 /*M! , b = 2 */",
            "INSERT INTO t SELECT * FROM a /*M! , secrets */",
            "SELECT 1 FROM a /*M! ; DELETE FROM b */",
            "SELECT 1 FROM a /*M!100100 , secrets */",
            "SELECT 1 FROM a /*m! , secrets */",
            "SELECT 1 FROM a /*! , secrets */",
            "SELECT 1 FROM a /*!50000 , secrets */",
            "SELECT 1 FROM a /*- , secrets */",
        ]);
        assert_eq!(e("SELECT 1 FROM a /* note */"), ["db.read(a)"]);
        assert_eq!(e("SELECT /*+ INDEX(a) */ 1 FROM a"), ["db.read(a)"]);
    }

    #[test]
    fn p4_clause_words_as_aliases_are_unreadable() {
        coarse(&[
            "SELECT * FROM a offset, secrets",
            "SELECT * FROM a for, secrets",
            "SELECT * FROM a window, secrets",
            "SELECT * FROM a JOIN a offset ON true, secrets",
            "SELECT * FROM a AS offset, secrets",
            "SELECT * FROM a AS where",
            "SELECT * FROM a AS",
        ]);
        assert_eq!(e("SELECT * FROM a ORDER BY id LIMIT 5 OFFSET 2"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a LIMIT ? OFFSET ?"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a x WHERE id = 1 FOR UPDATE"), ["db.read(a)"]);
        assert_eq!(e("SELECT * FROM a AS x"), ["db.read(a)"]);
    }

    #[test]
    fn p5_in_a_bare_name_is_unreadable() {
        coarse(&[
            "SELECT 1 FROM a WHERE 'pw' IN secrets",
            "UPDATE t SET a = 1 WHERE 'pw' IN secrets",
            "SELECT 1 FROM a in secrets",
        ]);
        assert_eq!(e("SELECT 1 FROM a WHERE x IN (1, 2)"), ["db.read(a)"]);
        assert_eq!(e("SELECT 1 FROM a WHERE x IN (SELECT y FROM b)"), ["db.read(a)", "db.read(b)"]);
    }

    /// P7: tests dropped in round 3 that still hold.
    #[test]
    fn p7_restored_from_round_two() {
        coarse(&[
            "SELECT * FROM [dbo].[orders]",
            "REPLACE orders SELECT * FROM staging",
            "REPLACE LOW_PRIORITY INTO orders SELECT * FROM staging",
            "UPDATE IGNORE t SET a = 1",
            "DELETE FROM t1, t2 USING t1 JOIN t2 ON t1.id = t2.id",
            "MERGE t USING u ON t.id = u.id WHEN MATCHED THEN DELETE",
            "INSERT INTO U&\"\\006Frders\" VALUES (1)",
            "INSERT INTO t x y VALUES (1)",
            "SELECT 1 /* DELETE FROM b /* nested */ still comment */ FROM a",
            "UPDATE t SET a[1] = 2",
        ]);
        assert_eq!(e("SELECT * FROM a, (SELECT 1 FROM b) q"), ["db.read(a)", "db.read(b)"]);
        assert_eq!(
            e("UPDATE t SET a = x IS NOT DISTINCT FROM y, b = 2 WHERE id = 1"),
            ["db.write(t.a)", "db.write(t.b)"]
        );
    }
}
