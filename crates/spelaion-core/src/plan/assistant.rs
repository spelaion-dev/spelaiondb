//! A plan as text made for pasting into an assistant (ADR-073, point 3): the statement, the
//! overview, the findings and the tree with its metrics, built here and bounded. The app shows it
//! and the person copies it; nothing here sends it anywhere.
//!
//! Literals are replaced by default, and that fails closed. The statement is read by its
//! engine's own scanner (`Dialect::code_ranges`): strings become `?`, comments are left out,
//! numbers become `?`, and only quoted names are kept. The engine's own text (conditions, step
//! types, details) is read by a stricter reader here: whatever it cannot tell apart (a backslash
//! in a string, a comment, a dollar quote, an unterminated quote, an engine it does not know)
//! makes that text left out, and the text says so.
use super::*;
use spelaion_driver_api::Dialect;
use std::fmt::Write as _;

/// The largest text built, in bytes: a plan larger than this is cut at whole steps.
pub const MAX_ASSISTANT_TEXT: usize = 32 * 1024;

/// What the plan view shows before anything is copied: the bounded text and what it left out.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AssistantText {
    pub text: String,
    /// The text's size in UTF-8 bytes.
    pub bytes: u32,
    pub literals_replaced: bool,
    /// The steps in the text, the first ones in tree order.
    pub steps: u32,
    /// The steps the bound left out, after `steps`.
    pub steps_left_out: u32,
    /// Conditions and other engine texts left out because their literals could not be told
    /// apart. Always zero when literals are kept.
    pub conditions_left_out: u32,
}

/// The statement the app explained, and its text with literals replaced, read when it was
/// explained by the session's own dialect (its `sql_mode` included).
#[derive(Debug, Clone)]
pub(crate) struct PlanStatement {
    pub(crate) text: String,
    pub(crate) replaced: String,
}

impl PlanStatement {
    pub(crate) fn weight(&self) -> usize {
        self.text.len() + self.replaced.len()
    }
}

impl PlanDocument {
    /// The plan of `sql`, read as `dialect` reads it: what the assistant text starts with.
    pub fn with_statement(mut self, dialect: &dyn Dialect, sql: &str) -> Self {
        let text = sql.trim().trim_end_matches(';').trim_end().to_owned();
        let replaced = statement_without_literals(dialect, &text);
        self.statement = Some(PlanStatement { text, replaced });
        self
    }

    /// The plan as text for an assistant, within [`MAX_ASSISTANT_TEXT`].
    pub fn assistant_text(&self, keep_literals: bool) -> AssistantText {
        self.assistant_text_within(keep_literals, MAX_ASSISTANT_TEXT)
    }

