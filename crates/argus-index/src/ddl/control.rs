//! Cuts a text into statements and finds the ones that may not run: behind a
//! condition, in a block, in a routine.

use super::cursor::Cursor;
use super::lex::{contains_word, Kind, Lexer, Place, Token};
use super::Reader;

/// Words a SQL text can start with.
const SQL_STARTS: &[&str] = &[
    "ALTER",
    "ANALYZE",
    "ATTACH",
    "BEGIN",
    "CALL",
    "COMMENT",
    "COMMIT",
    "COPY",
    "CREATE",
    "DECLARE",
    "DELETE",
    "DO",
    "DROP",
    "END",
    "EXEC",
    "EXECUTE",
    "GRANT",
    "IF",
    "INSERT",
    "LOCK",
    "MERGE",
    "PRAGMA",
    "RENAME",
    "REPLACE",
    "REVOKE",
    "ROLLBACK",
    "SAVEPOINT",
    "SELECT",
    "SET",
    "START",
    "TRUNCATE",
    "UPDATE",
    "USE",
    "VACUUM",
    "WITH",
];

/// What can be created; the first of these words behind `CREATE` says what it is.
pub(super) const OBJECTS: &[&str] = &[
    "TABLE",
    "INDEX",
    "TYPE",
    "VIEW",
    "FUNCTION",
    "PROCEDURE",
    "PROC",
    "TRIGGER",
    "PACKAGE",
    "EVENT",
    "SCHEMA",
    "SEQUENCE",
    "EXTENSION",
    "DOMAIN",
    "DATABASE",
    "ROLE",
    "USER",
    "POLICY",
    "RULE",
    "AGGREGATE",
    "OPERATOR",
    "SYNONYM",
    "STATISTICS",
];

/// Words that can stand between `CREATE` and what it creates.
pub(super) const BEFORE_OBJECT: &[&str] = &[
    "OR",
    "REPLACE",
    "ALTER",
    "TEMP",
    "TEMPORARY",
    "GLOBAL",
    "LOCAL",
    "PRIVATE",
    "TRANSIENT",
    "UNLOGGED",
    "UNIQUE",
    "VIRTUAL",
    "MATERIALIZED",
    "FOREIGN",
    "EXTERNAL",
    "CLUSTERED",
    "NONCLUSTERED",
    "COLUMNSTORE",
    "FULLTEXT",
    "SPATIAL",
    "BITMAP",
    "CONSTRAINT",
    "RECURSIVE",
    "FORCE",
    "EDITIONABLE",
    "NONEDITIONABLE",
    "DEFINER",
];

const ROUTINES: &[&str] = &["FUNCTION", "PROCEDURE", "PROC", "TRIGGER", "PACKAGE", "EVENT"];

/// Words behind `BEGIN` that make it the start of a transaction, not of a block.
const TRANSACTIONS: &[&str] = &[
    "TRANSACTION",
    "TRAN",
    "WORK",
    "DEFERRED",
    "IMMEDIATE",
    "EXCLUSIVE",
    "CONCURRENT",
    "ISOLATION",
];

/// Words behind `END` that close something else than a `BEGIN`.
const AFTER_END: &[&str] = &["IF", "LOOP", "WHILE", "REPEAT", "FOR", "CASE"];

/// Statements that carry data: their words are not kept.
const DATA: &[&str] = &[
    "INSERT", "REPLACE", "UPDATE", "DELETE", "SELECT", "VALUES", "COPY", "MERGE", "GRANT", "REVOKE",
];

/// Words that start another statement when they begin a line behind a finished
/// one, in SQL Server, where no `;` is needed.
const NEXT_STATEMENTS: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "SELECT", "PRINT", "DECLARE", "GRANT", "REVOKE", "COMMIT", "MERGE", "TRUNCATE", "USE",
];

/// How deep blocks in blocks are followed.
const MAX_BLOCKS: usize = 3;

/// The statement being collected.
#[derive(Default)]
struct Open<'a> {
    toks: Vec<Token<'a>>,
    parens: usize,
    /// `CREATE FUNCTION` and the like: what stands in it is no statement here.
    routine: bool,
    /// `BEGIN` and `CASE` that are not closed, inside a routine.
    blocks: usize,
    had_block: bool,
    /// The routine declares variables in front of its `BEGIN`.
    declares: bool,
    /// Only its first words are kept.
    data: bool,
    stdin: bool,
    /// The object of a `CREATE` is not known yet.
    open_create: bool,
    /// Where its statement starts, as far as it was looked for.
    search: Search,
}

