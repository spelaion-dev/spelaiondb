//! Property tests of every dialect's splitter (SDB-156).
//!
//! The example tests next to each dialect cover what their author thought of. These generate
//! the inputs: scripts built from the tricky pieces of each dialect (quotes and their escapes,
//! nested comments, `$tag$` bodies, bracket names, `BEGIN … END`, `DELIMITER`, `GO`, executable
//! comments, PL/SQL units, `COPY` data) must split back into the statements they were built
//! from, and any text at all must split without a panic into spans that never overlap and that
//! leave out nothing but comments, white space and separators.
//!
//! In CI the cases are bounded and the seed is fixed, so a run is the same every time and a
//! failure prints its smallest input. `SPELAION_FUZZ_CASES=<n>` runs `n` cases per property
//! with a random seed (`PROPTEST_RNG_SEED` fixes it), for long runs on a machine or on a
//! schedule, never in a pull request's job.

use std::ops::Range;
use std::sync::Arc;

use proptest::prelude::*;
use proptest::strategy::Union;
use proptest::test_runner::{Config, RngSeed};
use spelaion_dialect::{MysqlDialect, for_engine};
use spelaion_driver_api::{Dialect, StatementSpan};

// ------------------------------------------------------------------------------------ setup

fn config(cases: u32) -> Config {
    let fuzz = std::env::var("SPELAION_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok());
    match fuzz {
        Some(cases) => Config {
            cases,
            failure_persistence: None,
            ..Config::default()
        },
        None => Config {
            cases,
            rng_seed: RngSeed::Fixed(0x5DB_0156),
            failure_persistence: None,
            ..Config::default()
        },
    }
}

/// Every engine name the configuration may give (`for_engine`).
const ENGINES: &[&str] = &[
    "postgres",
    "mysql",
    "mariadb",
    "sqlite",
    "sqlserver",
    "duckdb",
    "mongodb",
    "clickhouse",
    "redis",
    "trino",
    "presto",
    "oracle",
    "neo4j",
    "databend",
    "spanner",
    "libsql",
    "cassandra",
    "tdengine",
    "orientdb",
    "surrealdb",
    "couchbase",
    "harper",
    "flightsql",
    "dremio",
    "gizmosql",
    "h2",
    "hsqldb",
    "firebird",
    "hive",
    "spark",
    "kyuubi",
    "impala",
    "firestore",
    "elasticsearch",
    "opensearch",
    "solr",
    "meilisearch",
    "couchdb",
];

/// The `sql_mode`s that read MySQL text otherwise than the default.
const MYSQL_MODES: &[&str] = &[
    "NO_BACKSLASH_ESCAPES",
    "ANSI_QUOTES",
    "ANSI,NO_BACKSLASH_ESCAPES",
];

fn dialect(engine: &str) -> Arc<dyn Dialect> {
    for_engine(engine).unwrap_or_else(|| panic!("{engine} has no dialect"))
}

fn mysql_mode(mode: &str) -> Arc<dyn Dialect> {
    MysqlDialect
        .with_sql_mode(mode)
        .expect("MySQL reads every mode")
}

/// Every dialect, with a label: one per engine, and MySQL under each `sql_mode` that changes how
/// its text is read.
fn every_dialect() -> Vec<(String, Arc<dyn Dialect>)> {
    let mut all: Vec<(String, Arc<dyn Dialect>)> = ENGINES
        .iter()
        .map(|engine| (engine.to_string(), dialect(engine)))
        .collect();
    for mode in MYSQL_MODES {
        all.push((format!("mysql[{mode}]"), mysql_mode(mode)));
    }
    all
}

// ------------------------------------------------------------------------------- invariants

/// What holds for any text: spans and code ranges inside the text, on character boundaries,
/// in order and never overlapping; spans not empty and without white space around them; a
/// `COPY`'s data after its statement and before the next one.
fn check_shape(label: &str, dialect: &dyn Dialect, script: &str) -> Result<(), TestCaseError> {
    let spans = dialect.split_statements(script);
    let mut last_end = 0;
    for span in &spans {
        prop_assert!(
            span.start < span.end && span.end <= script.len(),
            "{label}: span {span:?} out of the text"
        );
        prop_assert!(
            script.is_char_boundary(span.start) && script.is_char_boundary(span.end),
            "{label}: span {span:?} cuts a character"
        );
        prop_assert!(
            span.start >= last_end,
            "{label}: span {span:?} overlaps the one before"
        );
        let text = span.text(script);
        prop_assert_eq!(
            text,
            text.trim(),
            "{}: span with white space around it",
            label
        );
        last_end = span.end;
        if let Some(data) = dialect.copy_data(script, span) {
            prop_assert!(
                span.end <= data.start && data.start <= data.end && data.end <= script.len(),
                "{label}: COPY data {data:?} out of place after {span:?}"
            );
            prop_assert!(
                script.is_char_boundary(data.start) && script.is_char_boundary(data.end),
                "{label}: COPY data {data:?} cuts a character"
            );
            last_end = last_end.max(data.end);
        }
    }
    let mut last_end = 0;
    for (n, range) in dialect.code_ranges(script).into_iter().enumerate() {
        prop_assert!(
            range.start < range.end && range.end <= script.len(),
            "{label}: code range {range:?} out of the text or empty"
        );
        prop_assert!(
            script.is_char_boundary(range.start) && script.is_char_boundary(range.end),
            "{label}: code range {range:?} cuts a character"
        );
        prop_assert!(
            n == 0 || range.start > last_end,
            "{label}: code range {range:?} overlaps or touches the one before"
        );
        last_end = range.end;
    }
    Ok(())
}

/// Whether a line left between statements is one of the dialect's separators, which are not
/// statements: SQL Server's `GO [count]`, Oracle's `/`, a psql meta-command PostgreSQL skips
/// (`\restrict`) or a `COPY` data terminator (`\.`), MySQL's `DELIMITER x`.
fn separator_line(label: &str, line: &str) -> bool {
    let line = line.trim();
    let mut words = line.split_whitespace();
    match label {
        "sqlserver" => {
            words.next().is_some_and(|w| w.eq_ignore_ascii_case("go"))
                && words
                    .next()
                    .is_none_or(|n| n.bytes().all(|c| c.is_ascii_digit()))
                && words.next().is_none()
        }
        "oracle" => line == "/",
        // `SET TERM <new> <old>`: the client's, never a statement.
        "firebird" => {
            words.next().is_some_and(|w| w.eq_ignore_ascii_case("set"))
                && words.next().is_some_and(|w| w.eq_ignore_ascii_case("term"))
        }
        "postgres" => line.starts_with('\\'),
        _ if label.starts_with("mysql") || label == "mariadb" => words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("delimiter")),
        _ => false,
    }
}

