use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{self, Opening, RegionKind, SemicolonScanner};

/// HiveQL's lexical rules, which Spark SQL and Impala share, under each engine's own name (`hive`,
/// `spark`, `kyuubi`, `impala`): `` `…` `` names with a doubled backquote, strings in `'…'` and in
/// `"…"` (a double quote is a string here, not a name) where a backslash escapes the next
/// character, `--` comments and block comments that do not nest. HiveServer2 runs one statement
/// per call, so a script is always split here first.
///
/// The name is the engine's, never another's: the core's barriers are chosen by dialect name, and
/// none answers to these (they have no read barrier, ADR-020).
///
/// Spark alone nests block comments and continues a `--` comment past a backslash right before a
/// line feed ([`spark_opening`]).
pub struct HiveDialect {
    name: &'static str,
    opening: Opening,
    /// See [`Dialect::other_comments`].
    others: &'static [&'static dyn Dialect],
}

/// How Spark's other versions end block comments (SDB-721). They are only read, never sent as,
/// so the name they carry says nothing: Kyuubi's are the same.
static SPARK_OTHERS: [&dyn Dialect; 2] = [
    // Spark 3.0 and older: a comment ends at its first `*/`.
    &HiveDialect {
        name: "spark",
        opening: spark_flat_opening,
        others: &[],
    },
    // Spark's `master`: a `/*+` inside a comment nests too.
    &HiveDialect {
        name: "spark",
        opening: spark_nested_hints_opening,
        others: &[],
    },
];

impl HiveDialect {
    pub const fn named(name: &'static str) -> Self {
        Self {
            name,
            opening,
            others: &[],
        }
    }

    /// Spark SQL's reading ([`spark_opening`]), for Spark and for Kyuubi, which hands what is
    /// not a command of its own to its engine: Spark, unless it is set to another.
    pub const fn spark(name: &'static str) -> Self {
        Self {
            name,
            opening: spark_opening,
            others: &SPARK_OTHERS,
        }
    }
}

impl Dialect for HiveDialect {
    fn name(&self) -> &'static str {
        self.name
    }

    /// A client command line (ADR-078) is resolved only by the editor's run: never sent.
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        crate::refuse_client_command(statement)
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(SemicolonScanner::new(script, self.opening))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(SemicolonScanner::new(script, self.opening))
    }

    fn comment_ranges(&self, script: &str) -> Option<Vec<std::ops::Range<usize>>> {
        Some(scanner::comment_ranges(SemicolonScanner::new(
            script,
            self.opening,
        )))
    }

    /// Always in backquotes, a `` ` `` doubled: the only way these engines quote a name.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "``"))
    }

    fn other_comments(&self) -> &'static [&'static dyn Dialect] {
        self.others
    }
}

/// [`opening`], with what Spark's `SqlBaseLexer.g4` reads otherwise (checked with the parsers of
/// Spark 3.5.10 and 4.3.0):
///
/// - A `--` comment goes on past a backslash right before a line feed (SDB-666):
///   `'--' ('\\\n' | ~[\r\n])* '\r'? '\n'?`. `update t set a = 1 -- c:\` and `where id = 1` on
///   the next line changes every row there. A backslash before a carriage return continues
///   nothing.
/// - Block comments nest, except a hint (SDB-714, [`spark_comment_end`]): `/* /* */ ' */ drop
///   table t` drops the table there. Spark's other versions end them elsewhere
///   ([`SPARK_OTHERS`]).
fn spark_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    spark_reading(script, i, SparkNesting::ExceptHints)
}

fn spark_flat_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    spark_reading(script, i, SparkNesting::Flat)
}

fn spark_nested_hints_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    spark_reading(script, i, SparkNesting::All)
}

/// Which openings inside a block comment nest, by Spark version.
#[derive(Clone, Copy)]
enum SparkNesting {
    /// None: Spark 3.0 and older.
    Flat,
    /// `/*` but not `/*+`: Spark 3.5.10 and 4.3.0.
    ExceptHints,
    /// `/*+` too: Spark's `master`.
    All,
}

fn spark_reading(script: &str, i: usize, nesting: SparkNesting) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    // A statement's own hint is read to its first `*/` by every version ([`opening`]).
    if b[i..].starts_with(b"/*") && !b[i..].starts_with(b"/*+") {
        let end = match nesting {
            SparkNesting::Flat => return opening(script, i),
            SparkNesting::ExceptHints => spark_comment_end(b, i, false),
            SparkNesting::All => spark_comment_end(b, i, true),
        };
        return Some((RegionKind::Comment, end));
    }
    if !b[i..].starts_with(b"--") {
        return opening(script, i);
    }
    let mut end = crate::through_line_break(b, i);
    while end < b.len() && b[..end].ends_with(b"\\\n") {
        end = crate::through_line_break(b, end);
    }
    Some((RegionKind::Comment, end))
}