/// Where the statement of a piece of text starts.
struct Head {
    at: usize,
    /// Behind a condition.
    guarded: bool,
}

/// What the statements before say about the next one.
#[derive(Default)]
struct Around {
    /// Open `BEGIN`s.
    blocks: usize,
    /// The last word was an `ELSE` or `THEN`.
    branch: bool,
}

impl<'a> Open<'a> {
    fn push(&mut self, tok: Token<'a>, next: Option<&Token<'a>>) {
        if self.toks.is_empty() {
            self.data = tok.is_any(DATA);
            self.open_create = tok.is("CREATE");
        } else if self.open_create {
            let object = tok.is_any(OBJECTS);
            self.routine = object && tok.is_any(ROUTINES);
            // `CREATE DEFINER=`root`@`localhost` PROCEDURE`
            self.open_create = !object && self.toks.len() < 10;
        }
        if tok.kind == Kind::Sign {
            match tok.text {
                "(" => self.parens += 1,
                ")" => self.parens = self.parens.saturating_sub(1),
                _ => {}
            }
        }
        self.stdin |= self.data && tok.is("STDIN");
        if self.routine {
            let after_end = self.toks.last().is_some_and(|t| t.is("END"));
            match () {
                _ if tok.is("BEGIN") => {
                    let transaction = next.is_none_or(|n| n.is_any(TRANSACTIONS) || n.kind == Kind::Semicolon);
                    if !transaction {
                        self.blocks += 1;
                        self.had_block = true;
                    }
                }
                _ if tok.is("CASE") && !after_end => self.blocks += 1,
                _ if tok.is("END") && !next.is_some_and(|n| n.is_any(AFTER_END) && !n.is("CASE")) => {
                    self.blocks = self.blocks.saturating_sub(1);
                }
                // `REFERENCING NEW TABLE AS x ... EXECUTE FUNCTION f()`
                _ if tok.is("EXECUTE") && next.is_some_and(|n| n.is_any(&["FUNCTION", "PROCEDURE"])) => {
                    self.declares = false;
                }
                _ if tok.is_any(&["AS", "IS"]) && self.parens == 0 && !self.had_block => {
                    self.declares |=
                        next.is_some_and(|n| matches!(n.kind, Kind::Word | Kind::Name) && !n.is_any(&["BEGIN"]));
                }
                _ => {}
            }
        }
        if !self.data || self.toks.len() < 12 {
            self.toks.push(tok);
        }
    }

    /// Whether a `;` here ends the statement.
    fn ends(&self) -> bool {
        !self.routine || self.blocks == 0 && (self.had_block || !self.declares)
    }

    /// Whether `tok`, the first word of a line, starts another statement.
    fn ends_before(&mut self, tok: &Token, next: Option<&Token>) -> bool {
        let Some(last) = self.toks.last() else { return false };
        if self.parens > 0 || self.routine && !(self.blocks == 0 && last.kind == Kind::Semicolon) {
            return false;
        }
        let Some(next) = next else { return false };
        let altering = self.toks[0].is("ALTER");
        let starts = match () {
            _ if tok.is("CREATE") => next.is_any(BEFORE_OBJECT) || next.is_any(OBJECTS),
            _ if tok.is("ALTER") => {
                next.is_any(OBJECTS) && !next.is("INDEX") || next.is("INDEX") && !altering && !last.is("ALTER")
            }
            _ if tok.is("DROP") => next.is_any(OBJECTS) && !(altering && next.is("INDEX")),
            _ if tok.is("COMMENT") => next.is("ON"),
            _ if tok.is_any(&["EXEC", "EXECUTE"]) => {
                !self.routine
                    && !next.is_any(&["FUNCTION", "PROCEDURE", "ON"])
                    && (next.kind != Kind::Sign || next.text == "(")
            }
            // `DROP TABLE\nIF EXISTS`
            _ if tok.is_any(&["IF", "WHILE"]) => {
                !last.is_any(OBJECTS)
                    && !last.is_any(&[
                        "CONCURRENTLY",
                        "COLUMN",
                        "CONSTRAINT",
                        "ADD",
                        "DROP",
                        "VALUE",
                        "END",
                        "ELSE",
                        "BEGIN",
                    ])
            }
            _ => tok.is_any(NEXT_STATEMENTS) && (altering || last.is_sign(")")) && !last.is("ON"),
        };
        starts && !self.waits()
    }

