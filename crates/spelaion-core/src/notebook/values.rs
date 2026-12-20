//! A cell's `${name}` variables and `:name` parameters (SDB-536), written in by the core as the
//! editor writes them (SDB-383), before the cell's references are expanded.
//!
//! The values go into each cell the run brings along — the cell itself and every cell it
//! references, directly or not — one cell at a time, with the editor's own rules
//! ([`substitute_variables`], then [`bind_params`]). Only then are the references expanded
//! ([`expand_cell`]), so what ADR-087's point 9 checks is the text that runs: a referenced cell
//! must still be exactly one query once its values are in it. A value may not bring a reference
//! of its own: `{{name}}` in a variable's value is refused, rather than becoming another cell.
//!
//! The notebook file never holds a value: they belong to the notebook tab, as an editor tab's
//! do, and to the connection (SDB-383). No error here carries a value.

use std::collections::HashMap;

use spelaion_driver_api::Dialect;

use super::references::{ExpandedCell, ReferenceError, expand_cell, references};
use super::{Cell, Notebook};
use crate::params::{ParamError, bind_params, script_params};
use crate::variables::{VariableError, script_variables, substitute_variables};

/// What a cell needs before it can run, or the cell ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedCell {
    /// Its variables and parameters written in, its references expanded.
    Ready(ExpandedCell),
    /// `${name}` variables that have no value, in the order the run meets them.
    NeedsVariables(Vec<String>),
    /// The `:name` parameters of the cells the run brings along, in the order it meets them;
    /// asked for every run, as the editor asks (their last values offered again).
    NeedsParams(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CellValuesError {
    #[error(transparent)]
    Reference(#[from] ReferenceError),
    #[error("cell `{cell}`: {error}")]
    Variable { cell: String, error: VariableError },
    #[error("cell `{cell}`: {error}")]
    Param { cell: String, error: ParamError },
    #[error(
        "cell `{0}`: a variable's value holds a reference to a cell ({{{{name}}}}); references are written in the cell itself"
    )]
    ValueAddsReference(String),
}

