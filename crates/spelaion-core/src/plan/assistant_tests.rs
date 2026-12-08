//! The text of a plan made for pasting into an assistant: every engine's real fixtures
//! (tests/fixtures/plans), estimated and measured, with and without literals, and its bound.
use super::assistant::{plan_text_without_literals, statement_without_literals};
use super::*;

const ENGINES: [&str; 4] = ["postgres", "mysql", "mariadb", "sqlserver"];

fn dir(engine: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/plans")
        .join(engine)
}

/// The statement the fixture explained: its file without the `SET`s and the `EXPLAIN` before it.
fn statement(engine: &str, name: &str) -> String {
    let sql = std::fs::read_to_string(dir(engine).join(format!("{name}.sql"))).unwrap();
    let lines: Vec<&str> = sql.lines().collect();
    let start = lines
        .iter()
        .rposition(|line| {
            let upper = line.trim_start().to_ascii_uppercase();
            upper.starts_with("EXPLAIN") || upper.starts_with("ANALYZE FORMAT")
        })
        .map_or(0, |i| i + 1);
    lines[start..]
        .join("\n")
        .trim()
        .trim_end_matches(';')
        .to_owned()
}

/// Every plan fixture of every engine, with the statement it explained.
fn fixtures() -> Vec<(String, String, PlanDocument)> {
    let mut out = Vec::new();
    for engine in ENGINES {
        let mut paths: Vec<_> = std::fs::read_dir(dir(engine))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("json" | "txt" | "sqlplan")
                ) && p.file_stem().and_then(|s| s.to_str()) != Some("provenance")
            })
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let sql = statement(engine, &name);
            let dialect = spelaion_dialect::for_engine(engine).unwrap();
            let doc = read_plan(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .with_statement(dialect.as_ref(), &sql);
            out.push((format!("{engine}/{name}"), sql, doc));
        }
    }
    assert!(out.len() >= 25, "{} fixtures", out.len());
    out
}

/// The contents of every `'â€¦'` in `text` (doubled quotes are one quote).
fn quoted(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    value.push('\'');
                } else {
                    break;
                }
            } else {
                value.push(c);
            }
        }
        out.push(value);
    }
    out
}

/// A number written as a literal: a digit that does not continue a name (`o2`, `t1`) or a
/// parameter (`$1`, `?1`).
fn has_number(text: &str) -> bool {
    let mut previous: Option<char> = None;
    for c in text.chars() {
        if c.is_ascii_digit()
            && !previous.is_some_and(|p| p.is_alphanumeric() || matches!(p, '_' | '$' | '?'))
        {
            return true;
        }
        previous = Some(c);
    }
    false
}

/// Whether `word` is in `text` as a whole word, not a part of a longer name.
fn contains_word(text: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let name = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(name)
            && !text[at + word.len()..].chars().next().is_some_and(name)
    })
}

/// The lines of the text that hold the statement or text the engine wrote: what literals reach.
fn literal_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_statement = false;
    for line in text.lines() {
        if line == "```sql" {
            in_statement = true;
            continue;
        }
        if in_statement && line == "```" {
            in_statement = false;
            continue;
        }
        let trimmed = line.trim_start();
        if in_statement
            || [
                "filter:",
                "index condition:",
                "hash condition:",
                "detail:",
                "sort method:",
            ]
            .iter()
            .any(|label| trimmed.starts_with(label))
        {
            out.push(line);
        }
    }
    out
}