    /// Whether it is only the condition or the `BEGIN` of what comes now.
    fn waits(&mut self) -> bool {
        self.toks[0].is_any(&[
            "IF",
            "WHILE",
            "BEGIN",
            "ELSE",
            "END",
            "FOR",
            "ELSIF",
            "ELSEIF",
            "EXCEPTION",
            "WHEN",
        ]) && self.search.go_on(&self.toks).is_none()
    }
}

/// Whether the statement at `i` is one this reader knows.
fn is_head(toks: &[Token], i: usize) -> bool {
    let next = toks.get(i + 1);
    let next_is = |words: &[&str]| next.is_some_and(|t| t.is_any(words));
    match () {
        _ if toks[i].is("CREATE") => next_is(BEFORE_OBJECT) || next_is(OBJECTS),
        _ if toks[i].is("ALTER") => next_is(OBJECTS) || next_is(&["FOREIGN", "IGNORE", "ONLINE"]),
        _ if toks[i].is("DROP") => next_is(OBJECTS) || next_is(&["FOREIGN", "TEMPORARY"]),
        _ if toks[i].is("COMMENT") => next_is(&["ON"]),
        _ if toks[i].is("RENAME") => true,
        _ => toks[i].is_any(&["EXECUTE", "EXEC", "CALL", "PERFORM", "DO"]),
    }
}

/// Finds the statement in a piece of text that can start with control words:
/// `IF NOT EXISTS (...) THEN CREATE TABLE ...`.
///
/// It is asked again while the piece grows, and goes on where it stopped.
#[derive(Default)]
struct Search {
    at: usize,
    guarded: bool,
    /// Behind an `IF`: how many parentheses are open at `at`.
    condition: Option<usize>,
}

impl Search {
    fn go_on(&mut self, toks: &[Token]) -> Option<Head> {
        while let Some(tok) = toks.get(self.at) {
            if let Some(depth) = &mut self.condition {
                if tok.is_sign("(") {
                    *depth += 1;
                } else if tok.is_sign(")") {
                    *depth = depth.saturating_sub(1);
                }
                if *depth == 0 && is_head(toks, self.at) {
                    return Some(Head {
                        at: self.at,
                        guarded: true,
                    });
                }
                // What the last token is depends on the next one.
                if self.at + 1 == toks.len() {
                    return None;
                }
                self.at += 1;
            } else if tok.kind == Kind::Hole || tok.is_any(&["TRY", "CATCH", "ATOMIC", "LOOP"]) {
                self.at += 1;
            } else if tok.is_any(&["BEGIN", "END"]) {
                let ends = tok.is("END");
                let goes_on = |t: &&Token| t.is_any(TRANSACTIONS) || ends && t.is_any(AFTER_END);
                let behind = self.at + 1 + toks[self.at + 1..].iter().take_while(goes_on).count();
                if behind == toks.len() {
                    return None;
                }
                self.at = behind;
            } else if tok.is_any(&["ELSE", "THEN"]) {
                self.guarded = true;
                self.at += 1;
            } else if tok.is_any(CONDITIONS) {
                self.condition = Some(0);
                self.at += 1;
            } else {
                return Some(Head {
                    at: self.at,
                    guarded: self.guarded,
                });
            }
        }
        None
    }
}

/// Words behind which something stands before the statement comes.
const CONDITIONS: &[&str] = &["IF", "ELSIF", "ELSEIF", "WHILE", "FOR", "WHEN", "EXCEPTION", "DECLARE"];