/// The cell at `index` of `notebook` ready to run on `dialect`'s engine: `variables` (the tab's
/// and the connection's, merged by the caller) and `params` written into each cell it brings
/// along, then its references expanded. `params` is `None` until the user was asked: a run
/// with parameters always asks.
pub fn prepare_cell(
    notebook: &Notebook,
    index: usize,
    dialect: &dyn Dialect,
    variables: &HashMap<String, String>,
    params: Option<&HashMap<String, String>>,
) -> Result<PreparedCell, CellValuesError> {
    let involved = involved_cells(notebook, index, dialect)?;

    // Every variable the run meets, and the ones without a value.
    let mut missing: Vec<String> = Vec::new();
    for &at in &involved {
        for name in script_variables(dialect, sql_of(notebook, at)) {
            if !variables.contains_key(&name) && !missing.contains(&name) {
                missing.push(name);
            }
        }
    }
    if !missing.is_empty() {
        return Ok(PreparedCell::NeedsVariables(missing));
    }

    // The values written into each cell, one at a time.
    let mut written = notebook.clone();
    for &at in &involved {
        let Some(Cell::Sql { name, sql }) = written.cells.get_mut(at) else {
            continue;
        };
        let before = reference_names(dialect, sql);
        let substituted = substitute_variables(dialect, sql, variables).map_err(|error| {
            CellValuesError::Variable {
                cell: name.clone(),
                error,
            }
        })?;
        if reference_names(dialect, &substituted) != before {
            return Err(CellValuesError::ValueAddsReference(name.clone()));
        }
        *sql = substituted;
    }

    let mut names: Vec<String> = Vec::new();
    for &at in &involved {
        for name in script_params(dialect, sql_of(&written, at)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if !names.is_empty() {
        let Some(values) = params else {
            return Ok(PreparedCell::NeedsParams(names));
        };
        for &at in &involved {
            let Some(Cell::Sql { name, sql }) = written.cells.get_mut(at) else {
                continue;
            };
            *sql = bind_params(dialect, sql, values).map_err(|error| CellValuesError::Param {
                cell: name.clone(),
                error,
            })?;
        }
    }

    Ok(PreparedCell::Ready(expand_cell(&written, index, dialect)?))
}

/// The cell at `index` and every cell it references, directly or not, the cell first and then in
/// the order they are met. A name that is not a cell is left for [`expand_cell`] to refuse.
fn involved_cells(
    notebook: &Notebook,
    index: usize,
    dialect: &dyn Dialect,
) -> Result<Vec<usize>, ReferenceError> {
    match notebook.cells.get(index) {
        None => return Err(ReferenceError::NoSuchCell(index + 1)),
        Some(Cell::Markdown { .. }) => return Err(ReferenceError::NotSql(index + 1)),
        Some(Cell::Sql { .. }) => {}
    }
    let mut found = vec![index];
    let mut next = 0;
    while let Some(&at) = found.get(next) {
        next += 1;
        for name in reference_names(dialect, sql_of(notebook, at)) {
            let Some(target) = notebook
                .cells
                .iter()
                .position(|cell| cell.name().is_some_and(|n| n.eq_ignore_ascii_case(&name)))
            else {
                continue;
            };
            if !found.contains(&target) {
                found.push(target);
            }
        }
    }
    Ok(found)
}

fn reference_names(dialect: &dyn Dialect, sql: &str) -> Vec<String> {
    references(dialect, sql)
        .into_iter()
        .map(|r| r.name.to_ascii_lowercase())
        .collect()
}

fn sql_of(notebook: &Notebook, index: usize) -> &str {
    match notebook.cells.get(index) {
        Some(Cell::Sql { sql, .. }) => sql,
        Some(Cell::Markdown { .. }) | None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialect(engine: &str) -> std::sync::Arc<dyn Dialect> {
        spelaion_dialect::for_engine(engine).expect("a dialect")
    }

    fn notebook(cells: &[(&str, &str)]) -> Notebook {
        Notebook {
            connection: None,
            cells: cells
                .iter()
                .map(|(name, sql)| Cell::Sql {
                    name: (*name).into(),
                    sql: (*sql).into(),
                })
                .collect(),
        }
    }

    fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    fn ready(prepared: PreparedCell) -> ExpandedCell {
        match prepared {
            PreparedCell::Ready(cell) => cell,
            other => panic!("not ready: {other:?}"),
        }
    }

    #[test]
    fn a_cell_without_values_is_expanded_as_before() {
        let pg = dialect("postgres");
        let nb = notebook(&[("a", "select 1"), ("b", "select * from {{a}}")]);
        let prepared = ready(prepare_cell(&nb, 1, pg.as_ref(), &HashMap::new(), None).unwrap());
        assert_eq!(prepared, expand_cell(&nb, 1, pg.as_ref()).unwrap());
    }

    #[test]
    fn missing_variables_of_every_cell_brought_along_are_asked_for() {
        let pg = dialect("postgres");
        let nb = notebook(&[
            ("base", "select * from ${schema}.customers where ${cond}"),
            ("other", "select ${unused}"),
            (
                "report",
                "select * from {{base}} where region = '${not_code}' and ${cond}",
            ),
        ]);
        let given = values(&[("schema", "public")]);
        assert_eq!(
            prepare_cell(&nb, 2, pg.as_ref(), &given, None).unwrap(),
            PreparedCell::NeedsVariables(vec!["cond".into()])
        );
    }

    #[test]
    fn variables_and_parameters_go_into_each_cell_before_its_references_expand() {
        let pg = dialect("postgres");
        let nb = notebook(&[
            ("base", "select id from ${t} where since > :since"),
            ("report", "select * from {{base}} where id < :top"),
        ]);
        let given = values(&[("t", "orders")]);
        assert_eq!(
            prepare_cell(&nb, 1, pg.as_ref(), &given, None).unwrap(),
            PreparedCell::NeedsParams(vec!["top".into(), "since".into()])
        );
        let params = values(&[("top", "10"), ("since", "2026-03-01")]);
        let cell = ready(prepare_cell(&nb, 1, pg.as_ref(), &given, Some(&params)).unwrap());
        assert_eq!(
            cell.sql,
            "WITH base AS (\nselect id from orders where since > '2026-03-01'\n)\nselect * from base where id < 10"
        );
        assert_eq!(cell.references, ["base"]);
    }

    #[test]
    fn a_value_that_turns_a_referenced_read_into_more_statements_is_refused() {
        let pg = dialect("postgres");
        let nb = notebook(&[
            ("base", "select 1 from ${t}"),
            ("report", "select * from {{base}}"),
        ]);
        let given = values(&[("t", "x; delete from y")]);
        assert!(matches!(
            prepare_cell(&nb, 1, pg.as_ref(), &given, None),
            Err(CellValuesError::Variable { cell, .. }) if cell == "base"
        ));
    }

    #[test]
    fn a_value_never_brings_a_reference_of_its_own() {
        let pg = dialect("postgres");
        let nb = notebook(&[("secret", "select 1"), ("report", "select * from ${t}")]);
        let given = values(&[("t", "{{secret}}")]);
        assert_eq!(
            prepare_cell(&nb, 1, pg.as_ref(), &given, None),
            Err(CellValuesError::ValueAddsReference("report".into()))
        );
    }

    #[test]
    fn a_missing_parameter_value_is_refused_with_its_cell() {
        let pg = dialect("postgres");
        let nb = notebook(&[("a", "select :x")]);
        assert!(matches!(
            prepare_cell(&nb, 0, pg.as_ref(), &HashMap::new(), Some(&HashMap::new())),
            Err(CellValuesError::Param { cell, .. }) if cell == "a"
        ));
    }

    #[test]
    fn reference_errors_still_come_from_the_expansion() {
        let pg = dialect("postgres");
        let nb = notebook(&[("a", "select * from {{nope}}")]);
        assert_eq!(
            prepare_cell(&nb, 0, pg.as_ref(), &HashMap::new(), None),
            Err(CellValuesError::Reference(ReferenceError::UnknownName(
                "nope".into()
            )))
        );
        let nb = Notebook {
            connection: None,
            cells: vec![Cell::Markdown { text: "x".into() }],
        };
        assert_eq!(
            prepare_cell(&nb, 0, pg.as_ref(), &HashMap::new(), None),
            Err(CellValuesError::Reference(ReferenceError::NotSql(1)))
        );
    }
}