/// The text the splitter left out of every statement that is neither white space, a comment,
/// a `;` nor a separator line: the first such piece, or `None`. Comments are told by the
/// dialect's own code ranges, so this checks the splitter against the reading the placeholder
/// scanner uses. For MySQL a standalone executable comment (`/*! … */`, which the server runs)
/// counts as text left out (SDB-113).
fn left_out(label: &str, dialect: &dyn Dialect, script: &str) -> Option<String> {
    let mut covered: Vec<Range<usize>> = Vec::new();
    for span in dialect.split_statements(script) {
        covered.push(span.start..span.end);
        // PostgreSQL also holds apart the data of a refused `COPY` behind punctuation
        // (SDB-513): neither SQL nor data sent, and no more lost than the statement it follows.
        let data = if dialect.name() == "postgres" {
            spelaion_dialect::postgres::held_copy_data(script, &span)
        } else {
            dialect.copy_data(script, &span)
        };
        if let Some(data) = data {
            // With its `\.` line, which is neither SQL nor data.
            let rest = &script[data.end..];
            let end = if rest.starts_with("\\.") {
                data.end + rest.find('\n').map_or(rest.len(), |n| n + 1)
            } else {
                data.end
            };
            covered.push(data.start..end);
        }
    }
    covered.sort_by_key(|r| r.start);
    let mut gaps = Vec::new();
    let mut at = 0;
    for range in &covered {
        if range.start > at {
            gaps.push(at..range.start);
        }
        at = at.max(range.end);
    }
    if at < script.len() {
        gaps.push(at..script.len());
    }
    let code = dialect.code_ranges(script);
    let in_code = |i: usize| code.iter().any(|r| r.contains(&i));
    let mysql = label.starts_with("mysql") || label == "mariadb";
    // CQL and TDengine send no statement without a word (a lone string or `$$` body, a lone
    // sign), which their servers would refuse anyway.
    let wordless_allowed = matches!(label, "cassandra" | "tdengine");
    // A custom delimiter (MySQL's `DELIMITER`, Firebird's `SET TERM`) can be any text: what is
    // left between statements is not checked then.
    let lower = script.to_ascii_lowercase();
    let custom_delimiter =
        (mysql && lower.contains("delimiter")) || (label == "firebird" && lower.contains("term"));
    for gap in &gaps {
        if !custom_delimiter {
            let masked: String = script[gap.clone()]
                .char_indices()
                .map(|(i, c)| match c {
                    '\n' => '\n',
                    _ if in_code(gap.start + i) => c,
                    _ => ' ',
                })
                .collect();
            let stray = masked
                .split('\n')
                .filter(|line| !separator_line(label, line))
                .flat_map(str::chars)
                .any(|c| {
                    if wordless_allowed {
                        // Their words are ASCII, as their servers' names are.
                        c.is_ascii_alphanumeric() || c == '_'
                    } else {
                        !c.is_whitespace() && c != ';'
                    }
                });
            if stray {
                return Some(script[gap.clone()].to_string());
            }
        }
        // What is not code and starts in the gap must be a comment, not a string or a name.
        let mut i = gap.start;
        while i < gap.end {
            let rest = &script[i..];
            let width = rest.chars().next().map_or(1, char::len_utf8);
            if in_code(i) || (i > 0 && !in_code(i - 1)) {
                i += width;
                continue;
            }
            let comment = ["--", "/*", "#", "//"].iter().any(|o| rest.starts_with(o));
            let executable = mysql && {
                let head = rest.as_bytes();
                head.starts_with(b"/*!")
                    || (head.len() >= 4
                        && head.starts_with(b"/*")
                        && head[2].eq_ignore_ascii_case(&b'm')
                        && head[3] == b'!')
            };
            if (!comment || executable) && !wordless_allowed {
                return Some(script[gap.clone()].to_string());
            }
            i += width;
        }
    }
    None
}

// ------------------------------------------------------------------------------- generators

type S = BoxedStrategy<String>;

/// Text made of `chars`, up to `max` of them.
fn text_of(chars: &str, max: usize) -> S {
    let chars: Vec<char> = chars.chars().collect();
    prop::collection::vec(prop::sample::select(chars), 0..max)
        .prop_map(|v| v.into_iter().collect())
        .boxed()
}

/// What goes in a quoted text or a comment: every dialect's separators and the openers of its
/// comments, quotes and bodies, line breaks and multibyte characters. Never a quote, a
/// backslash, `*` or `/`: each kind of text adds the ones it may hold.
const BODY: &str = "ab ;:#$@[]{}()<>!-.=go\n\té日🦀";
/// The body of a line comment: no line break.
const LINE: &str = "ab ;:#$@[]{}()<>!-./*'\"`=goé日";

fn single_quoted() -> S {
    text_of(&format!("{BODY}\"`*/"), 12)
        .prop_map(|b| format!("'{b}'"))
        .boxed()
}

fn double_quoted() -> S {
    text_of(&format!("{BODY}'`*/"), 12)
        .prop_map(|b| format!("\"{b}\""))
        .boxed()
}

fn line_comment() -> S {
    text_of(LINE, 12).prop_map(|b| format!("-- {b}\n")).boxed()
}

fn block_comment() -> S {
    text_of(&format!("{BODY}'\"`"), 12)
        .prop_map(|b| format!("/* {b} */"))
        .boxed()
}

/// A block comment with one nested inside it, for the dialects where they nest.
fn nested_comment() -> S {
    let body = || text_of(&format!("{BODY}'\"`"), 8);
    (body(), body(), body())
        .prop_map(|(a, b, c)| format!("/* {a} /* {b} */ {c} */"))
        .boxed()
}

/// Words that are nothing special to any splitter (no `BEGIN`, `END`, `CASE`, `GO`, `DECLARE`,
/// `DELIMITER`, `CREATE`, `MERGE`, `COPY`, `BATCH`; no `e`, `n` or `q` that a quote could join).
const WORDS: &[&str] = &[
    "from", "where", "t", "x", "y1", "and", "or", "not", "null", "1", "42", "0.5", "as", "on",
    "is", "in",
];
const OPS: &[&str] = &["=", "<>", "+", "*", ",", "(", ")", "."];

fn plain_atom() -> S {
    prop_oneof![
        prop::sample::select(WORDS).prop_map(str::to_string),
        prop::sample::select(OPS).prop_map(str::to_string),
    ]
    .boxed()
}

/// What every SQL dialect reads alike: words, `'…'`, `"…"` (a string or a name), `--` and
/// `/* */` comments. OrientDB reads `--` as code (its server refuses it as a comment), so its
/// statements hold none.
fn common_atoms(label: &str) -> Vec<(u32, S)> {
    let mut atoms = vec![
        (6, plain_atom()),
        (2, single_quoted()),
        (1, double_quoted()),
        (1, block_comment()),
    ];
    if label != "orientdb" {
        atoms.push((1, line_comment()));
    }
    atoms
}

/// A string whose body holds `\'` and `\\`, for the dialects where a backslash escapes.
fn backslash_string(quote: char) -> S {
    let plain: Vec<char> = format!("{BODY}*/").chars().collect();
    let piece = prop_oneof![
        3 => prop::sample::select(plain).prop_map(String::from),
        1 => Just(format!("\\{quote}")),
        1 => Just("\\\\".to_string()),
    ];
    prop::collection::vec(piece, 0..10)
        .prop_map(move |p| format!("{quote}{}{quote}", p.concat()))
        .boxed()
}

/// A quoted text whose closing character, doubled, stands for itself.
fn doubled(open: char, close: char) -> S {
    let plain: Vec<char> = format!("{BODY}*/").replace(close, "").chars().collect();
    let piece = prop_oneof![
        3 => prop::sample::select(plain).prop_map(String::from),
        1 => Just(format!("{close}{close}")),
    ];
    prop::collection::vec(piece, 0..10)
        .prop_map(move |p| format!("{open}{}{close}", p.concat()))
        .boxed()
}

/// A `$$ … $$` body, holding no `$`.
fn dollar_body() -> S {
    text_of(&format!("{BODY}'\"`*/").replace('$', ""), 12)
        .prop_map(|b| format!("$${b}$$"))
        .boxed()
}

/// A `$tag$ … $tag$` body, which may hold `$$` and other tags.
fn tagged_body() -> S {
    let plain: Vec<char> = format!("{BODY}'\"`*/").replace('$', "").chars().collect();
    let piece = prop_oneof![
        4 => prop::sample::select(plain).prop_map(String::from),
        1 => Just("$$".to_string()),
        1 => Just("$b$".to_string()),
    ];
    (
        prop::sample::select(vec!["a", "body", "x_1"]),
        prop::collection::vec(piece, 0..10),
    )
        .prop_map(|(tag, p)| format!("${tag}${}${tag}$", p.concat()))
        // The body must not close it early (`$a$` + `$$a` + `$a$` holds `$a$` inside).
        .prop_filter("a body that holds its own tag", |s| {
            let tag = &s[..=s[1..].find('$').map_or(0, |p| p + 1)];
            s[tag.len()..].find(tag) == Some(s.len() - 2 * tag.len())
        })
        .boxed()
}

