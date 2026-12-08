//! The functions a connection lets agents call besides its engine's harmless built-ins:
//! `[mcp] functions` (ADR-072, point 3). This module reads and checks an entry, and says which
//! call it allows; `spelaion-core`'s agents' check finds the calls in a statement.
//!
//! An entry is a name, or a schema and a name, joined by a dot:
//! - `order_total`: the function `order_total`, called without a schema;
//! - `reporting.order_total`: that function, called as `reporting.order_total`;
//! - `st_*`: every function whose name starts with `st_`, called without a schema;
//! - `analytics.*`: every function of the schema `analytics`, called with that schema.
//!
//! A part written without quotes is compared as the engine reads an unquoted name: in any
//! letter case (`ST_Distance` is `st_distance`). A part in double quotes (`"MyFunc"`) is
//! compared as written, as a quoted name in a call is. `*` may only end a name, outside quotes;
//! a bare `*`, which would let agents call any function, is refused, and so is `*` anywhere
//! else.

/// The most entries `[mcp] functions` may hold.
pub const MAX_AGENT_FUNCTIONS: usize = 500;

/// The longest entry, in characters.
pub const MAX_AGENT_FUNCTION: usize = 256;

/// One entry of `[mcp] functions`, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionEntry {
    /// The schema a call must be written with, compared as [`FunctionEntry::allows`] says;
    /// `None`: the call is written without a schema.
    schema: Option<String>,
    name: NamePattern,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NamePattern {
    /// This name.
    Exact(String),
    /// A name that starts with this (`st_*`), already in lower case.
    Prefix(String),
    /// Every function of the entry's schema (`analytics.*`).
    Any,
}

impl FunctionEntry {
    /// Reads `entry`. `Err` says what is wrong with it, for the person who wrote it.
    pub fn parse(entry: &str) -> Result<FunctionEntry, String> {
        if entry.chars().count() > MAX_AGENT_FUNCTION {
            return Err(format!("longer than {MAX_AGENT_FUNCTION} characters"));
        }
        if entry.trim() == "*" {
            return Err(
                "a bare `*` would let agents call every function: name the functions, a name prefix (`st_*`) or every function of one schema (`analytics.*`)"
                    .into(),
            );
        }
        let parts = split_parts(entry)?;
        match parts.as_slice() {
            [name] => Ok(FunctionEntry {
                schema: None,
                name: name_pattern(name)?,
            }),
            [schema, name] => {
                let schema = match schema {
                    Part::Quoted(text) => text.clone(),
                    Part::Bare(_, true) => {
                        return Err("`*` may only end the function's name, not its schema".into());
                    }
                    Part::Bare(text, false) => text.to_ascii_lowercase(),
                };
                Ok(FunctionEntry {
                    schema: Some(schema),
                    name: match name {
                        Part::Bare(text, true) if text.is_empty() => NamePattern::Any,
                        other => name_pattern(other)?,
                    },
                })
            }
            _ => Err(
                "an entry is a function's name, or a schema and a name joined by one dot".into(),
            ),
        }
    }

    /// Whether this entry allows a call written with `schema` (none: written without one) and
    /// `name`. Each is the name as the engine reads it: an unquoted part in lower case (ASCII),
    /// a quoted one as written.
    pub fn allows(&self, schema: Option<&str>, name: &str) -> bool {
        if self.schema.as_deref() != schema {
            return false;
        }
        match &self.name {
            NamePattern::Exact(exact) => exact == name,
            NamePattern::Prefix(prefix) => name.starts_with(prefix.as_str()),
            NamePattern::Any => true,
        }
    }
}

/// Checks a connection's `[mcp] functions`. `Err` names the entry and what is wrong with it.
pub fn check_agent_functions(entries: &[String]) -> Result<(), String> {
    if entries.len() > MAX_AGENT_FUNCTIONS {
        return Err(format!(
            "[mcp] functions names at most {MAX_AGENT_FUNCTIONS} entries"
        ));
    }
    for entry in entries {
        FunctionEntry::parse(entry)
            .map_err(|reason| format!("[mcp] functions: {entry:?}: {reason}"))?;
    }
    Ok(())
}

/// One part of an entry: quoted (as written), or bare (its text without the `*`, and whether a
/// `*` ended it).
enum Part {
    Quoted(String),
    Bare(String, bool),
}

fn name_pattern(part: &Part) -> Result<NamePattern, String> {
    match part {
        Part::Quoted(text) => Ok(NamePattern::Exact(text.clone())),
        Part::Bare(text, false) => Ok(NamePattern::Exact(text.to_ascii_lowercase())),
        Part::Bare(text, true) if text.is_empty() => Err(
            "a bare `*` would let agents call every function: name the functions, a name prefix (`st_*`) or every function of one schema (`analytics.*`)"
                .into(),
        ),
        Part::Bare(text, true) => Ok(NamePattern::Prefix(text.to_ascii_lowercase())),
    }
}

