//! The SQL Server statements a person runs to look at a server, which the guard does not ask
//! about where a connection's type confirms data changes (ADR-112): a few system procedures,
//! `DBCC` commands that only report, and the session `SET`s that change only what is shown.
//!
//! They are not reads for agents or read-only connections (`classify_read_only` still refuses
//! them): what runs behind a procedure's name is the server's to decide, and those barriers
//! accept only what the core can prove from the text. The guard is a safety net against slips
//! (ADR-029), and these are written exactly, token by token, so a statement that only looks like
//! one of them still asks:
//! - `[EXEC | EXECUTE] [sys.]name [argument, …]`, where `name` is one of [`PROCEDURES`] written
//!   in lower case as the server names it (under a case-sensitive collation another case could
//!   find a procedure of the database's own), and `sys` too; each argument a literal or a plain
//!   name, optionally `@parameter =` before it: no variable, expression, `OUTPUT`, `WITH`, `AT`,
//!   return value (`EXEC @rc = …`), other schema or database;
//! - `DBCC command [( argument, … )] [WITH option, …]` with a command of [`DBCC_COMMANDS`] (only
//!   `SQLPERF(LOGSPACE)` of `SQLPERF`) and options of [`DBCC_OPTIONS`];
//! - `SET option, … ON | OFF` where every option is one of [`DISPLAY_SETTINGS`] or `STATISTICS`
//!   and one of [`STATISTICS_TOPICS`].
//!
//! Nothing may follow but a `;`, and no comment may stay: the caller blanks comments as the
//! dialect reads them first.

use sqlparser::dialect::MsSqlDialect;
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

/// System procedures that only report on the server, the database or an object. `sp_spaceused`
/// only without `@updateusage` (it runs `DBCC UPDATEUSAGE`, which corrects the catalog's counts),
/// so with at most one argument by position.
const PROCEDURES: &[&str] = &[
    "sp_who",
    "sp_who2",
    "sp_help",
    "sp_helpindex",
    "sp_helptext",
    "sp_helpconstraint",
    "sp_helpdb",
    "sp_helpfile",
    "sp_columns",
    "sp_tables",
    "sp_spaceused",
    "sp_databases",
    "sp_lock",
];

/// `DBCC` commands that only report. Never one that checks (`CHECKDB` and its family read the
/// whole database and their options repair), shrinks, reseeds, frees caches or clears
/// statistics; `SQLPERF` only with `LOGSPACE` (`SQLPERF('sys.dm_os_wait_stats', CLEAR)` clears).
const DBCC_COMMANDS: &[&str] = &[
    "opentran",
    "inputbuffer",
    "sqlperf",
    "show_statistics",
    "useroptions",
    "tracestatus",
];

/// The `WITH` options of those `DBCC` commands that change only how the report is shown.
const DBCC_OPTIONS: &[&str] = &[
    "no_infomsgs",
    "tableresults",
    "stat_header",
    "density_vector",
    "histogram",
];

/// Session options that change only what the session shows: plans instead of results, and no
/// row count messages.
const DISPLAY_SETTINGS: &[&str] = &["showplan_xml", "showplan_text", "showplan_all", "nocount"];

/// What `SET STATISTICS` may show.
const STATISTICS_TOPICS: &[&str] = &["io", "time", "xml", "profile"];

/// Whether `sql`, one SQL Server statement with its comments blanked, is exactly one of the
/// statements that only show the server (see the module's documentation).
pub(crate) fn only_shows(sql: &str) -> bool {
    let Ok(tokens) = Tokenizer::new(&MsSqlDialect {}, sql).tokenize() else {
        return false;
    };
    let mut code = Vec::new();
    for token in tokens {
        match token {
            Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab)
            | Token::EOF => {}
            // A comment the caller did not blank: never read past it.
            Token::Whitespace(_) => return false,
            other => code.push(other),
        }
    }
    if matches!(code.last(), Some(Token::SemiColon)) {
        code.pop();
    }
    let mut at = Cursor {
        tokens: &code,
        i: 0,
    };
    let shows = match at.peek_word().as_deref() {
        Some("exec" | "execute") => {
            at.i += 1;
            system_procedure(&mut at)
        }
        Some("dbcc") => {
            at.i += 1;
            dbcc(&mut at)
        }
        Some("set") => {
            at.i += 1;
            display_setting(&mut at)
        }
        // A procedure without `EXEC`, which SQL Server runs only first in its batch; elsewhere
        // the batch does not compile.
        _ => system_procedure(&mut at),
    };
    shows && at.done()
}

/// The tokens of a statement, read from the start.
struct Cursor<'a> {
    tokens: &'a [Token],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn advance(&mut self) -> Option<&'a Token> {
        let token = self.tokens.get(self.i);
        self.i += 1;
        token
    }

    /// The next token's word in lower case, if it is a word outside quotes and brackets.
    fn peek_word(&self) -> Option<String> {
        match self.tokens.get(self.i) {
            Some(Token::Word(word)) if word.quote_style.is_none() => {
                Some(word.value.to_ascii_lowercase())
            }
            _ => None,
        }
    }

    /// [`Cursor::peek_word`], taking the word.
    fn word(&mut self) -> Option<String> {
        let word = self.peek_word()?;
        self.i += 1;
        Some(word)
    }

    /// Takes the next token if it is `token`.
    fn eat(&mut self, token: &Token) -> bool {
        let found = self.tokens.get(self.i) == Some(token);
        if found {
            self.i += 1;
        }
        found
    }

    fn done(&self) -> bool {
        self.i >= self.tokens.len()
    }
}