#[test]
fn every_fixture_without_literals_holds_no_literal_of_the_statement_or_of_a_condition() {
    for (name, sql, doc) in fixtures() {
        let copy = doc.assistant_text(false);
        let text = &copy.text;
        assert!(copy.literals_replaced, "{name}");
        assert_eq!(copy.bytes as usize, text.len(), "{name}");
        assert!(text.len() <= MAX_ASSISTANT_TEXT, "{name}");
        assert!(
            text.contains("```sql\n"),
            "{name}: the statement is in the text\n{text}"
        );
        let lines = literal_lines(text).join("\n");
        // The literals the statement was written with.
        for literal in quoted(&sql) {
            assert!(
                !text.contains(&format!("'{literal}'")),
                "{name}: '{literal}' in\n{text}"
            );
            assert!(
                !contains_word(&lines, literal.trim()),
                "{name}: {literal} in\n{text}"
            );
        }
        // The literals the engine wrote in each step's conditions and its own text.
        for node in &doc.nodes {
            for field in [
                &node.filter,
                &node.index_condition,
                &node.hash_condition,
                &node.detail,
            ]
            .into_iter()
            .flatten()
            {
                for literal in quoted(field) {
                    assert!(
                        !text.contains(&format!("'{literal}'")),
                        "{name}: '{literal}' in\n{text}"
                    );
                    assert!(
                        !contains_word(&lines, literal.trim()),
                        "{name}: {literal}\n{text}"
                    );
                }
            }
        }
        // No literal of any kind is left where literals are written.
        for line in literal_lines(text) {
            assert!(!line.contains('\''), "{name}: a quote in {line:?}");
            assert!(!has_number(line), "{name}: a number in {line:?}");
        }
        // The steps and their measurements are all there: the fixtures fit the bound.
        assert_eq!(copy.steps_left_out, 0, "{name}");
        assert_eq!(copy.steps, doc.nodes.len() as u32, "{name}");
        for node in &doc.nodes {
            assert!(
                text.contains(&format!("#{} ", node.id + 1)),
                "{name}: step {}",
                node.id + 1
            );
        }
        let measured_steps = text
            .lines()
            .filter(|line| line.trim_start().starts_with('#') && line.contains("actual rows"))
            .count();
        if doc.summary.analyzed {
            assert!(
                text.lines().next().unwrap().contains("measured"),
                "{name}\n{text}"
            );
            assert_eq!(
                measured_steps,
                doc.nodes
                    .iter()
                    .filter(|n| n.metrics.actual_rows.is_some())
                    .count(),
                "{name}\n{text}"
            );
        } else {
            assert!(
                text.lines().next().unwrap().contains("estimated"),
                "{name}\n{text}"
            );
            assert_eq!(measured_steps, 0, "{name}\n{text}");
        }
        for node in doc.nodes.iter().filter(|n| !n.findings.is_empty()) {
            assert!(
                text.contains(&node.findings[0].explanation),
                "{name}: finding of step {}\n{text}",
                node.id + 1
            );
        }
    }
}

#[test]
fn every_fixture_with_literals_kept_holds_the_statement_and_conditions_as_written() {
    for (name, sql, doc) in fixtures() {
        let copy = doc.assistant_text(true);
        let text = &copy.text;
        assert!(!copy.literals_replaced, "{name}");
        assert_eq!(copy.conditions_left_out, 0, "{name}");
        assert!(
            text.contains(&sql),
            "{name}: the statement as written\n{text}"
        );
        for node in &doc.nodes {
            for field in [&node.filter, &node.index_condition, &node.hash_condition]
                .into_iter()
                .flatten()
            {
                assert!(text.contains(field.as_str()), "{name}: {field}\n{text}");
            }
        }
    }
}

#[test]
fn a_saved_plan_has_no_statement_and_says_so() {
    let doc = parse_plan(
        include_str!("../../tests/fixtures/plans/postgres/join.json"),
        "join.json",
    )
    .unwrap();
    for keep in [true, false] {
        let text = doc.assistant_text(keep).text;
        assert!(!text.contains("```sql"), "{text}");
        assert!(
            text.contains("The statement is not in a saved plan"),
            "{text}"
        );
        // The file's name is the person's, not the plan's.
        assert!(!text.contains("join.json"), "{text}");
    }
}