/// The byte after the block comment that starts at `i`, as Spark reads it: comments nest, but a
/// `/*+` inside one opens nothing (`BRACKETED_COMMENT`'s `{!isHint()}?`), so
/// `/* /*+ */ drop table t` is a comment and a `DROP`; unless `hints_nest`.
fn spark_comment_end(b: &[u8], mut i: usize, hints_nest: bool) -> usize {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i..] {
            [b'/', b'*', ref rest @ ..] if hints_nest || rest.first() != Some(&b'+') => {
                depth += 1;
                i += 2;
            }
            [b'*', b'/', ..] => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    b.len()
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. An unterminated one runs to the end of the script. The scanner's one
/// reading of them (HiveQL's statements end at a `;` outside them: [`SemicolonScanner`]).
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        q @ (b'\'' | b'"') => {
            let mut j = i + 1;
            while j < b.len() {
                match b[j] {
                    b'\\' => j += 2,
                    c if c == q => return Some((RegionKind::String, j + 1)),
                    _ => j += 1,
                }
            }
            Some((RegionKind::String, b.len()))
        }
        b'`' => {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'`' {
                    if b.get(j + 1) == Some(&b'`') {
                        j += 2;
                        continue;
                    }
                    return Some((RegionKind::QuotedName, j + 1));
                }
                j += 1;
            }
            Some((RegionKind::QuotedName, b.len()))
        }
        // To a carriage return or a line feed, as Hive's, Spark's and Impala's lexers end it
        // (SDB-551).
        b'-' if b.get(i + 1) == Some(&b'-') => {
            Some((RegionKind::Comment, crate::through_line_break(b, i)))
        }
        b'/' if b.get(i + 1) == Some(&b'*') => Some((
            RegionKind::Comment,
            script[i + 2..]
                .find("*/")
                .map_or(b.len(), |p| i + 2 + p + 2),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(script: &str) -> Vec<&str> {
        parts_of(&HiveDialect::named("hive"), script)
    }

    fn parts_of<'a>(d: &HiveDialect, script: &'a str) -> Vec<&'a str> {
        d.split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    #[test]
    fn splits_simple_statements() {
        assert_eq!(
            parts("use sales; select 1;\n\n select 2"),
            ["use sales", "select 1", "select 2"]
        );
    }

    #[test]
    fn ignores_empty_and_comment_only_statements() {
        assert_eq!(
            parts(";; -- nothing\n; /* neither; */ ;select 1;\n-- end"),
            ["select 1"]
        );
    }

    #[test]
    fn both_quotes_are_strings_with_backslash_escapes() {
        assert_eq!(
            parts("select 'it\\'s; fine', \"a\\\";b\", 'c\\\\'; select 2"),
            ["select 'it\\'s; fine', \"a\\\";b\", 'c\\\\'", "select 2"]
        );
    }

    #[test]
    fn backquoted_names_double_their_quote() {
        assert_eq!(
            parts("select `a;b`, `c``;d` from t; select 2"),
            ["select `a;b`, `c``;d` from t", "select 2"]
        );
    }

    #[test]
    fn an_open_quote_runs_to_the_end() {
        assert_eq!(parts("select 'a; select 2"), ["select 'a; select 2"]);
        assert_eq!(parts("select 'a\\'; select 2"), ["select 'a\\'; select 2"]);
    }

    /// SDB-666: from the engines' own lexers.
    #[test]
    fn a_backslash_before_a_line_feed_continues_a_line_comment_on_spark_only() {
        let spark = HiveDialect::spark("spark");
        let script = "select 1 -- c:\\\n; x\\\ny\n, 2; select 3";
        assert_eq!(
            parts_of(&spark, script),
            ["select 1 -- c:\\\n; x\\\ny\n, 2", "select 3"]
        );
        assert_eq!(parts(script).len(), 3);
        // The line feed right after the dashes' backslash, and after two backslashes.
        for comment in ["--\\\n;\n", "-- a\\\\\n;\n"] {
            assert_eq!(parts_of(&spark, comment), [""; 0], "{comment:?}");
        }
        // Not before a carriage return, nor with anything between, nor outside a comment.
        for script in [
            "select 1 -- a\\\r\n; select 2",
            "select 1 -- a\\\r; select 2",
            "select 1 -- a\\ \n; select 2",
            "select 1 \\\n; select 2",
        ] {
            assert_eq!(parts_of(&spark, script).len(), 2, "{script:?}");
        }
        // At the end of the text, the comment just ends.
        assert_eq!(parts_of(&spark, "select 1 -- a\\\n"), ["select 1 -- a\\"]);
    }

    /// SDB-714: what the parsers of Spark 3.5.10 and 4.3.0 answered.
    #[test]
    fn block_comments_nest_on_spark_only() {
        for spark in [HiveDialect::spark("spark"), HiveDialect::spark("kyuubi")] {
            let code = |script: &str| -> String {
                spark
                    .code_ranges(script)
                    .into_iter()
                    .map(|r| &script[r])
                    .collect()
            };
            for (script, read) in [
                ("/* /* */ ' */ drop table t", " drop table t"),
                ("/* /* */ drop table t -- */ select 1", " select 1"),
                ("/*/*/ ' */ */ drop table t", " drop table t"),
                // A hint inside a comment opens nothing.
                ("/* /*+ */ drop table t -- */ select 1", " drop table t "),
                // A hint of the statement's ends at its first `*/`.
                ("select /*+ a /* b */ 1", "select  1"),
                // Never closed: a comment to the end.
                ("/* /* */ drop table t", ""),
            ] {
                assert_eq!(code(script), read, "{script:?}");
            }
            assert_eq!(
                parts_of(&spark, "select 1 /* a; /* b; */ c; */ ; select 2"),
                ["select 1 /* a; /* b; */ c; */", "select 2"]
            );
        }
        for name in ["hive", "impala"] {
            assert_eq!(
                parts_of(&HiveDialect::named(name), "/* /* */ select 1; */ select 2"),
                ["/* /* */ select 1", "*/ select 2"]
            );
        }
    }

    /// SDB-721: the same comments as Spark's other versions end them.
    #[test]
    fn spark_gives_the_other_ends_of_a_block_comment() {
        for spark in [HiveDialect::spark("spark"), HiveDialect::spark("kyuubi")] {
            let others: Vec<_> = spark.other_comments().to_vec();
            let code = |script: &str| -> Vec<String> {
                others
                    .iter()
                    .map(|d| {
                        d.code_ranges(script)
                            .into_iter()
                            .map(|r| &script[r])
                            .collect()
                    })
                    .collect()
            };
            assert_eq!(
                code("/* /* */ drop table t -- */ select 1"),
                [" drop table t ", " select 1"]
            );
            assert_eq!(
                code("/* /*+ */ drop table t -- */ select 1"),
                [" drop table t ", " select 1"]
            );
            // Alike everywhere: a plain comment, a statement's hint, a continued `--` comment.
            for script in [
                "/* a */ select /*+ b /* c */ 1 -- d\\\n e\n, 2",
                "select '/* /* */' /* never closed",
            ] {
                let own: String = spark
                    .code_ranges(script)
                    .into_iter()
                    .map(|r| &script[r])
                    .collect();
                assert_eq!(code(script), [own.clone(), own], "{script:?}");
            }
        }
        for name in ["hive", "impala"] {
            assert!(HiveDialect::named(name).other_comments().is_empty());
        }
    }

    /// SDB-723: a comment is told from the string or the name it touches, on either side.
    #[test]
    fn comment_ranges_give_the_comments_that_touch_a_string() {
        let comments = |d: &dyn Dialect, script: &str| -> Vec<String> {
            d.comment_ranges(script)
                .unwrap()
                .into_iter()
                .map(|r| script[r].to_string())
                .collect()
        };
        let hive = HiveDialect::named("hive");
        assert_eq!(
            comments(&hive, "/* a */'-- b'/* c */`/* d */`-- e\n\"\\\"/* f */\""),
            ["/* a */", "/* c */", "-- e\n"]
        );
        let spark = HiveDialect::spark("spark");
        let script = "'a'/* /*+ */ -- */ ;";
        assert_eq!(comments(&spark, script), ["/* /*+ */", "-- */ ;"]);
        let [flat, hints_nest] = spark.other_comments() else {
            panic!("Spark names two other readings");
        };
        assert_eq!(comments(*flat, script), ["/* /*+ */", "-- */ ;"]);
        assert_eq!(comments(*hints_nest, script), ["/* /*+ */ -- */"]);
    }

    #[test]
    fn it_quotes_with_backquotes_under_each_engines_name() {
        for name in ["hive", "spark", "kyuubi", "impala"] {
            let d = HiveDialect::named(name);
            assert_eq!(d.name(), name);
            assert_eq!(d.quote_identifier("a`b"), "`a``b`");
        }
    }

    #[test]
    fn code_ranges_leave_out_strings_names_and_comments() {
        let d = HiveDialect::named("hive");
        let script = "select ':x', `:y`, :z -- :w";
        let code: String = d
            .code_ranges(script)
            .into_iter()
            .map(|r| &script[r])
            .collect();
        assert!(code.contains(":z"), "{code}");
        assert!(!code.contains(":x") && !code.contains(":y") && !code.contains(":w"));
    }
}