    pub(crate) fn assistant_text_within(&self, keep_literals: bool, limit: usize) -> AssistantText {
        let s = &self.summary;
        let engine = s.engine.as_str();
        // The engine's own texts. Where it wrote literals unquoted, none can be told apart.
        let shown = |text: &str| -> Option<String> {
            if keep_literals {
                Some(text.to_owned())
            } else if self.unquoted_literals {
                None
            } else {
                plan_text_without_literals(engine, text)
            }
        };
        // A step's type is the engine's name for its operation, never a value.
        let label = |node: &PlanNode| {
            if keep_literals {
                Some(node.node_type.clone())
            } else {
                plan_text_without_literals(engine, &node.node_type)
            }
        };
        let step_name = |id: u32| {
            let node = &self.nodes[id as usize];
            match label(node) {
                Some(kind) => format!("step {} ({kind})", id + 1),
                None => format!("step {}", id + 1),
            }
        };

        let mut head = format!(
            "Execution plan from SpelaionDB: {}, {}.\n",
            engine_name(engine),
            if s.analyzed {
                "measured (the statement ran with ANALYZE)"
            } else {
                "estimated (the statement did not run)"
            }
        );
        head.push_str(if keep_literals {
            "Literals are kept as written.\n"
        } else {
            "Literals in the statement and in the plan's conditions are replaced with ?.\n"
        });

        let statement = match &self.statement {
            None => "\nThe statement is not in a saved plan.\n".to_owned(),
            Some(statement) => {
                let sql = if keep_literals {
                    &statement.text
                } else {
                    &statement.replaced
                };
                if sql.len() > limit / 2 {
                    format!(
                        "\nThe statement is left out: its {} bytes are more than half of the text's bound.\n",
                        sql.len()
                    )
                } else {
                    format!("\nStatement:\n```sql\n{sql}\n```\n")
                }
            }
        };

        let mut overview = String::from("\nOverview:\n");
        let mut line = |name: &str, value: Option<String>| {
            if let Some(value) = value {
                let _ = writeln!(overview, "- {name}: {value}");
            }
        };
        line("total cost", s.total_cost.map(number));
        line(
            "planning time",
            s.planning_ms.map(|v| format!("{} ms", number(v))),
        );
        line(
            "execution time",
            s.execution_ms.map(|v| format!("{} ms", number(v))),
        );
        line(
            "steps",
            Some(format!("{}, {} levels deep", s.node_count, s.depth)),
        );
        line(
            "operations",
            Some(format!(
                "{} sequential scans, {} sorts, {} temporary operations",
                s.sequential_scans, s.sorts, s.temporary_operations
            )),
        );
        line(
            "distinct",
            Some(format!(
                "{} operation types, {} relations, {} indexes",
                s.operation_types, s.relation_count, s.index_count
            )),
        );
        line(
            "highest self cost",
            s.highest_cost
                .as_ref()
                .map(|p| format!("{}, {}", step_name(p.node), number(p.value))),
        );
        line(
            "slowest step",
            s.slowest
                .as_ref()
                .map(|p| format!("{}, {} ms of its own", step_name(p.node), number(p.value))),
        );
        line(
            "largest row estimate gap",
            s.estimate_gap
                .as_ref()
                .map(|p| format!("{}, {} times", step_name(p.node), number(p.value))),
        );
        line("findings", Some(s.finding_count.to_string()));

        let mut findings = String::new();
        if s.finding_count > 0 {
            findings.push_str(
                "\nFindings (heuristics over the metrics, not tuning advice; each is explained at its step):\n",
            );
            let all: Vec<_> = self
                .nodes
                .iter()
                .flat_map(|n| n.findings.iter().map(move |f| (n.id, f.kind)))
                .collect();
            for (id, kind) in all.iter().take(50) {
                let _ = writeln!(findings, "- {}: {}", step_name(*id), finding_name(*kind));
            }
            if all.len() > 50 {
                let _ = writeln!(findings, "- and {} more, at their steps", all.len() - 50);
            }
        }

        let notes = format!("\nWhat the engine reports:\n{}\n", s.note);

        // Each step's block, and how many of its texts were left out.
        let blocks: Vec<(String, u32)> = self
            .nodes
            .iter()
            .map(|node| self.step_block(node, &label, &shown))
            .collect();

        // The worst footer, so the steps chosen always leave room for it.
        let total = self.nodes.len();
        let footer = |steps_left_out: usize, conditions_left_out: u32| {
            let mut out = String::new();
            if conditions_left_out > 0 {
                let _ = writeln!(
                    out,
                    "\n{} was left out: its literals could not be told apart from the rest.",
                    if conditions_left_out == 1 {
                        "1 condition".to_owned()
                    } else {
                        format!("{conditions_left_out} conditions")
                    }
                );
            }
            if steps_left_out > 0 {
                let _ = writeln!(
                    out,
                    "\n{steps_left_out} of the plan's {total} steps were left out: the text is limited to {limit} bytes."
                );
            }
            out
        };
        let reserve = footer(total, (total as u32).saturating_mul(6).max(2)).len();

        let mut text = String::new();
        let fits = |text: &str, more: &str| text.len() + more.len() + reserve <= limit;
        if fits(&text, &head) {
            text.push_str(&head);
        }
        for (section, short) in [
            (
                statement,
                "\nThe statement is left out: it is longer than the text's bound.\n",
            ),
            (
                overview,
                "\nThe overview is left out: the text's bound is too small.\n",
            ),
            (
                findings,
                "\nThe findings are left out: the text's bound is too small.\n",
            ),
            (notes, ""),
        ] {
            if fits(&text, &section) {
                text.push_str(&section);
            } else if fits(&text, short) {
                text.push_str(short);
            }
        }
        let steps_title = "\nSteps in tree order (each step's children are indented under it):\n";
        let mut steps = 0;
        let mut conditions_left_out = 0;
        if total > 0 && fits(&text, steps_title) {
            text.push_str(steps_title);
            for (block, left_out) in &blocks {
                if !fits(&text, block) {
                    break;
                }
                text.push_str(block);
                steps += 1;
                conditions_left_out += left_out;
            }
        }
        text.push_str(&footer(total - steps, conditions_left_out));
        if text.len() > limit {
            // A bound smaller than the title: what fits of it, on a character boundary.
            let mut end = limit;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        AssistantText {
            bytes: text.len() as u32,
            text,
            literals_replaced: !keep_literals,
            steps: steps as u32,
            steps_left_out: (total - steps) as u32,
            conditions_left_out,
        }
    }

    /// One step: its line with its metrics, then its conditions, its engine text and its
    /// findings, indented by its depth.
    fn step_block(
        &self,
        node: &PlanNode,
        label: &dyn Fn(&PlanNode) -> Option<String>,
        shown: &dyn Fn(&str) -> Option<String>,
    ) -> (String, u32) {
        let indent = "  ".repeat(node.depth as usize);
        let mut left_out = 0;
        let mut out = format!("{indent}#{} ", node.id + 1);
        match label(node) {
            Some(kind) => out.push_str(&kind),
            None => {
                left_out += 1;
                out.push_str("step (its type is left out)");
            }
        }
        if let Some(relation) = &node.relation {
            let _ = write!(out, " on {relation}");
        }
        if let Some(index) = &node.index {
            let _ = write!(out, " using {index}");
        }
        if let Some(join) = &node.join_type {
            match shown(join) {
                Some(join) => {
                    let _ = write!(out, " (join: {join})");
                }
                None => left_out += 1,
            }
        }
        let metrics = metrics(node);
        if !metrics.is_empty() {
            let _ = write!(out, ": {}", metrics.join(", "));
        }
        out.push('\n');
        for (name, value) in [
            ("filter", &node.filter),
            ("index condition", &node.index_condition),
            ("hash condition", &node.hash_condition),
            ("sort method", &node.sort_method),
            ("detail", &node.detail),
        ] {
            let Some(value) = value else { continue };
            match shown(value) {
                Some(value) => {
                    let _ = writeln!(out, "{indent}  {name}: {}", one_line(&value));
                }
                None => {
                    left_out += 1;
                    let _ = writeln!(
                        out,
                        "{indent}  {name}: left out (its literals could not be told apart)"
                    );
                }
            }
        }
        for finding in &node.findings {
            let _ = writeln!(
                out,
                "{indent}  finding, {}: {}",
                finding_name(finding.kind),
                finding.explanation
            );
        }
        (out, left_out)
    }
}

/// A step's metrics that are known, with their units; unknown ones are left out, never zero.
fn metrics(node: &PlanNode) -> Vec<String> {
    let m = &node.metrics;
    let mut out = Vec::new();
    let mut add = |value: Option<f64>, write: &dyn Fn(String) -> String| {
        if let Some(value) = value {
            out.push(write(number(value)));
        }
    };
    add(m.cost, &|v| format!("cost {v}"));
    add(m.self_cost, &|v| format!("self cost {v}"));
    add(m.estimated_rows, &|v| format!("estimated rows {v}"));
    add(m.actual_rows, &|v| format!("actual rows {v}"));
    add(m.actual_rows_per_loop, &|v| format!("rows per loop {v}"));
    add(m.loops, &|v| format!("loops {v}"));
    add(m.time_ms, &|v| format!("time {v} ms"));
    add(m.self_time_ms, &|v| format!("self time {v} ms"));
    add(m.time_per_loop_ms, &|v| format!("time per loop {v} ms"));
    add(m.rows_removed, &|v| {
        format!("rows removed by its filter per loop {v}")
    });
    add(m.buffers_hit, &|v| format!("buffer hits {v}"));
    add(m.buffers_read, &|v| format!("buffer reads {v}"));
    add(m.heap_fetches, &|v| format!("heap fetches {v}"));
    add(m.workers_planned, &|v| format!("workers planned {v}"));
    add(m.workers_launched, &|v| format!("workers launched {v}"));
    add(m.temporary_read, &|v| format!("temporary blocks read {v}"));
    add(m.temporary_written, &|v| {
        format!("temporary blocks written {v}")
    });
    add(m.sort_space_kb, &|v| format!("sort space {v} kB"));
    if node.sequential_scan {
        out.push("sequential scan".into());
    }
    if node.sort_spilled {
        out.push("sort spilled to disk".into());
    }
    if node.parallel {
        out.push("parallel".into());
    }
    out
}

/// A number as the text writes it: at most three decimals, no trailing zeros.
fn number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// The engine's text on one line: its line breaks become spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn engine_name(engine: &str) -> &str {
    match engine {
        "postgres" => "PostgreSQL",
        "mysql" => "MySQL",
        "mariadb" => "MariaDB",
        "sqlserver" => "SQL Server",
        "sqlite" => "SQLite",
        "duckdb" => "DuckDB",
        "clickhouse" => "ClickHouse",
        other => other,
    }
}