/// What each dialect adds to [`common_atoms`]: its own quotes, escapes, comments and bodies.
fn extra_atoms(label: &str) -> Vec<(u32, S)> {
    match label {
        "postgres" | "duckdb" => {
            let mut extra = vec![
                (
                    1,
                    backslash_string('\'').prop_map(|s| format!("E{s}")).boxed(),
                ),
                (1, dollar_body()),
                (1, tagged_body()),
                (1, nested_comment()),
                (1, Just("$1".to_string()).boxed()),
                (1, Just("x::int".to_string()).boxed()),
            ];
            if label == "duckdb" {
                extra.push((
                    1,
                    single_quoted().prop_map(|k| format!("{{{k}: 1}}")).boxed(),
                ));
            }
            extra
        }
        "mysql" | "mariadb" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, doubled('`', '`')),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("# {b}\n")).boxed(),
            ),
            // `--` before a control byte opens a comment too (SDB-662).
            (
                1,
                (
                    prop::sample::select(vec!['\0', '\u{1}', '\u{b}', '\u{1f}', '\u{7f}', '\r']),
                    text_of(LINE, 10),
                )
                    .prop_map(|(c, b)| format!("--{c}{b}\n"))
                    .boxed(),
            ),
        ],
        "mysql[NO_BACKSLASH_ESCAPES]" => vec![
            // A backslash is an ordinary character: `'C:\'` is a whole string.
            (
                1,
                single_quoted()
                    .prop_map(|s| s.replace('\'', "") + "\\")
                    .prop_map(|b| format!("'{b}'"))
                    .boxed(),
            ),
            (1, doubled('\'', '\'')),
            (1, doubled('`', '`')),
        ],
        "mysql[ANSI_QUOTES]" => vec![
            (1, backslash_string('\'')),
            // `"…"` is a name: a backslash does not escape in it.
            (
                1,
                doubled('"', '"')
                    .prop_map(|s| format!("{}\\\"", &s[..s.len() - 1]))
                    .boxed(),
            ),
            (1, doubled('`', '`')),
        ],
        "mysql[ANSI,NO_BACKSLASH_ESCAPES]" => {
            vec![(1, doubled('\'', '\'')), (1, doubled('"', '"'))]
        }
        "sqlserver" => vec![
            (1, doubled('[', ']')),
            (1, doubled('\'', '\'').prop_map(|s| format!("N{s}")).boxed()),
            (1, nested_comment()),
            (
                1,
                single_quoted()
                    .prop_map(|s| format!("case when x = 1 then {s} else 2 end"))
                    .boxed(),
            ),
        ],
        "sqlite" | "libsql" => vec![
            (
                1,
                text_of(&format!("{BODY}'\"`*/").replace(']', ""), 10)
                    .prop_map(|b| format!("[{b}]"))
                    .boxed(),
            ),
            (1, doubled('`', '`')),
            (1, doubled('\'', '\'')),
        ],
        "oracle" => {
            let q = |open: char, close: char| {
                text_of(&format!("{BODY}'\"`*/").replace(close, ""), 10)
                    .prop_map(move |b| format!("q'{open}{b}{close}'"))
                    .boxed()
            };
            vec![
                (1, q('[', ']')),
                (1, q('{', '}')),
                (1, q('<', '>')),
                (1, q('!', '!')),
                (1, q('(', ')').prop_map(|s| format!("n{s}")).boxed()),
                (1, doubled('\'', '\'').prop_map(|s| format!("n{s}")).boxed()),
                (1, doubled('"', '"')),
            ]
        }
        "clickhouse" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('`')),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("# {b}\n")).boxed(),
            ),
            (1, nested_comment()),
            (1, tagged_body()),
        ],
        "databend" => vec![
            (1, backslash_string('\'')),
            (
                1,
                text_of(&format!("{BODY}'\"*/"), 10)
                    .prop_map(|b| format!("`{b}`"))
                    .boxed(),
            ),
            (1, dollar_body()),
        ],
        "spanner" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('`')),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("# {b}\n")).boxed(),
            ),
            (
                1,
                text_of(&format!("{BODY}\"`*/"), 10)
                    .prop_map(|b| format!("'''{b}'''"))
                    .boxed(),
            ),
            (
                1,
                text_of(&format!("{BODY}'`*/"), 10)
                    .prop_map(|b| format!("\"\"\"{b}\"\"\""))
                    .boxed(),
            ),
        ],
        "firebird" => {
            let q = |open: char, close: char| {
                text_of(&format!("{BODY}'\"`*/").replace(close, ""), 10)
                    .prop_map(move |b| format!("q'{open}{b}{close}'"))
                    .boxed()
            };
            vec![
                (1, q('[', ']')),
                (1, q('{', '}')),
                (1, q('!', '!')),
                (1, doubled('\'', '\'')),
                (1, doubled('"', '"')),
                (1, Just("rdb$database".to_string()).boxed()),
                // A backslash is a character like any other: this string ends at its quote.
                (1, Just(r"'C:\data\'".to_string()).boxed()),
            ]
        }
        "trino" | "presto" | "flightsql" | "gizmosql" => {
            vec![(1, doubled('\'', '\'')), (1, doubled('"', '"'))]
        }
        // Calcite's line comments (SDB-472): `//` as well as `--`, each ended by a carriage
        // return as well as by a line feed. Their bodies hold quotes and `;`.
        "dremio" => vec![
            (1, doubled('\'', '\'')),
            (1, doubled('"', '"')),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("// {b}\n")).boxed(),
            ),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("// {b}\r")).boxed(),
            ),
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("-- {b}\r")).boxed(),
            ),
            // A backslash is a character like any other: this string ends at its quote.
            (1, Just(r"'C:\data\'".to_string()).boxed()),
        ],
        "hive" | "spark" | "kyuubi" | "impala" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, doubled('`', '`')),
        ],
        "cassandra" => vec![
            (
                1,
                text_of(LINE, 10).prop_map(|b| format!("// {b}\n")).boxed(),
            ),
            (1, dollar_body()),
            (1, doubled('\'', '\'')),
            (1, doubled('"', '"')),
        ],
        "tdengine" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, doubled('`', '`')),
        ],
        "orientdb" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, orientdb_name()),
            // A record, and code that only a comment would hide elsewhere.
            (1, Just("#12:0".to_string()).boxed()),
            (1, Just("x -- y".to_string()).boxed()),
            // JSON content and a pattern: a `;` in their strings, braces in their code.
            (
                1,
                single_quoted()
                    .prop_map(|v| format!("{{\"k\": {v}, \"n\": [1, {{\"m\": 2}}]}}"))
                    .boxed(),
            ),
            (1, Just("{class: V, as: v}".to_string()).boxed()),
        ],
        "surrealdb" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, surrealdb_name('`', '`')),
            (1, surrealdb_name('⟨', '⟩')),
            // Its other line comments.
            (
                1,
                text_of(LINE, 12).prop_map(|b| format!("# {b}\n")).boxed(),
            ),
            (
                1,
                text_of(LINE, 12).prop_map(|b| format!("// {b}\n")).boxed(),
            ),
            // A regular expression where no value has ended, a `;` and quotes in it; and a
            // division after a value.
            (
                1,
                text_of(&format!("{BODY}'\"`"), 10)
                    // Never empty: `//` is a comment.
                    .prop_map(|b| format!("= /a{b}/"))
                    .boxed(),
            ),
            (1, Just("6 / 3".to_string()).boxed()),
            // A record and its edges, and an object: braces in its code.
            (1, Just("person:tobie->knows->person".to_string()).boxed()),
            (
                1,
                single_quoted()
                    .prop_map(|v| format!("{{ k: {v}, n: [1, {{ m: 2 }}] }}"))
                    .boxed(),
            ),
        ],
        // SQL++: a backslash escapes in both strings and in names, a name's backtick may also
        // be doubled, and `#` and `//` are code. An optimizer hint is a comment, and JSON
        // literals hold strings with a `;`.
        "couchbase" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, doubled('`', '`')),
            (1, couchbase_name()),
            (1, Just("x # y".to_string()).boxed()),
            (1, Just("x // y".to_string()).boxed()),
            (1, Just("/*+ INDEX(c ix) */".to_string()).boxed()),
            (
                1,
                single_quoted()
                    .prop_map(|v| format!("{{\"k\": {v}, \"n\": [1, {{\"m\": 2}}]}}"))
                    .boxed(),
            ),
        ],
        // AlaSQL's, as Harper runs it: a backslash escapes in both strings, names are in
        // backticks or brackets (neither holds its own closing sign nor `'`), `@[…]` is an array,
        // and `#` and `//` are code.
        "harper" => vec![
            (1, backslash_string('\'')),
            (1, backslash_string('"')),
            (1, harper_name('`', '`')),
            (1, harper_name('[', ']')),
            (1, Just("@[1, 2]".to_string()).boxed()),
            (1, Just("x # y".to_string()).boxed()),
            (1, Just("x // y".to_string()).boxed()),
        ],
        _ => Vec::new(),
    }
}