/// The parts of `entry`, split at the dots outside double quotes.
fn split_parts(entry: &str) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut chars = entry.chars().peekable();
    loop {
        if chars.peek() == Some(&'"') {
            chars.next();
            let mut text = String::new();
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some(c) if c.is_control() || crate::load::is_hidden_char(c) => {
                        return Err("a quoted name holds a control or hidden character".into());
                    }
                    Some(c) => text.push(c),
                    None => return Err("a quoted name is not closed".into()),
                }
            }
            if text.is_empty() {
                return Err("a quoted name is empty".into());
            }
            parts.push(Part::Quoted(text));
        } else {
            let mut text = String::new();
            let mut star = false;
            while let Some(&c) = chars.peek() {
                if c == '.' {
                    break;
                }
                chars.next();
                if star {
                    return Err("`*` may only end a name".into());
                }
                match c {
                    '*' => star = true,
                    c if c.is_alphanumeric() || c == '_' || c == '$' => text.push(c),
                    '"' => return Err("a quote may only open a whole name".into()),
                    _ => {
                        return Err(format!(
                            "{c:?} cannot be part of a name without quotes (letters, digits, _ and $)"
                        ));
                    }
                }
            }
            if text.is_empty() && !star {
                return Err("a name is empty".into());
            }
            parts.push(Part::Bare(text, star));
        }
        match chars.next() {
            None => break,
            Some('.') => {
                if chars.peek().is_none() {
                    return Err("a name is empty".into());
                }
            }
            Some(_) => return Err("a quoted name must be followed by a dot or nothing".into()),
        }
    }
    // `*` alone is the whole name of a schema's entry only.
    if let [Part::Bare(text, true)] = parts.as_slice()
        && text.is_empty()
    {
        return Err(
            "a bare `*` would let agents call every function: name the functions, a name prefix (`st_*`) or every function of one schema (`analytics.*`)"
                .into(),
        );
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(entry: &str, schema: Option<&str>, name: &str) -> bool {
        FunctionEntry::parse(entry).unwrap().allows(schema, name)
    }

    #[test]
    fn entries_allow_the_calls_they_name() {
        assert!(allows("order_total", None, "order_total"));
        assert!(allows("Order_Total", None, "order_total"));
        assert!(!allows("order_total", Some("reporting"), "order_total"));
        assert!(allows(
            "reporting.order_total",
            Some("reporting"),
            "order_total"
        ));
        assert!(!allows("reporting.order_total", None, "order_total"));
        assert!(!allows(
            "reporting.order_total",
            Some("public"),
            "order_total"
        ));
        assert!(allows("st_*", None, "st_distance"));
        assert!(!allows("st_*", None, "distance"));
        assert!(!allows("st_*", Some("public"), "st_distance"));
        assert!(allows("analytics.*", Some("analytics"), "anything"));
        assert!(!allows("analytics.*", None, "anything"));
        assert!(!allows("analytics.*", Some("analytics2"), "anything"));
        assert!(allows("analytics.st_*", Some("analytics"), "st_x"));
    }

    #[test]
    fn a_quoted_part_is_compared_as_written() {
        // A quoted call keeps its letters: `"ST_X"` is not the unquoted entry `st_x`.
        assert!(!allows("st_x", None, "ST_X"));
        assert!(!allows("st_*", None, "ST_X"));
        assert!(allows("\"ST_X\"", None, "ST_X"));
        assert!(!allows("\"ST_X\"", None, "st_x"));
        assert!(allows("\"My.Schema\".f", Some("My.Schema"), "f"));
        // `*` inside quotes is a character of the name, not a pattern.
        assert!(allows("\"st_*\"", None, "st_*"));
        assert!(!allows("\"st_*\"", None, "st_x"));
    }

    #[test]
    fn entries_that_would_allow_too_much_or_cannot_be_read_are_refused() {
        for bad in [
            "*",
            " * ",
            "*.*",
            "*.f",
            "st_*x",
            "st_**",
            "a*.b",
            "a.b.c",
            "",
            ".",
            "a.",
            ".a",
            "a..b",
            "a b",
            "a-b",
            "f()",
            "\"open",
            "\"\"",
            "\"a\"b",
            "a\"b\"",
            "a\u{202E}b",
            "\"a\u{202E}b\"",
        ] {
            assert!(FunctionEntry::parse(bad).is_err(), "{bad:?} was accepted");
        }
        let bare = FunctionEntry::parse("*").unwrap_err();
        assert!(bare.contains("bare `*`"), "{bare}");
        assert!(check_agent_functions(&["st_*".into(), "*".into()]).is_err());
        assert!(check_agent_functions(&["st_*".into(), "analytics.*".into()]).is_ok());
        let many: Vec<String> = (0..=MAX_AGENT_FUNCTIONS).map(|i| format!("f{i}")).collect();
        assert!(check_agent_functions(&many).is_err());
        assert!(FunctionEntry::parse(&"f".repeat(MAX_AGENT_FUNCTION + 1)).is_err());
    }
}