fn finding_name(kind: FindingKind) -> &'static str {
    match kind {
        FindingKind::Hotspot => "hotspot",
        FindingKind::UnderestimatedRows => "more rows than estimated",
        FindingKind::OverestimatedRows => "fewer rows than estimated",
        FindingKind::SortSpill => "sort spilled to disk",
        FindingKind::FilteredRows => "most rows filtered",
        FindingKind::LargeSequentialScan => "large sequential scan",
        FindingKind::HeapFetches => "many heap fetches",
        FindingKind::MissingWorkers => "missing parallel workers",
        FindingKind::HighLoops => "many loops",
        FindingKind::DiskReads => "reads from disk",
        FindingKind::NeverExecuted => "never executed",
    }
}

/// What a stretch of the statement outside its code is, by how it starts.
enum Gap {
    Comment,
    Name,
    Literal,
}

fn gap_kind(engine: &str, gap: &str) -> Gap {
    if gap.starts_with("--") || gap.starts_with("/*") || gap.starts_with('#') {
        return Gap::Comment;
    }
    match gap.as_bytes().first() {
        Some(b'`') => Gap::Name,
        Some(b'[') if matches!(engine, "sqlserver" | "sqlite") => Gap::Name,
        // A double-quoted string where the engine may read one (MySQL, SQLite's fallback, SQL
        // Server without QUOTED_IDENTIFIER) is replaced; where it is always a name, kept.
        Some(b'"') if matches!(engine, "postgres" | "duckdb" | "clickhouse") => Gap::Name,
        _ => Gap::Literal,
    }
}