/// A SQL++ name in backticks, with `` \` `` and a doubled backtick inside.
fn couchbase_name() -> S {
    let plain: Vec<char> = format!("{BODY}'\"*/").chars().collect();
    let piece = prop_oneof![
        3 => prop::sample::select(plain).prop_map(String::from),
        1 => Just("\\`".to_string()),
        1 => Just("``".to_string()),
    ];
    prop::collection::vec(piece, 0..10)
        .prop_map(|p| format!("`{}`", p.concat()))
        .boxed()
}

/// A SurrealDB name between `open` and `close`, a backslash escaping `close` (and itself)
/// inside it.
fn surrealdb_name(open: char, close: char) -> S {
    let plain: Vec<char> = format!("{BODY}'\"*/").replace(close, "").chars().collect();
    let piece = prop_oneof![
        3 => prop::sample::select(plain).prop_map(String::from),
        1 => Just(format!("\\{close}")),
        1 => Just("\\\\".to_string()),
    ];
    prop::collection::vec(piece, 0..10)
        .prop_map(move |p| format!("{open}{}{close}", p.concat()))
        .boxed()
}

/// A Harper name between `open` and `close`: never its closing sign or `'` inside, nor a `--` or
/// `/*`, which the server would read as a comment.
fn harper_name(open: char, close: char) -> S {
    let plain: Vec<char> = format!("{BODY}\"")
        .replace([close, '\'', '-', '/', '*'], "")
        .chars()
        .collect();
    prop::collection::vec(prop::sample::select(plain), 1..10)
        .prop_map(move |c| format!("{open}{}{close}", c.into_iter().collect::<String>()))
        .boxed()
}

/// An OrientDB name in backticks, with `` \` `` inside: never a backslash right before its
/// closing backtick, which the server would read as part of the name when a later backtick
/// can end it.
fn orientdb_name() -> S {
    let plain: Vec<char> = format!("{BODY}'\"*/").chars().collect();
    let piece = prop_oneof![
        3 => prop::sample::select(plain).prop_map(String::from),
        1 => Just("\\`".to_string()),
    ];
    prop::collection::vec(piece, 0..10)
        .prop_map(|p| format!("`{}`", p.concat()))
        .boxed()
}

/// Line comments ended by a lone carriage return, for the dialects whose servers end them there
/// as well as at a line feed (SDB-551). Dremio's are in its own atoms; HSQLDB's comment runs to
/// the first carriage return after it, past line feeds, which these scripts do not model (its
/// own tests in `standard.rs` do).
fn carriage_return_comments(label: &str) -> Vec<(u32, S)> {
    let openers: &[&'static str] = match label {
        "postgres" | "duckdb" | "sqlserver" | "trino" | "presto" | "flightsql" | "gizmosql"
        | "h2" | "firebird" | "hive" | "spark" | "kyuubi" | "impala" | "couchbase" | "harper" => {
            &["--"]
        }
        "cassandra" => &["--", "//"],
        "spanner" => &["--", "#"],
        _ => &[],
    };
    openers
        .iter()
        .map(|&opener| {
            (
                1,
                text_of(LINE, 10)
                    .prop_map(move |b| format!("{opener} {b}\r"))
                    .boxed(),
            )
        })
        .collect()
}

fn atom(label: &str) -> S {
    let atoms: Vec<(u32, S)> = common_atoms(label)
        .into_iter()
        .chain(extra_atoms(label))
        .chain(carriage_return_comments(label))
        .collect();
    Union::new_weighted(atoms).boxed()
}

/// A statement of `first` followed by fewer than `max` of `atom`. It keeps the line break that
/// ends a `--` comment at its end, so a `;` written after it is not in the comment; the span
/// is the statement without it ([`expected`]).
fn statement_with(first: &'static str, atom: S, max: usize) -> S {
    prop::collection::vec(atom, 0..max)
        .prop_map(move |atoms| {
            let mut text = first.to_string();
            for a in atoms {
                text.push(' ');
                text.push_str(&a);
            }
            text
        })
        .boxed()
}

/// The span a generated statement is expected to have: without the white space at its end.
fn expected(text: &str) -> String {
    text.trim().to_string()
}

fn statement(label: &str) -> S {
    statement_with("select", atom(label), 9)
}

/// What ends a statement: a `;` with or without white space around it.
fn separator() -> BoxedStrategy<&'static str> {
    prop::sample::select(vec![";", ";\n", " ;\n\n", ";\r\n", "\n;\n", ";  "]).boxed()
}

/// A script of statements from `statement`, each ended by a separator, and the statements.
fn script_of(statement: S) -> BoxedStrategy<(Vec<String>, String)> {
    prop::collection::vec((statement, separator()), 1..6)
        .prop_map(|items| {
            let mut script = String::new();
            let mut spans = Vec::new();
            for (text, sep) in items {
                script.push_str(&text);
                script.push_str(sep);
                spans.push(expected(&text));
            }
            (spans, script)
        })
        .boxed()
}

fn texts<'a>(spans: &[StatementSpan], script: &'a str) -> Vec<&'a str> {
    spans.iter().map(|s| s.text(script)).collect()
}

/// The labels whose language is SQL or shaped like it: the round trip applies to them.
fn sql_labels() -> Vec<String> {
    every_dialect()
        .into_iter()
        .filter(|(_, d)| !d.reads_requests())
        .map(|(label, _)| label)
        .collect()
}

fn dialect_of(label: &str) -> Arc<dyn Dialect> {
    match label.strip_prefix("mysql[") {
        Some(mode) => mysql_mode(mode.trim_end_matches(']')),
        None => dialect(label),
    }
}

/// Labels and scripts built from each label's own pieces.
fn labelled_script() -> BoxedStrategy<(String, Vec<String>, String)> {
    let per_label: Vec<BoxedStrategy<(String, Vec<String>, String)>> = sql_labels()
        .into_iter()
        .map(|label| {
            let l = label.clone();
            script_of(statement(&label))
                .prop_map(move |(expected, mut script)| {
                    // HSQLDB ends a `--` comment at the first carriage return after it, past
                    // any line feed: a separator's would join statements (SDB-551).
                    if l == "hsqldb" {
                        script = script.replace('\r', "");
                    }
                    (l.clone(), expected, script)
                })
                .boxed()
        })
        .collect();
    Union::new(per_label).boxed()
}

/// Any text, weighted towards the pieces splitters care about.
fn soup() -> S {
    const PIECES: &[&str] = &[
        "'",
        "\"",
        "`",
        "[",
        "]",
        "--",
        "-- ",
        "#",
        "# ",
        "#!",
        "/*",
        "*/",
        "/*!",
        "/*!50001 ",
        "/*M!",
        "//",
        ";",
        ";;",
        "$",
        "$$",
        "$a$",
        "$1",
        "E'",
        "e'",
        "N'",
        "\\",
        "\\'",
        "\\\\",
        "\n",
        "\r\n",
        " ",
        "\t",
        "GO",
        "go 2",
        "\nGO\n",
        "DELIMITER $$\n",
        "delimiter ;;\n",
        "SET TERM ^ ;\n",
        "set term ;^\n",
        "^",
        "BEGIN",
        "begin atomic",
        "begin tran",
        "END",
        "CASE",
        "create function f() ",
        "create procedure p ",
        "create trigger tr ",
        "declare @x int",
        "merge",
        "\n/\n",
        "q'[",
        "q'{",
        "nq'<",
        "copy t from stdin;\n",
        "\\.\n",
        "\\restrict k\n",
        "\\set x\n",
        "'''",
        "\"\"\"",
        "{",
        "}",
        "(",
        ")",
        ":",
        "::",
        ":x",
        "@",
        "select",
        "begin batch",
        "apply batch",
        "é",
        "日本",
        "🦀",
        "\u{0}",
        "\u{feff}",
        "\u{a0}",
        "\u{b}",
        "\u{85}",
        "\u{2028}",
        "\u{3000}",
    ];
    let piece = prop_oneof![
        6 => prop::sample::select(PIECES).prop_map(str::to_string),
        2 => "[a-z]{1,6}",
        1 => any::<char>().prop_map(String::from),
    ];
    prop_oneof![
        8 => prop::collection::vec(piece, 0..48).prop_map(|p| p.concat()),
        1 => any::<String>(),
    ]
    .boxed()
}