impl Around {
    /// Goes over some words of a finished statement; `ended` when a `;` stands
    /// behind the last one.
    fn pass(&mut self, toks: &[Token], range: std::ops::Range<usize>, ended: bool) {
        let mut cases = 0usize;
        for i in range {
            let (tok, next) = (&toks[i], toks.get(i + 1));
            if tok.is("BEGIN") {
                let block = next.map_or(!ended, |n| !n.is_any(TRANSACTIONS));
                self.blocks += usize::from(block);
            } else if tok.is("CASE") {
                cases += usize::from(!(i > 0 && toks[i - 1].is("END")));
            } else if tok.is("END") {
                if cases > 0 {
                    cases -= 1;
                } else if !next.is_some_and(|n| n.is_any(AFTER_END)) {
                    self.blocks = self.blocks.saturating_sub(1);
                }
            }
        }
        self.branch = toks.last().is_some_and(|t| t.is_any(&["ELSE", "THEN"]));
    }
}

impl Reader {
    /// Reads a text: the file itself, a string of a program, or the body of a
    /// block inside one of them (`depth` > 0).
    pub(super) fn read(&mut self, sql: &str, line: i64, place: Place, depth: usize) {
        if depth > MAX_BLOCKS {
            return;
        }
        let mut lexer = Lexer::new(sql, line, place);
        let mut open = Open::default();
        let mut around = Around::default();
        let mut started = self.trusted || depth > 0;
        let mut ahead = lexer.next();
        while let Some(tok) = ahead {
            // Data is stepped over before the lexer looks behind the `;`.
            if tok.kind == Kind::Semicolon && open.stdin && open.toks[0].is("COPY") {
                lexer.skip_data();
            }
            ahead = lexer.next();
            let ends = match tok.kind {
                Kind::End => true,
                Kind::Semicolon => {
                    open.parens = 0;
                    open.ends()
                }
                _ => false,
            };
            if !ends {
                if tok.first
                    && open.ends_before(&tok, ahead.as_ref())
                    && !self.piece(sql, &mut open, &mut around, &mut started, false, depth)
                {
                    return;
                }
                open.push(tok, ahead.as_ref());
                continue;
            }
            if !self.piece(sql, &mut open, &mut around, &mut started, true, depth) {
                return;
            }
            if tok.kind == Kind::End {
                around = Around::default();
            }
        }
        self.piece(sql, &mut open, &mut around, &mut started, false, depth);
    }

    /// Reads what is collected and starts anew. False when the text turns out
    /// to be no SQL.
    fn piece(
        &mut self,
        sql: &str,
        open: &mut Open,
        around: &mut Around,
        started: &mut bool,
        ended: bool,
        depth: usize,
    ) -> bool {
        let Open { toks, routine, .. } = std::mem::take(open);
        let Some(first) = toks.iter().find(|t| t.kind != Kind::Hole) else {
            // `${setup};`
            return true;
        };
        if !*started {
            if !first.is_any(SQL_STARTS) {
                return false;
            }
            *started = true;
        }
        if depth == 0 {
            self.transaction(&toks);
        }
        let branch = around.branch;
        let Some(Head { at, guarded }) = Search::default().go_on(&toks) else {
            around.pass(&toks, 0..toks.len(), ended);
            return true;
        };
        around.pass(&toks, 0..at, ended);
        let certain = depth == 0 && !guarded && !branch && around.blocks == 0;
        let statement = &toks[at..];
        if routine {
            self.keep_routine(sql, statement);
        } else {
            self.statement(Cursor::new(sql, statement), certain, ended, depth);
            around.pass(&toks, at..toks.len(), ended);
        }
        true
    }

    /// Takes back what stands between `BEGIN` and `ROLLBACK`.
    fn transaction(&mut self, toks: &[Token]) {
        let word = |i: usize, words: &[&str]| toks.get(i).is_some_and(|t| t.is_any(words));
        let alone = toks.len() == 1 || toks.len() == 2 && word(1, TRANSACTIONS);
        if word(0, &["BEGIN"]) && (toks.len() == 1 || word(1, TRANSACTIONS)) || word(0, &["START"]) && alone {
            self.begun = Some(self.out.len());
        } else if word(0, &["COMMIT", "END"]) {
            self.begun = None;
        } else if word(0, &["ROLLBACK"]) && alone {
            if let Some(begun) = self.begun.take() {
                self.taken_back.extend(begun..self.out.len());
            }
        }
    }