#[test]
fn a_plan_too_large_for_the_bound_is_cut_at_whole_steps_and_says_how_many_were_left_out() {
    let dialect = spelaion_dialect::for_engine("postgres").unwrap();
    let doc = parse_plan(
        include_str!("../../tests/fixtures/plans/postgres/cte.json"),
        "cte.json",
    )
    .unwrap()
    .with_statement(dialect.as_ref(), "SELECT 1");
    let whole = doc.assistant_text_within(false, MAX_ASSISTANT_TEXT);
    assert_eq!(whole.steps_left_out, 0);
    let total = doc.nodes.len();
    assert!(total >= 4, "{total}");
    // A bound that leaves room for the overview and a few steps only.
    let head = whole.text.find("\n#1 ").unwrap();
    let limit = head + (whole.text.len() - head) / 2;
    let cut = doc.assistant_text_within(false, limit);
    assert!(cut.text.len() <= limit, "{} > {limit}", cut.text.len());
    assert_eq!(cut.bytes as usize, cut.text.len());
    assert!(cut.steps_left_out > 0 && (cut.steps_left_out as usize) < total);
    assert_eq!((cut.steps + cut.steps_left_out) as usize, total);
    let line = format!(
        "{} of the plan's {total} steps were left out",
        cut.steps_left_out
    );
    assert!(cut.text.contains(&line), "{}", cut.text);
    // Whole steps, in tree order: the first ones are there, with their metrics, the rest not.
    for node in &doc.nodes[..cut.steps as usize] {
        assert!(cut.text.contains(&format!("#{} ", node.id + 1)));
    }
    for node in &doc.nodes[cut.steps as usize..] {
        assert!(!cut.text.contains(&format!("#{} ", node.id + 1)));
    }
    // A bound smaller than the overview still gives a text within it.
    let tiny = doc.assistant_text_within(false, 300);
    assert!(tiny.text.len() <= 300, "{}", tiny.text);
    assert_eq!(tiny.steps_left_out as usize, total - tiny.steps as usize);
}

#[test]
fn a_statement_longer_than_half_the_bound_is_left_out_and_said() {
    let dialect = spelaion_dialect::for_engine("postgres").unwrap();
    let long = format!("SELECT {} FROM t", vec!["a"; 20_000].join(", "));
    let doc = parse_plan(
        include_str!("../../tests/fixtures/plans/postgres/simple.json"),
        "simple.json",
    )
    .unwrap()
    .with_statement(dialect.as_ref(), &long);
    for keep in [true, false] {
        let copy = doc.assistant_text(keep);
        assert!(copy.text.len() <= MAX_ASSISTANT_TEXT);
        assert!(!copy.text.contains("```sql"));
        assert!(
            copy.text.contains("The statement is left out"),
            "{}",
            copy.text
        );
        assert_eq!(copy.steps_left_out, 0);
    }
}

#[test]
fn a_condition_whose_literals_cannot_be_told_apart_is_left_out_and_said() {
    // A backslash in a string: whether it escapes the quote depends on settings the plan does
    // not carry, so where the string ends cannot be told.
    let raw = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "t", "Total Cost": 1.0,
        "Plan Rows": 1, "Filter": "((note = 'a\\') OR (secret_word = 'b'))",
        "Index Cond": "(id = 7)"}}]"#;
    let dialect = spelaion_dialect::for_engine("postgres").unwrap();
    let doc = parse_plan(raw, "x.json")
        .unwrap()
        .with_statement(dialect.as_ref(), "SELECT * FROM t WHERE note = 'x'");
    let replaced = doc.assistant_text(false);
    assert_eq!(replaced.conditions_left_out, 1);
    assert!(!replaced.text.contains("secret_word"), "{}", replaced.text);
    assert!(
        replaced.text.contains("filter: left out"),
        "{}",
        replaced.text
    );
    assert!(
        replaced.text.contains("1 condition was left out"),
        "{}",
        replaced.text
    );
    assert!(
        replaced.text.contains("index condition: (id = ?)"),
        "{}",
        replaced.text
    );
    let kept = doc.assistant_text(true);
    assert_eq!(kept.conditions_left_out, 0);
    assert!(kept.text.contains("secret_word"));
    // A comment in a condition: engines never write one, so the text is not what it seems.
    for text in [
        "(a = 1) /* 'x' */ AND secret",
        "(a = 1) -- secret",
        "$$secret$$",
        "(a = 'unterminated",
        "(a = \"unterminated",
    ] {
        assert_eq!(plan_text_without_literals("postgres", text), None, "{text}");
    }
}