/// `[sys.]name [argument, …]`, after `EXEC` if there was one.
fn system_procedure(at: &mut Cursor) -> bool {
    let exact = |token: Option<&Token>, expected: &str| matches!(token, Some(Token::Word(word)) if word.quote_style.is_none() && word.value == expected);
    if exact(at.tokens.get(at.i), "sys") && at.tokens.get(at.i + 1) == Some(&Token::Period) {
        at.i += 2;
    }
    let name = match at.advance() {
        Some(Token::Word(word))
            if word.quote_style.is_none() && PROCEDURES.contains(&word.value.as_str()) =>
        {
            word.value.as_str()
        }
        _ => return false,
    };
    let mut by_position = 0usize;
    let mut first = true;
    while !at.done() {
        if !first && !at.eat(&Token::Comma) {
            return false;
        }
        first = false;
        let parameter = match (at.tokens.get(at.i), at.tokens.get(at.i + 1)) {
            (Some(Token::Word(word)), Some(Token::Eq))
                if word.quote_style.is_none()
                    && word.value.starts_with('@')
                    && !word.value.starts_with("@@") =>
            {
                at.i += 2;
                Some(word.value.to_ascii_lowercase())
            }
            _ => None,
        };
        match parameter.as_deref() {
            Some("@updateusage") if name == "sp_spaceused" => return false,
            Some(_) => {}
            None => by_position += 1,
        }
        if !value(at) {
            return false;
        }
    }
    // `sp_spaceused`'s second argument by position is `@updateusage`.
    !(name == "sp_spaceused" && by_position > 1)
}

/// One argument: a string, a number, `NULL`, `DEFAULT`, or a name (which T-SQL passes as its
/// text): plain and not reserved, or in brackets or double quotes. Never a variable, a function
/// or an expression.
fn value(at: &mut Cursor) -> bool {
    match at.advance() {
        Some(
            Token::SingleQuotedString(_) | Token::NationalStringLiteral(_) | Token::Number(..),
        ) => true,
        Some(Token::Minus) => matches!(at.advance(), Some(Token::Number(..))),
        Some(Token::Word(word)) => match word.quote_style {
            Some('[' | '"') => true,
            Some(_) => false,
            None => {
                let lower = word.value.to_ascii_lowercase();
                matches!(lower.as_str(), "null" | "default")
                    || (lower
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && lower.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !spelaion_dialect::sqlserver::is_reserved(&lower))
            }
        },
        _ => false,
    }
}

/// `command [( argument, … )] [WITH option, …]`, after `DBCC`.
fn dbcc(at: &mut Cursor) -> bool {
    let Some(command) = at.word() else {
        return false;
    };
    if !DBCC_COMMANDS.contains(&command.as_str()) {
        return false;
    }
    if at.eat(&Token::LParen) {
        match command.as_str() {
            "sqlperf" => {
                if at.word().as_deref() != Some("logspace") {
                    return false;
                }
            }
            "useroptions" => return false,
            _ => {
                let mut first = true;
                while !at.eat(&Token::RParen) {
                    if at.done() || (!first && !at.eat(&Token::Comma)) || !value(at) {
                        return false;
                    }
                    first = false;
                }
                // The list's `)` is taken.
                return with_options(at);
            }
        }
        if !at.eat(&Token::RParen) {
            return false;
        }
    } else if command == "sqlperf" {
        return false;
    }
    with_options(at)
}

/// `[WITH option, …]` after a `DBCC` command, each option one of [`DBCC_OPTIONS`].
fn with_options(at: &mut Cursor) -> bool {
    if at.peek_word().as_deref() != Some("with") {
        return true;
    }
    at.i += 1;
    loop {
        if !at
            .word()
            .is_some_and(|option| DBCC_OPTIONS.contains(&option.as_str()))
        {
            return false;
        }
        if !at.eat(&Token::Comma) {
            return true;
        }
    }
}

/// `option, … ON | OFF`, after `SET`.
fn display_setting(at: &mut Cursor) -> bool {
    let mut statistics = false;
    loop {
        let Some(option) = at.word() else {
            return false;
        };
        let shown = if option == "statistics" {
            statistics = true;
            at.word()
                .is_some_and(|topic| STATISTICS_TOPICS.contains(&topic.as_str()))
        } else {
            DISPLAY_SETTINGS.contains(&option.as_str())
                || (statistics && STATISTICS_TOPICS.contains(&option.as_str()))
        };
        if !shown {
            return false;
        }
        if !at.eat(&Token::Comma) {
            break;
        }
    }
    matches!(at.word().as_deref(), Some("on" | "off"))
}