    fn statement(&mut self, mut c: Cursor, certain: bool, ended: bool, depth: usize) {
        let Some(first) = c.peek(0).copied() else { return };
        c.at += 1;
        if first.is("CREATE") {
            self.create(c, certain);
        } else if first.is("ALTER") {
            self.alter(c, certain, ended);
        } else if first.is("DROP") {
            self.drop(c, certain, ended);
        } else if first.is("COMMENT") {
            self.comment(c, certain);
        } else if first.is("RENAME") {
            self.rename(c, certain, ended);
        } else if first.is("DO") {
            let of = |kind: Kind| c.rest().iter().find(|t| t.kind == kind);
            if let Some(body) = of(Kind::Body).or_else(|| of(Kind::Text)) {
                // It runs, but what it does can depend on anything.
                self.not_sqlite = true;
                self.read(&body.plain(c.sql), body.line, Place::Block, depth + 1);
            }
        } else if first.is_any(&["EXECUTE", "EXEC"]) {
            self.execute(c, certain, depth);
        } else if first.is_any(&["CALL", "SELECT", "PERFORM"]) && !self.routines.is_empty() {
            self.call(c, depth);
        }
    }

    /// Keeps the body of a routine that touches tables, for the case that the
    /// same text calls it: how MySQL has to write a condition.
    fn keep_routine(&mut self, sql: &str, toks: &[Token]) {
        let mut c = Cursor::new(sql, toks);
        while !c.done() && !c.is_any(ROUTINES) {
            c.at += 1;
        }
        c.at += 1;
        c.eat("IF NOT EXISTS");
        let Some(name) = c.name() else { return };
        let body = match c.rest().iter().find(|t| t.kind == Kind::Body) {
            Some(body) => (body.text, body.line),
            None => {
                let Some(begin) = c.rest().iter().find(|t| t.is("BEGIN")) else {
                    return;
                };
                let end = toks.last().map_or(begin.end, |t| t.end);
                (&sql[begin.start..end], begin.line)
            }
        };
        if contains_word(body.0, "table") {
            let name = name.text.rsplit('.').next().unwrap_or("").to_lowercase();
            self.routines.insert(name, (body.0.to_string(), body.1));
        }
    }

    fn call(&mut self, mut c: Cursor, depth: usize) {
        let Some(name) = c.name() else { return };
        let name = name.text.rsplit('.').next().unwrap_or("").to_lowercase();
        // Once: a second call finds the work done.
        if let Some((body, line)) = self.routines.remove(&name) {
            self.read(&body, line, Place::Block, depth + 1);
        }
    }

    /// `EXECUTE 'text'`, `EXECUTE format('text', x)`, `EXECUTE IMMEDIATE 'a' || b`,
    /// `EXEC('text')`, `EXEC sp_rename 'a', 'b'`.
    fn execute(&mut self, mut c: Cursor, certain: bool, depth: usize) {
        c.eat("IMMEDIATE");
        if c.is_sign("(") || c.is("format") {
            c.at += usize::from(c.is("format"));
            let Some(inner) = c.paren() else { return };
            c = c.over(inner);
        } else if c.is("sp_executesql") {
            c.at += 1;
        } else if c.peek(0).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Name)) {
            let mut name = c;
            let procedure = name.name().map(|n| n.text).unwrap_or_default();
            if procedure
                .rsplit('.')
                .next()
                .is_some_and(|n| n.eq_ignore_ascii_case("sp_rename"))
            {
                self.sp_rename(name, certain);
            } else {
                self.call(c, depth);
            }
            return;
        }
        let Some(first) = c.peek(0).copied() else { return };
        let mut text = String::new();
        let mut nested = 0usize;
        // At the start of the text or behind a `||`.
        let mut starts = true;
        for t in c.rest() {
            if nested == 0 && (t.is_sign(",") || t.is_any(&["INTO", "USING"])) {
                break;
            }
            if nested == 0 && (t.is_sign("|") || t.is_sign("+")) {
                starts = true;
                continue;
            }
            if t.is_sign("(") {
                nested += 1;
            } else if t.is_sign(")") {
                nested = nested.saturating_sub(1);
            }
            if std::mem::take(&mut starts) {
                match t.kind {
                    Kind::Text | Kind::Body => text.push_str(&t.plain(c.sql)),
                    _ => text.push_str("${x}"),
                }
            }
        }
        self.read(&text, first.line, Place::Block, depth + 1);
    }
}