#[test]
fn older_duckdb_text_with_unquoted_values_is_left_out() {
    // DuckDB before 1.1 wrote each operator's details as one text, its filters' values unquoted.
    let doc = parse_plan(
        r#"{"latency": 0.005, "children": [
          {"operator_type": "PROJECTION", "operator_timing": 0.001, "operator_cardinality": 3, "extra_info": {"Projections": ["a"]}, "children": [
            {"operator_name": "SEQ_SCAN ", "operator_timing": 0.002, "operator_cardinality": 3, "extra_info": "t\n\nFilters: name=Ana AND name IS NOT NULL\nEC: 3", "children": []}
          ]}
        ]}"#,
        "old",
    )
    .unwrap();
    let replaced = doc.assistant_text(false);
    assert!(!replaced.text.contains("Ana"), "{}", replaced.text);
    assert!(
        replaced.text.contains("detail: left out"),
        "{}",
        replaced.text
    );
    assert_eq!(replaced.conditions_left_out, 2);
    assert!(doc.assistant_text(true).text.contains("name=Ana"));
}

#[test]
fn plan_text_replaces_each_engines_literals() {
    let cases = [
        (
            "postgres",
            "((status)::text = 'paid'::text)",
            "((status)::text = ?::text)",
        ),
        ("postgres", "(o.amount > 900.50)", "(o.amount > ?)"),
        ("postgres", "(x = -1e-5)", "(x = -?)"),
        ("postgres", "(id = $1)", "(id = $1)"),
        ("postgres", "(\"Odd Name\" = 'it''s')", "(\"Odd Name\" = ?)"),
        ("postgres", "(t2.id = 'a')", "(t2.id = ?)"),
        (
            "mysql",
            "(`db`.`o`.`status` = 'paid')",
            "(`db`.`o`.`status` = ?)",
        ),
        ("mysql", "(o.note = \"secret\")", "(o.note = ?)"),
        (
            "mysql",
            "Select #2 (subquery in condition; run only once)",
            "Select #? (subquery in condition; run only once)",
        ),
        ("mysql", "(o.id = 0x1F)", "(o.id = ?)"),
        ("mariadb", "o.created >= '2026-10-01'", "o.created >= ?"),
        (
            "sqlserver",
            "[db].[dbo].[t].[status] as [o].[status]=N'paid'",
            "[db].[dbo].[t].[status] as [o].[status]=N?",
        ),
        ("sqlserver", "[o].[amount]>(900.)", "[o].[amount]>(?)"),
        ("sqlserver", "[o].[amount]>$12.50", "[o].[amount]>?"),
        (
            "sqlserver",
            "CONVERT_IMPLICIT(int,[@1],0)",
            "CONVERT_IMPLICIT(int,[@1],?)",
        ),
        (
            "sqlite",
            "SEARCH o USING INDEX idx (status=?)",
            "SEARCH o USING INDEX idx (status=?)",
        ),
        ("duckdb", "total>100.0", "total>?"),
        ("duckdb", "status='paid'", "status=?"),
        ("clickhouse", "(day in [19754, +Inf))", "(day in [?, +Inf))"),
        ("clickhouse", "equals(status, 'paid')", "equals(status, ?)"),
    ];
    for (engine, text, expected) in cases {
        assert_eq!(
            plan_text_without_literals(engine, text).as_deref(),
            Some(expected),
            "{engine}: {text}"
        );
    }
    // An engine the core does not know: nothing it wrote is kept.
    assert_eq!(plan_text_without_literals("oracle", "(a = 1)"), None);
}