/// `sql` with its literals replaced with `?` and its comments left out, read by `dialect`'s
/// own scanner. What it cannot tell is a name is replaced too.
pub(crate) fn statement_without_literals(dialect: &dyn Dialect, sql: &str) -> String {
    let engine = dialect.name();
    let mut out = String::with_capacity(sql.len());
    let mut at = 0;
    let gap = |text: &str, out: &mut String| match gap_kind(engine, text) {
        Gap::Comment => out.push(' '),
        Gap::Name => out.push_str(text),
        Gap::Literal => out.push('?'),
    };
    for range in dialect.code_ranges(sql) {
        if at < range.start {
            gap(&sql[at..range.start], &mut out);
        }
        code_without_numbers(engine, &sql[range.clone()], &mut out);
        at = range.end;
    }
    if at < sql.len() {
        gap(&sql[at..], &mut out);
    }
    out.trim().to_owned()
}

/// Text the engine wrote (a condition, a step's type or detail) with its literals replaced, or
/// `None` when they cannot be told apart from the rest.
pub(crate) fn plan_text_without_literals(engine: &str, text: &str) -> Option<String> {
    if !matches!(
        engine,
        "postgres" | "mysql" | "mariadb" | "sqlserver" | "sqlite" | "duckdb" | "clickhouse"
    ) {
        return None;
    }
    let double_quoted_name = matches!(engine, "postgres" | "duckdb" | "clickhouse");
    let dollar_quotes = matches!(engine, "postgres" | "duckdb");
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut code = String::new();
    let mut i = 0;
    // The end of a quoted stretch that starts at `i`, closed by `close` (doubled inside), or
    // `None` when it is not closed or holds a backslash where it is a literal.
    let quoted = |i: usize, close: char, literal: bool| -> Option<usize> {
        let mut j = i + 1;
        while j < chars.len() {
            if chars[j] == '\\' && literal {
                return None;
            }
            if chars[j] == close {
                if chars.get(j + 1) == Some(&close) {
                    j += 2;
                    continue;
                }
                return Some(j + 1);
            }
            j += 1;
        }
        None
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let (end, keep) = match c {
            '\'' => (quoted(i, '\'', true)?, false),
            '"' => (quoted(i, '"', !double_quoted_name)?, double_quoted_name),
            '`' => (quoted(i, '`', false)?, true),
            '[' if engine == "sqlserver" => (quoted(i, ']', false)?, true),
            // A comment, or a dollar-quoted string: engines do not write them in a plan, so the
            // text is not what it seems.
            '-' if next == Some('-') => return None,
            '/' if next == Some('*') => return None,
            '$' if dollar_quotes
                && next.is_some_and(|n| n == '$' || n.is_alphabetic() || n == '_') =>
            {
                return None;
            }
            _ => {
                code.push(c);
                i += 1;
                continue;
            }
        };
        code_without_numbers(engine, &code, &mut out);
        code.clear();
        if keep {
            out.extend(&chars[i..end]);
        } else {
            out.push('?');
        }
        i = end;
    }
    code_without_numbers(engine, &code, &mut out);
    Some(out)
}