#[cfg(test)]
mod tests {
    use super::only_shows;

    #[test]
    fn what_only_shows_the_server_is_read_exactly() {
        for sql in [
            "EXEC sp_who",
            "exec sp_who;",
            "EXECUTE sp_who 'active'",
            "exec sp_who @loginame = 'sa'",
            "exec sp_who2",
            "sp_who",
            "sp_who2 active",
            "EXEC sys.sp_who",
            "exec sp_help",
            "exec sp_help 'dbo.orders'",
            "exec sp_help N'dbo.orders'",
            "exec sp_help orders",
            "exec sp_help [dbo.orders]",
            "exec sp_helpindex 'dbo.orders'",
            "exec sp_helptext 'dbo.v', NULL",
            "exec sp_helptext @objname = N'dbo.v'",
            "exec sp_columns @table_name = 'orders', @table_owner = 'dbo'",
            "exec sp_spaceused",
            "exec sp_spaceused 'dbo.orders'",
            "exec sp_spaceused @objname = 'dbo.orders', @oneresultset = 1",
            "exec sp_databases",
            "exec sp_helpdb",
            "exec sp_tables @table_type = \"'TABLE'\"",
            "exec sp_lock 52",
            "DBCC OPENTRAN",
            "dbcc opentran (tempdb)",
            "DBCC OPENTRAN WITH TABLERESULTS, NO_INFOMSGS",
            "DBCC SQLPERF(LOGSPACE)",
            "dbcc sqlperf (logspace) with no_infomsgs",
            "DBCC INPUTBUFFER(52)",
            "DBCC INPUTBUFFER (52, 0) WITH NO_INFOMSGS",
            "DBCC SHOW_STATISTICS ('dbo.orders', ix_orders) WITH HISTOGRAM",
            "DBCC USEROPTIONS",
            "DBCC TRACESTATUS (-1)",
            "SET SHOWPLAN_XML ON",
            "set showplan_text off;",
            "SET SHOWPLAN_ALL ON",
            "SET STATISTICS IO ON",
            "SET STATISTICS IO, TIME ON",
            "SET STATISTICS XML OFF",
            "SET STATISTICS PROFILE ON",
            "SET NOCOUNT ON",
        ] {
            assert!(only_shows(sql), "{sql}");
        }
    }

    #[test]
    fn what_only_looks_like_it_is_not() {
        for sql in [
            // Other procedures, other schemas and databases, another case of the name.
            "exec sp_rename 'a', 'b'",
            "exec sp_configure 'show advanced options', 1",
            "exec sp_who_custom",
            "exec dbo.sp_who",
            "exec master..sp_who",
            "exec master.sys.sp_who",
            "exec SYS.sp_who",
            "exec SP_WHO",
            "exec [sp_who]",
            "exec sys.[sp_who]",
            // Arguments that are not literals or names, and what may follow them.
            "exec sp_who @x",
            "exec sp_who @loginame = @x",
            "exec sp_who @@spid",
            "exec sp_who 'sa' output",
            "exec sp_who 1 + 1",
            "exec sp_who (select 1)",
            "exec sp_help t, ",
            "exec sp_help delete",
            "exec sp_who with recompile",
            "exec sp_who with result sets ((a int))",
            "exec sp_who at linked",
            "exec @rc = sp_who",
            "exec ('sp_who')",
            "exec sp_who 'active' delete from t",
            "exec sp_who\ndelete from t where id = 1",
            "exec sp_who; exec sp_rename 'a', 'b'",
            "insert into t exec sp_who",
            // sp_spaceused's @updateusage writes the catalog's counts.
            "exec sp_spaceused 'dbo.orders', 'true'",
            "exec sp_spaceused @updateusage = 'true'",
            "exec sp_spaceused @objname = 'dbo.orders', @UPDATEUSAGE = 'false'",
            // DBCC commands that check, repair, shrink, reseed, free or clear.
            "dbcc checkdb",
            "dbcc checkdb (shop, repair_allow_data_loss)",
            "dbcc checkident ('t', reseed, 0)",
            "dbcc shrinkfile (1)",
            "dbcc freeproccache",
            "dbcc dropcleanbuffers",
            "dbcc updateusage (0)",
            "dbcc traceon (1204, -1)",
            "dbcc sqlperf ('sys.dm_os_wait_stats', clear)",
            "dbcc sqlperf",
            "dbcc sqlperf (logspace) with all_errormsgs",
            "dbcc opentran with stats_stream",
            "dbcc useroptions (1)",
            "dbcc inputbuffer (@@spid)",
            "dbcc opentran delete from t",
            // SET options that change more than what is shown.
            "set xact_abort on",
            "set implicit_transactions on",
            "set nocount, implicit_transactions on",
            "set showplan_xml on, xact_abort on",
            "set statistics io on delete from t",
            "set statistics on",
            "set io on",
            "set nocount 1",
            "set @x = 1",
            "set rowcount 1",
            "set showplan_xml",
            // A comment the caller left.
            "exec sp_who -- why",
            "select 1",
            "",
        ] {
            assert!(!only_shows(sql), "{sql}");
        }
    }
}