#[test]
fn statement_literals_are_replaced_in_each_dialects_quirks() {
    // Strings, prefixed strings, numbers and quoted names.
    let cases = [
        (
            "postgres",
            "SELECT * FROM t WHERE a = 'secret' AND b > 42",
            "SELECT * FROM t WHERE a = ? AND b > ?",
        ),
        (
            "postgres",
            "SELECT E'it\\'s secret', U&'secret', B'0101', X'1F', 1.5e10, .5, 'a''b'",
            "SELECT E?, U&?, B?, X?, ?, ?, ?",
        ),
        (
            "postgres",
            "SELECT $$secret$$, $tag$secret$tag$, $1, \"Name\"",
            "SELECT ?, ?, $1, \"Name\"",
        ),
        (
            "mysql",
            "SELECT \"secret\", 'it\\'s secret', 0x5ECE, b'0101', x'5ECE' FROM `t`",
            "SELECT ?, ?, ?, b?, x? FROM `t`",
        ),
        (
            "sqlserver",
            "SELECT N'secret', [Name], $12.50, 0x5ECE, \"secret\" FROM t",
            "SELECT N?, [Name], ?, ?, ? FROM t",
        ),
        (
            "sqlite",
            "SELECT \"secret\", `name`, [name], x'5ECE', ?1, :name FROM t",
            "SELECT ?, `name`, [name], x?, ?1, :name FROM t",
        ),
        (
            "duckdb",
            "SELECT 'secret', \"name\", 1_000 FROM t",
            "SELECT ?, \"name\", ? FROM t",
        ),
        (
            "clickhouse",
            "SELECT 'secret', `name`, \"name\" FROM t WHERE x = 3",
            "SELECT ?, `name`, \"name\" FROM t WHERE x = ?",
        ),
    ];
    for (engine, sql, expected) in cases {
        let dialect = spelaion_dialect::for_engine(engine).unwrap();
        assert_eq!(
            statement_without_literals(dialect.as_ref(), sql),
            expected,
            "{engine}: {sql}"
        );
    }
    // Comments can carry data too: they are left out, each read as its engine reads it.
    let comments = [
        (
            "postgres",
            "SELECT a -- secret\nFROM t /* secret /* nested secret */ secret */",
        ),
        (
            "mysql",
            "SELECT a FROM t # secret\nWHERE b = c /*! secret */ -- secret",
        ),
        ("sqlserver", "SELECT a /* secret */ FROM t -- secret"),
        ("sqlite", "SELECT a /* secret */ FROM t -- secret"),
        ("duckdb", "SELECT a /* secret */ FROM t -- secret"),
        ("clickhouse", "SELECT a /* secret */ FROM t -- secret"),
    ];
    for (engine, sql) in comments {
        let dialect = spelaion_dialect::for_engine(engine).unwrap();
        let replaced = statement_without_literals(dialect.as_ref(), sql);
        assert!(!replaced.contains("secret"), "{engine}: {replaced}");
        assert!(
            replaced.starts_with("SELECT a") && replaced.contains("FROM t"),
            "{engine}: {replaced}"
        );
    }
    // A MySQL session whose sql_mode reads `\` as an ordinary character.
    let mysql = spelaion_dialect::for_engine("mysql").unwrap();
    let plain = mysql.with_sql_mode("NO_BACKSLASH_ESCAPES").unwrap();
    assert_eq!(
        statement_without_literals(plain.as_ref(), "SELECT 'a\\' , secret_col"),
        "SELECT ? , secret_col"
    );
}