/// Code (outside strings, names and comments) with each number replaced with `?`. Names keep
/// their digits (`t2`), and so do parameters (`$1`, `?1`); SQL Server's `$12.50` is money.
fn code_without_numbers(engine: &str, code: &str, out: &mut String) {
    let chars: Vec<char> = code.chars().collect();
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '@' | '#');
    let digit_at = |j: usize| chars.get(j).is_some_and(|c| c.is_ascii_digit());
    let number_end = |start: usize| {
        let mut j = start;
        let hex = chars.get(start) == Some(&'0')
            && chars.get(start + 1).is_some_and(|c| matches!(c, 'x' | 'X'));
        while j < chars.len() {
            let c = chars[j];
            let sign = matches!(c, '+' | '-')
                && !hex
                && j > start
                && matches!(chars[j - 1], 'e' | 'E')
                && digit_at(j + 1);
            if c.is_alphanumeric() || c == '_' || c == '.' || sign {
                j += 1;
            } else {
                break;
            }
        }
        j
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let name_start = c.is_alphabetic()
            || c == '_'
            || (matches!(c, '@' | '#')
                && next.is_some_and(|n| n.is_alphabetic() || matches!(n, '_' | '@' | '#')));
        if name_start {
            let start = i;
            i += 1;
            while i < chars.len() && name_char(chars[i]) {
                i += 1;
            }
            out.extend(&chars[start..i]);
        } else if c.is_ascii_digit() || (c == '.' && digit_at(i + 1)) {
            i = number_end(i);
            out.push('?');
        } else if c == '$' && engine == "sqlserver" && (digit_at(i + 1) || next == Some('.')) {
            i = number_end(i + 1);
            out.push('?');
        } else if matches!(c, '$' | '?') && digit_at(i + 1) {
            let start = i;
            i += 1;
            while digit_at(i) {
                i += 1;
            }
            out.extend(&chars[start..i]);
        } else {
            out.push(c);
            i += 1;
        }
    }
}