// --------------------------------------------------------------------------- the properties

/// White space that `is_ascii_whitespace` does not know: a no-break space, a vertical tab, a
/// form feed's Unicode cousins, U+2028, U+3000.
const UNICODE_WHITE_SPACE: &[&str] = &["\u{a0}", "\u{b}", "\u{85}", "\u{2028}", "\u{3000}"];

/// Found by `any_text_splits_into_spans_that_lose_nothing` (SDB-434). A statement that held
/// only white space `is_ascii_whitespace` does not know (a no-break space pasted after the
/// last `;`) counted as code and was then trimmed with `str::trim`, which removed it: the span
/// ended before it started, and `StatementSpan::text` panicked on it. Every splitter now reads
/// white space by one rule, and a statement of white space alone is no statement.
#[test]
fn unicode_white_space_alone_is_no_statement() {
    let mut wrong = Vec::new();
    for (label, dialect) in every_dialect() {
        for space in UNICODE_WHITE_SPACE {
            for script in [space.to_string(), format!("{space}\n{space}")] {
                let spans = dialect.split_statements(&script);
                if !spans.is_empty() {
                    wrong.push(format!("{label}: {script:?} -> {spans:?}"));
                }
            }
            // `;` separates statements only in SQL and the languages shaped like it.
            if dialect.reads_requests() {
                continue;
            }
            for script in [format!(";{space};"), format!("{space};\n;{space}")] {
                let spans = dialect.split_statements(&script);
                if !spans.is_empty() {
                    wrong.push(format!("{label}: {script:?} -> {spans:?}"));
                }
            }
            for script in [
                format!("select 1;{space}"),
                format!("select 1;{space}\n"),
                format!("{space}select 1{space};{space}"),
            ] {
                let spans = dialect.split_statements(&script);
                if spans.iter().any(|s| s.start > s.end) || texts(&spans, &script) != ["select 1"] {
                    wrong.push(format!("{label}: {script:?} -> {spans:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Found by `any_text_splits_into_spans_that_lose_nothing`. A psql `\copy … from stdin;` line
/// is a meta-command, a statement of its own the session refuses. When the next thing in the
/// script is a `;`, `copy_data` still gives it the text after that `;` as its data, over the
/// statements the splitter reads there. The session asks for `copy_data` before it refuses a
/// meta-command, so it sends the `\copy` line to the server as a `COPY` (which refuses it) and
/// also runs that text as SQL. Fixed by SDB-437.
#[test]
fn a_psql_meta_command_has_no_copy_data() {
    let dialect = dialect("postgres");
    let script = "\\copy t from stdin;\n;\nselect 1";
    let spans = dialect.split_statements(script);
    assert_eq!(texts(&spans, script), ["\\copy t from stdin;", "select 1"]);
    assert_eq!(dialect.copy_data(script, &spans[0]), None);
}

/// Found by `any_text_splits_into_spans_that_lose_nothing`. The splitter reads a psql
/// meta-command line (`\echo it's`) as one statement of its own, which the session refuses,
/// and the SQL after it as SQL. `code_ranges` reads that line as SQL: its `'` opens a string
/// that hides the next statement's `:x` from the placeholder scanner (the statement is then
/// sent with `:x` in it), and a comment's text can become code. Same family as SDB-135; fixed
/// by SDB-436.
#[test]
fn postgres_code_ranges_read_meta_command_lines_as_the_splitter_does() {
    let dialect = dialect("postgres");
    let script = "\\echo it's\nselect :x";
    let spans = dialect.split_statements(script);
    assert_eq!(texts(&spans, script), ["\\echo it's", "select :x"]);
    let placeholder = script.find(":x").unwrap();
    assert!(
        dialect
            .code_ranges(script)
            .iter()
            .any(|r| r.contains(&placeholder)),
        "`:x` is code to the splitter but not to code_ranges"
    );
}

proptest! {
    #![proptest_config(config(512))]

    /// Any text: no panic, spans and code ranges in shape, nothing but comments, white space
    /// and separators left out, on every dialect.
    #[test]
    fn any_text_splits_into_spans_that_lose_nothing(script in soup()) {
        for (label, dialect) in every_dialect() {
            check_shape(&label, dialect.as_ref(), &script)?;
            if dialect.reads_requests() {
                continue;
            }
            let lost = left_out(&label, dialect.as_ref(), &script);
            prop_assert!(lost.is_none(), "{}: {:?} is left out of every statement", label, lost);
        }
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Statements built from each dialect's own quotes, escapes, comments and bodies, joined
    /// with `;`, split back into those statements.
    #[test]
    fn statements_of_each_dialect_split_back((label, expected, script) in labelled_script()) {
        let dialect = dialect_of(&label);
        check_shape(&label, dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected, "{}", label);
    }
}

// ------------------------------------------------------------- readers against the splitter

/// A disagreement one of the properties below has found, which a bug card will fix (ADR-065,
/// step 1). The property keeps running on every label; only a statement of the known shape is
/// let through, until the card lands and takes its entry out of [`KNOWN`].
struct Known {
    /// The labels it is found on.
    labels: &'static [&'static str],
    /// The property that finds it.
    property: &'static str,
    /// The bug card that fixes it.
    card: &'static str,
    /// Whether a statement that fails the property has the known shape.
    shape: fn(&dyn Dialect, &str, &StatementSpan) -> bool,
}

const KNOWN: &[Known] = &[
    // `a;@a'`: a `@` after a `;` on the same line is SQL in the script (a client command line
    // starts its line, ADR-078), but the statement on its own starts with it, a command line;
    // and in MySQL `a;DELIMITER $$` then a `@x` line reads a `DELIMITER` line, then a command
    // line, only on its own. A statement that starts in the middle of its line, with a command line in its
    // text on its own. Such a line is refused wherever it is read, never sent.
    Known {
        labels: &[
            "postgres",
            "mysql",
            "mariadb",
            "mysql[NO_BACKSLASH_ESCAPES]",
            "mysql[ANSI_QUOTES]",
            "mysql[ANSI,NO_BACKSLASH_ESCAPES]",
            "sqlite",
            "libsql",
            "sqlserver",
            "duckdb",
            "clickhouse",
            "trino",
            "presto",
            "oracle",
            "databend",
            "spanner",
            "flightsql",
            "dremio",
            "gizmosql",
            "h2",
            "hsqldb",
            "firebird",
            "hive",
            "spark",
            "kyuubi",
            "impala",
        ],
        property: "reads_alike_alone",
        card: "SDB-541",
        shape: |_, script, span| {
            let line_start = script[..span.start].rfind('\n').map_or(0, |p| p + 1);
            let mid_line = !script[line_start..span.start]
                .chars()
                .all(char::is_whitespace);
            let command_line = |line: &str| {
                let line = line.trim_start().as_bytes();
                line.first() == Some(&b'@') && line.get(1).is_some_and(u8::is_ascii_alphabetic)
            };
            mid_line && span.text(script).split('\n').any(command_line)
        },
    },
];

/// Whether `span` of `script` fails `property` on `label` in a way a bug card already knows.
fn known(
    label: &str,
    property: &str,
    dialect: &dyn Dialect,
    script: &str,
    span: &StatementSpan,
) -> bool {
    KNOWN.iter().chain(HARMLESS).any(|k| {
        k.property == property
            && k.labels.contains(&label)
            && !k.card.is_empty()
            && (k.shape)(dialect, script, span)
    })
}

/// Disagreements that stay, unlike [`KNOWN`]'s: each says why it is harmless, and its card is
/// the one that decided so.
const HARMLESS: &[Known] = &[
    // `DELIMITER $$\ncopy t from stdin;\n@E''#!`: under the custom delimiter the `@` line is
    // SQL of the statement, but on its own, where `;` ends statements, it is a client command
    // line (and a `DELIMITER` line there a line of its own). Harmless: a statement that holds
    // such a line on its own is refused (`refuse_statement`) and never sent.
    Known {
        labels: &[
            "mysql",
            "mariadb",
            "mysql[NO_BACKSLASH_ESCAPES]",
            "mysql[ANSI_QUOTES]",
            "mysql[ANSI,NO_BACKSLASH_ESCAPES]",
        ],
        property: "reads_alike_alone",
        card: "SDB-657",
        shape: |dialect, script, span| {
            let text = span.text(script);
            let alone = dialect.split_statements(text);
            let itself = alone.len() == 1 && alone[0].start == 0 && alone[0].end == text.len();
            !itself && dialect.refuse_statement(text).is_some()
        },
    },
    // `SET TERM ^ ;\nselect 1;\n@x 'a\n'^`: under `^` the `@` line is SQL of the statement,
    // but on its own, where `;` ends statements, it is a client command line (and a `SET TERM`
    // line there a line of its own). Harmless: a statement that holds such a line on its own is
    // refused (`refuse_statement`) and never sent.
    Known {
        labels: &["firebird"],
        property: "reads_alike_alone",
        card: "SDB-663",
        shape: |dialect, script, span| {
            let text = span.text(script);
            let alone = dialect.split_statements(text);
            let itself = alone.len() == 1 && alone[0].start == 0 && alone[0].end == text.len();
            !itself && dialect.refuse_statement(text).is_some()
        },
    },
];

/// Whether each byte of `script` is code for the dialect's `code_ranges`.
fn code_bytes(dialect: &dyn Dialect, script: &str) -> Vec<bool> {
    let mut code = vec![false; script.len()];
    for range in dialect.code_ranges(script) {
        code[range].fill(true);
    }
    code
}

/// Whether the dialect's block comments nest, as its own `code_ranges` reads them.
fn nests_comments(dialect: &dyn Dialect) -> bool {
    let probe = "/* /* */ x */";
    let x = probe.find('x').unwrap();
    !dialect.code_ranges(probe).iter().any(|r| r.contains(&x))
}

/// The first word of the statement `span` of `script`, read the splitter's way: after white
/// space and comments, the first run of letters, digits and `_` at a byte the dialect's code
/// ranges call code, lowercased. A string, a quoted name or any other character first gives an
/// empty word: no statement starts with a word hidden behind one. What is code is the
/// dialect's own reading (`code_ranges`, which the splitter agrees with: see
/// `a_statement_reads_alike_alone_and_in_its_script`); a region that is not code is a comment
/// only if it opens like one (`--`, `#`, `//`, `/*`), and ends where that comment ends.
fn first_word(dialect: &dyn Dialect, script: &str, span: &StatementSpan) -> String {
    let code = code_bytes(dialect, script);
    let nested = nests_comments(dialect);
    let mut i = span.start;
    while i < span.end {
        let rest = &script[i..span.end];
        let c = rest.chars().next().expect("inside the span");
        if code[i] {
            if c.is_whitespace() {
                i += c.len_utf8();
                continue;
            }
            return rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .to_lowercase();
        }
        if ["--", "#", "//"].iter().any(|o| rest.starts_with(o)) {
            i += rest.find('\n').map_or(rest.len(), |n| n + 1);
        } else if rest.starts_with("/*") {
            i += block_comment_len(rest, nested);
        } else {
            return String::new();
        }
    }
    String::new()
}

/// The length of the block comment `text` starts with, nested or not.
fn block_comment_len(text: &str, nested: bool) -> usize {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"/*") && (nested || depth == 0) {
            depth += 1;
            i += 2;
        } else if b[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

/// Every statement reads alike alone and in its script: the bytes `code_ranges` calls code
/// inside a statement are those it calls code in the statement's text on its own. The
/// splitter decides where statements end, and each is checked, logged and sent as its own text;
/// a quote, a comment or a client's line that `code_ranges` reads otherwise than the splitter
/// carries its reading across a statement's end (SDB-436: a `'` in a psql line hid the next
/// statement's `:x`), and then the two readings differ. What lies between statements is
/// checked by `left_out`.
fn reads_alike_alone(
    label: &str,
    dialect: &dyn Dialect,
    script: &str,
) -> Result<(), TestCaseError> {
    let in_script = dialect.code_ranges(script);
    for span in dialect.split_statements(script) {
        let text = span.text(script);
        let clipped: Vec<Range<usize>> = in_script
            .iter()
            .filter_map(|r| {
                let start = r.start.max(span.start);
                let end = r.end.min(span.end);
                (start < end).then(|| start - span.start..end - span.start)
            })
            .collect();
        let alone = dialect.code_ranges(text);
        if clipped != alone && known(label, "reads_alike_alone", dialect, script, &span) {
            continue;
        }
        prop_assert_eq!(
            &clipped,
            &alone,
            "{}: {:?} reads otherwise in {:?} than on its own",
            label,
            text,
            script
        );
    }
    Ok(())
}

/// Every statement `copy_data` gives data to starts with `COPY`, read the splitter's way: the
/// text after its `;` is taken out of the SQL only for a `COPY` (SDB-437, SDB-439).
fn copy_data_follows_copy(
    label: &str,
    dialect: &dyn Dialect,
    script: &str,
) -> Result<(), TestCaseError> {
    for span in dialect.split_statements(script) {
        if dialect.copy_data(script, &span).is_some() {
            let first = first_word(dialect, script, &span);
            if first != "copy" && known(label, "copy_data_follows_copy", dialect, script, &span) {
                continue;
            }
            prop_assert_eq!(
                first.as_str(),
                "copy",
                "{}: {:?} has COPY data in {:?}",
                label,
                span.text(script),
                script
            );
        }
    }
    Ok(())
}

/// The examples the properties started from: each disagreement fixed so far.
#[test]
fn readers_agree_on_the_disagreements_already_fixed() {
    let postgres = dialect("postgres");
    // SDB-436: a quote in a psql line.
    let script = "\\echo it's\nselect :x";
    assert!(reads_alike_alone("postgres", postgres.as_ref(), script).is_ok());
    // SDB-437 and SDB-439: no COPY data after `\copy`, nor after a word that only looks like
    // the first.
    for script in [
        "\\copy t from stdin;\n;\nselect 1",
        "$\u{85}a\u{b}copy t from stdin;\n'",
        "copy t from stdin;\n1\n\\.\nselect 1",
    ] {
        assert!(copy_data_follows_copy("postgres", postgres.as_ref(), script).is_ok());
    }
    let spans = postgres.split_statements("-- rows\n/* a /* b */ */ CoPy t from stdin;\n1\n");
    assert_eq!(
        first_word(
            postgres.as_ref(),
            "-- rows\n/* a /* b */ */ CoPy t from stdin;\n1\n",
            &spans[0]
        ),
        "copy"
    );
}

/// The examples of [`HARMLESS`]: each statement reads otherwise on its own, and is refused.
#[test]
fn harmless_disagreements_are_refused() {
    let firebird = dialect("firebird");
    let script = "SET TERM ^ ;\nselect 1;\n@x 'a\n'^";
    let span = &firebird.split_statements(script)[0];
    let in_script: Vec<Range<usize>> = firebird
        .code_ranges(script)
        .into_iter()
        .filter(|r| r.start >= span.start && r.end <= span.end)
        .map(|r| r.start - span.start..r.end - span.start)
        .collect();
    assert_ne!(in_script, firebird.code_ranges(span.text(script)));
    assert!(known(
        "firebird",
        "reads_alike_alone",
        firebird.as_ref(),
        script,
        span
    ));
    assert!(reads_alike_alone("firebird", firebird.as_ref(), script).is_ok());
}

proptest! {
    #![proptest_config(config(512))]

    /// Any text, on every SQL dialect: what `code_ranges` calls code in a statement is what it
    /// calls code in that statement on its own, and COPY data follows only a `COPY` (ADR-065,
    /// step 1).
    #[test]
    fn readers_agree_with_the_splitter(script in soup()) {
        for (label, dialect) in every_dialect() {
            if dialect.reads_requests() {
                continue;
            }
            reads_alike_alone(&label, dialect.as_ref(), &script)?;
            copy_data_follows_copy(&label, dialect.as_ref(), &script)?;
        }
    }
}

// ----------------------------------------------------------------------------- PostgreSQL

/// A piece of a PostgreSQL script: a statement, a `COPY … FROM STDIN` with its data, or a psql
/// meta-command on a line of its own.
#[derive(Debug, Clone)]
enum PgPiece {
    Statement(String, &'static str),
    Copy(String),
    Meta(String),
}

fn pg_inner(label: &'static str) -> S {
    statement_with("select", atom(label), 6)
}

/// A `CREATE FUNCTION | PROCEDURE … BEGIN ATOMIC … END` (SDB-114): `;` inside its body.
fn pg_routine() -> S {
    let case = single_quoted().prop_map(|s| format!("case when x then {s} else 'b' end"));
    let inner =
        prop_oneof![3 => pg_inner("postgres"), 1 => case.prop_map(|c| format!("select {c}"))];
    (
        prop::sample::select(vec![
            "create function f() returns int language sql",
            "CREATE OR REPLACE FUNCTION f(a int) RETURNS int LANGUAGE sql",
            "create procedure p() language sql",
            "create or replace procedure p()",
        ]),
        prop::collection::vec(inner, 1..4),
    )
        .prop_map(|(head, inner)| format!("{head} begin atomic {}; end", inner.join("; ")))
        .boxed()
}

fn pg_piece() -> BoxedStrategy<PgPiece> {
    let data_line = text_of(&format!("{BODY}'\"`*/\\").replace('\n', ""), 16)
        .prop_filter("a data line is not the terminator", |l| l != "\\.");
    prop_oneof![
        6 => (pg_inner("postgres"), separator()).prop_map(|(s, sep)| PgPiece::Statement(s, sep)),
        2 => (pg_routine(), separator()).prop_map(|(s, sep)| PgPiece::Statement(s, sep)),
        1 => (prop::sample::select(vec!["begin", "end", "begin work", "END WORK", "commit"]), separator())
            .prop_map(|(s, sep)| PgPiece::Statement(s.to_string(), sep)),
        1 => prop::collection::vec(data_line, 0..4).prop_map(|lines| {
            PgPiece::Copy(lines.into_iter().map(|l| l + "\n").collect())
        }),
        1 => prop::sample::select(vec![
            "\\set x 1",
            "\\connect other",
            "\\restrict abc",
            "\\unrestrict abc",
            "\\copy t from stdin;",
        ])
            .prop_map(|m| PgPiece::Meta(m.to_string())),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// PostgreSQL scripts with `BEGIN ATOMIC` routines, transaction words, `COPY` data and
    /// psql meta-commands split back into their statements, the data given apart.
    #[test]
    fn postgres_scripts_split_back(pieces in prop::collection::vec(pg_piece(), 1..7)) {
        let mut script = String::new();
        let mut expected: Vec<String> = Vec::new();
        let mut data: Vec<String> = Vec::new();
        for piece in pieces {
            match piece {
                PgPiece::Statement(text, sep) => {
                    script.push_str(&text);
                    script.push_str(sep);
                    expected.push(self::expected(&text));
                }
                PgPiece::Copy(rows) => {
                    expected.push("copy t from stdin".into());
                    script.push_str("copy t from stdin;\n");
                    script.push_str(&rows);
                    script.push_str("\\.\n");
                    data.push(rows);
                }
                PgPiece::Meta(line) => {
                    script.push('\n');
                    script.push_str(&line);
                    script.push('\n');
                    if !line.contains("restrict") {
                        expected.push(line);
                    }
                }
            }
        }
        let dialect = dialect("postgres");
        check_shape("postgres", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
        let given: Vec<&str> = spans
            .iter()
            .filter_map(|s| dialect.copy_data(&script, s))
            .map(|r| &script[r])
            .collect();
        prop_assert_eq!(given, data);
        prop_assert!(left_out("postgres", dialect.as_ref(), &script).is_none());
    }
}

// ------------------------------------------------------------------------------------ MySQL

/// A piece of a MySQL script: a statement, one written only as executable comments (as
/// `mysqldump` writes views and triggers, SDB-113), or a routine under `DELIMITER`.
#[derive(Debug, Clone)]
enum MysqlPiece {
    Statement(String, &'static str),
    Executable(String, &'static str),
    Routine(String, &'static str),
}

fn mysql_piece() -> BoxedStrategy<MysqlPiece> {
    let executable = (
        prop::sample::select(vec!["/*!40101 ", "/*!50001 ", "/*M!100616 ", "/*!"]),
        statement_with("set", plain_atom(), 4),
    )
        .prop_map(|(open, body)| format!("{open}{body} */"));
    let routine = prop::collection::vec(statement_with("select", atom("mysql"), 5), 1..4)
        .prop_map(|inner| format!("create procedure p() begin {}; end", inner.join("; ")));
    prop_oneof![
        5 => (statement("mysql"), separator()).prop_map(|(s, sep)| MysqlPiece::Statement(s, sep)),
        2 => (executable, separator()).prop_map(|(s, sep)| MysqlPiece::Executable(s, sep)),
        2 => (routine, prop::sample::select(vec!["$$", "//", ";;"]))
            .prop_map(|(s, d)| MysqlPiece::Routine(s, d)),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// MySQL scripts as dumps and the `mysql` client write them split back into their
    /// statements: executable comments alone are statements, `DELIMITER` lines are not.
    #[test]
    fn mysql_scripts_split_back(pieces in prop::collection::vec(mysql_piece(), 1..7)) {
        let mut script = String::new();
        let mut expected = Vec::new();
        for piece in pieces {
            match piece {
                MysqlPiece::Statement(text, sep) | MysqlPiece::Executable(text, sep) => {
                    script.push_str(&text);
                    script.push_str(sep);
                    expected.push(self::expected(&text));
                }
                MysqlPiece::Routine(text, delimiter) => {
                    script.push_str(&format!("\nDELIMITER {delimiter}\n{text}{delimiter}\nDELIMITER ;\n"));
                    expected.push(self::expected(&text));
                }
            }
        }
        for label in ["mysql", "mariadb"] {
            let dialect = dialect(label);
            check_shape(label, dialect.as_ref(), &script)?;
            let spans = dialect.split_statements(&script);
            prop_assert_eq!(texts(&spans, &script), expected.clone(), "{}", label);
        }
    }
}

// ------------------------------------------------------------------------------- SQL Server

/// A batch of a T-SQL script, between `GO` lines.
#[derive(Debug, Clone)]
enum Batch {
    /// Statements ended by `;`, some of them blocks, `BEGIN TRAN` or `MERGE`.
    Statements(Vec<(String, &'static str)>),
    /// A `DECLARE` or a `CREATE PROCEDURE` and the rest of the batch: one span (SDB-112).
    RestOfBatch(String),
}

fn tsql_statement() -> S {
    let inner = || statement_with("select", atom("sqlserver"), 5);
    prop_oneof![
        5 => inner(),
        2 => prop::collection::vec(inner(), 1..3)
            .prop_map(|s| format!("if x = 1 begin {}; end", s.join("; "))),
        1 => prop::sample::select(vec!["begin tran", "BEGIN TRANSACTION", "commit", "begin distributed transaction"])
            .prop_map(str::to_string),
        1 => inner().prop_map(|s| format!("merge t using s on t.id = s.id when matched then delete {}", &s[6..])),
    ]
    .boxed()
}

fn batch() -> BoxedStrategy<Batch> {
    let inner = || statement_with("select", atom("sqlserver"), 5);
    prop_oneof![
        3 => prop::collection::vec((tsql_statement(), separator()), 1..4).prop_map(Batch::Statements),
        1 => (prop::sample::select(vec!["declare @x int = 1", "DECLARE @t TABLE (a int)", "create procedure p as select 1", "CREATE OR ALTER VIEW v AS select 1"]),
              prop::collection::vec(inner(), 0..3))
            .prop_map(|(head, rest)| {
                let mut text = head.to_string();
                for s in rest {
                    text.push_str("; ");
                    text.push_str(&s);
                }
                Batch::RestOfBatch(text)
            }),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// T-SQL scripts split back: `BEGIN … END` blocks whole, `BEGIN TRAN` alone, `MERGE` with its
    /// `;`, a `DECLARE` or a procedure with the rest of its batch, `GO` lines between batches.
    #[test]
    fn sqlserver_scripts_split_back(
        batches in prop::collection::vec(batch(), 1..5),
        go in prop::sample::select(vec!["\nGO\n", "\ngo\n", "\n  GO 2\n", "\nGO -- next\n", "\r\nGO\r\n"]),
    ) {
        let mut script = String::new();
        let mut expected = Vec::new();
        for (n, batch) in batches.into_iter().enumerate() {
            if n > 0 {
                script.push_str(go);
            }
            match batch {
                Batch::Statements(statements) => {
                    for (text, sep) in statements {
                        script.push_str(&text);
                        script.push_str(sep);
                        // MERGE keeps its `;`, and what is between them.
                        let kept = match (text.starts_with("merge"), sep.find(';')) {
                            (true, Some(at)) => &sep[..=at],
                            _ => "",
                        };
                        expected.push(self::expected(&format!("{text}{kept}")));
                    }
                }
                Batch::RestOfBatch(text) => {
                    script.push_str(&text);
                    expected.push(self::expected(&text));
                }
            }
        }
        let dialect = dialect("sqlserver");
        check_shape("sqlserver", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
        prop_assert!(left_out("sqlserver", dialect.as_ref(), &script).is_none());
    }
}

// ----------------------------------------------------------------------------------- SQLite

fn sqlite_statement() -> S {
    let inner = || statement_with("select", atom("sqlite"), 5);
    let trigger = (
        prop::sample::select(vec![
            "create trigger tr after insert on t",
            "CREATE TEMP TRIGGER tr BEFORE DELETE ON t",
            "create temporary trigger tr after update on t for each row",
        ]),
        prop::collection::vec(
            prop_oneof![
                3 => inner(),
                1 => single_quoted().prop_map(|s| format!("update u set x = case when 1 then {s} end")),
            ],
            1..4,
        ),
    )
        .prop_map(|(head, body)| format!("{head} begin {}; end", body.join("; ")));
    prop_oneof![
        4 => inner(),
        2 => trigger,
        1 => prop::sample::select(vec!["begin transaction", "end", "BEGIN", "commit"]).prop_map(str::to_string),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// SQLite scripts with triggers (`;` inside `BEGIN … END`, `CASE … END` inside them) and
    /// transaction words split back into their statements.
    #[test]
    fn sqlite_scripts_split_back((expected, script) in script_of(sqlite_statement())) {
        for label in ["sqlite", "libsql"] {
            let dialect = dialect(label);
            check_shape(label, dialect.as_ref(), &script)?;
            let spans = dialect.split_statements(&script);
            prop_assert_eq!(texts(&spans, &script), expected.clone(), "{}", label);
        }
    }
}

// ----------------------------------------------------------------------------------- Oracle

/// A piece of an Oracle script: plain SQL ended by `;` or a `/` line, or a PL/SQL unit, which
/// keeps its `;` and ends only at a `/` line.
#[derive(Debug, Clone)]
enum OraclePiece {
    Sql(String, &'static str),
    Unit(String),
}

fn oracle_piece() -> BoxedStrategy<OraclePiece> {
    let inner = || statement_with("select", atom("oracle"), 5);
    let unit = (
        prop::sample::select(vec![
            "begin",
            "declare v number; begin",
            "create or replace procedure p as begin",
            "CREATE FUNCTION f RETURN number AS BEGIN",
        ]),
        prop::collection::vec(inner(), 1..3),
    )
        .prop_map(|(head, body)| format!("{head} {}; end;", body.join("; ")));
    prop_oneof![
        4 => (inner(), prop::sample::select(vec![";", ";\n", "\n/\n", "\n  /  \n"]))
            .prop_map(|(s, sep)| OraclePiece::Sql(s, sep)),
        2 => unit.prop_map(OraclePiece::Unit),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// Oracle scripts split back: plain SQL at `;` or `/` lines, PL/SQL units whole up to their
    /// `/` line.
    #[test]
    fn oracle_scripts_split_back(pieces in prop::collection::vec(oracle_piece(), 1..6)) {
        let mut script = String::new();
        let mut expected = Vec::new();
        for piece in pieces {
            match piece {
                OraclePiece::Sql(text, sep) => {
                    script.push_str(&text);
                    script.push_str(sep);
                    expected.push(self::expected(&text));
                }
                OraclePiece::Unit(text) => {
                    script.push_str(&text);
                    script.push_str("\n/\n");
                    expected.push(self::expected(&text));
                }
            }
        }
        let dialect = dialect("oracle");
        check_shape("oracle", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
        prop_assert!(left_out("oracle", dialect.as_ref(), &script).is_none());
    }
}

// ------------------------------------------------------------------------------------- CQL

fn cql_statement() -> S {
    let inner = || statement_with("select", atom("cassandra"), 5);
    prop_oneof![
        3 => inner(),
        1 => prop::collection::vec(inner().prop_map(|s| format!("insert into t {}", &s[6..])), 1..4)
            .prop_map(|s| format!("begin batch {}; apply batch", s.join("; "))),
        1 => prop::collection::vec(inner(), 1..3)
            .prop_map(|s| format!("BEGIN UNLOGGED BATCH {}; APPLY BATCH", s.join("; "))),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// CQL scripts with batches split back: a batch is one statement.
    #[test]
    fn cql_scripts_split_back((expected, script) in script_of(cql_statement())) {
        let dialect = dialect("cassandra");
        check_shape("cassandra", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
    }
}

// -------------------------------------------------------------------------------- OrientDB

fn orientdb_statement() -> S {
    let inner = || statement_with("select", atom("orientdb"), 5);
    let block = |head: &'static str| {
        prop::collection::vec(inner(), 1..4)
            .prop_map(move |s| format!("{head} {{ {}; }}", s.join("; ")))
    };
    prop_oneof![
        3 => inner(),
        1 => block("if (x = 1)"),
        1 => block("foreach ($i in [1, 2])"),
        1 => block("while ($i < 3)").prop_map(|b| format!("if (true) {{ {b}; select 1 }}")),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// OrientDB scripts with blocks split back: a block, with the `;` inside it, is one
    /// statement, as the server runs it in one request.
    #[test]
    fn orientdb_scripts_split_back((expected, script) in script_of(orientdb_statement())) {
        let dialect = dialect("orientdb");
        check_shape("orientdb", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
        prop_assert!(left_out("orientdb", dialect.as_ref(), &script).is_none());
    }
}

// ------------------------------------------------------------------------------- SurrealDB

fn surrealdb_statement() -> S {
    let inner = || statement_with("select", atom("surrealdb"), 5);
    let block = |head: &'static str| {
        prop::collection::vec(inner(), 1..4)
            .prop_map(move |s| format!("{head} {{ {}; }}", s.join("; ")))
    };
    let transaction = |begin: &'static str, end: &'static str| {
        prop::collection::vec(inner(), 1..4)
            .prop_map(move |s| format!("{begin}; {}; {end}", s.join(";\n")))
    };
    prop_oneof![
        3 => inner(),
        1 => block("if $x"),
        1 => block("for $i in [1, 2]"),
        1 => transaction("begin", "commit"),
        1 => transaction("BEGIN TRANSACTION", "CANCEL TRANSACTION"),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(config(256))]

    /// SurrealDB scripts with blocks and transactions split back: a block, and a whole
    /// transaction, with the `;` inside them, is one statement, as the server runs it in one
    /// request.
    #[test]
    fn surrealdb_scripts_split_back((expected, script) in script_of(surrealdb_statement())) {
        let dialect = dialect("surrealdb");
        check_shape("surrealdb", dialect.as_ref(), &script)?;
        let spans = dialect.split_statements(&script);
        prop_assert_eq!(texts(&spans, &script), expected);
        prop_assert!(left_out("surrealdb", dialect.as_ref(), &script).is_none());
    }
}
