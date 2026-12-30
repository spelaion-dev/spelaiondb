//! SQL notebooks (ADR-087): a thin adapter over `spelaion-core`'s `notebook` module.
//!
//! A notebook file is read and written as a `.sql` file is (`files.rs`, ADR-036): its text is
//! what the core's format writes, so saving, the changed-on-disk check and kept tabs are the
//! editor's. These commands carry the rest: reading and writing that text, Markdown blocks,
//! expanding a cell's references, running a cell into its own result tabs, and the HTML export.

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_core::notebook::html::{
    CellOutput, HtmlExport, MAX_EXPORT_ROWS, notebook_html, now_text, result_table,
    write_notebook_html,
};
use spelaion_core::notebook::markdown::{self, Block};
use spelaion_core::notebook::values::{PreparedCell, prepare_cell};
use spelaion_core::notebook::{self, Notebook};
use spelaion_core::{ResultId, cell_results_key};
use spelaion_desktop_macros::command;
use std::collections::HashMap;
use std::path::Path;
use tauri::State;
use tauri::ipc::Channel;

use crate::dto::*;
use crate::{AppState, CmdResult};

/// Reads a notebook from its text (a file the page opened as a `.sql` file is, or a kept tab).
#[command]
pub(crate) async fn parse_notebook(text: String) -> CmdResult<Notebook> {
    notebook::parse_notebook(&text).map_err(|e| e.to_string())
}

/// The notebook's text, as its file holds it: what a save writes and a kept tab keeps.
#[command]
pub(crate) async fn notebook_text(notebook: Notebook) -> CmdResult<String> {
    notebook::notebook_text(&notebook).map_err(|e| e.to_string())
}

/// A Markdown cell's blocks, drawn by the page as text (ADR-087, point 18).
#[command]
pub(crate) async fn notebook_markdown(text: String) -> CmdResult<Vec<Block>> {
    Ok(markdown::read(&text))
}

/// The name a new SQL cell gets.
#[command]
pub(crate) async fn new_notebook_cell_name(notebook: Notebook) -> CmdResult<String> {
    Ok(notebook::new_cell_name(&notebook))
}

/// Whether the SQL cell at `index` may be called `name`.
#[command]
pub(crate) async fn check_notebook_cell_name(
    notebook: Notebook,
    index: u32,
    name: String,
) -> CmdResult<()> {
    notebook::check_cell_name(&notebook, index as usize, &name).map_err(|e| e.to_string())
}

/// A cell ready to run on the notebook tab's session, or what it needs first (SDB-536).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreparedCellItem {
    /// Its values written in and its references expanded into CTEs by the session's own dialect
    /// (ADR-087, points 8 and 9).
    #[serde(rename_all = "camelCase")]
    Ready {
        /// What runs, and what the guard and the history see.
        sql: String,
        /// The referenced cells, in the order their CTEs are written.
        references: Vec<String>,
    },
    /// `${name}` variables without a value, in the cells the run brings along: asked for, then
    /// kept for the tab as an editor tab keeps them (SDB-383).
    NeedsVariables { missing: Vec<String> },
    /// The `:name` parameters of those cells: asked for every run, their last values offered.
    NeedsParams { names: Vec<String> },
}

/// The cell at `index` ready to run: `variables` are the tab's, over its connection's (the core
/// reads those, as for an editor tab); `params` is `null` until the user was asked. The core
/// writes the values into each cell the run brings along, then expands its references
/// (`spelaion_core::notebook::values`). Never runs anything.
#[command]
pub(crate) async fn expand_notebook_cell(
    session: String,
    notebook: Notebook,
    index: u32,
    variables: HashMap<String, String>,
    params: Option<HashMap<String, String>>,
    state: State<'_, AppState>,
) -> CmdResult<PreparedCellItem> {
    let (open, variables) = crate::variable_values(&state, &session, variables).await?;
    let prepared = prepare_cell(
        &notebook,
        index as usize,
        open.session.dialect().as_ref(),
        &variables,
        params.as_ref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(match prepared {
        PreparedCell::Ready(expanded) => PreparedCellItem::Ready {
            sql: expanded.sql,
            references: expanded.references,
        },
        PreparedCell::NeedsVariables(missing) => PreparedCellItem::NeedsVariables { missing },
        PreparedCell::NeedsParams(names) => PreparedCellItem::NeedsParams { names },
    })
}

/// Runs a cell's prepared SQL on the notebook tab's session, as the editor runs a query: its
/// first page of `page_size` rows when the core can page it exactly (ADR-054; `sort` is the
/// grid's), the same `check_run` (the read-only barrier, then the guard's confirmations), the
/// history, the tab's run options. Its results go to the cell's own result tabs
/// (`cell_results_key`), replacing the cell's previous ones.
#[command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_notebook_cell(
    session: String,
    cell: String,
    sql: String,
    page_size: u32,
    sort: Vec<SortKeyItem>,
    confirmed: bool,
    options: RunOptionsItem,
    on_event: Channel<ScriptEvent>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let results = cell_results_key(&session, &cell);
    let (sql, page) = crate::first_query_page(&state, &session, sql, page_size, sort).await?;
    crate::start_script(
        &state,
        &session,
        sql,
        confirmed,
        options,
        ResultPlacementItem::Replace,
        on_event,
        page,
        Some(results),
    )
    .await
}

/// Frees one cell's results (the cell was deleted, or its results cleared).
#[command]
pub(crate) async fn release_notebook_cell(
    session: String,
    cell: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .result_tabs
        .close_editor(&cell_results_key(&session, &cell));
    Ok(())
}

/// A shown result of a cell, as the export reads it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CellResultItem {
    pub result: u32,
    /// The chart the page shows for it, as SVG; the core checks it before embedding it.
    pub chart_svg: Option<String>,
}

/// What a SQL cell shows when the notebook is exported. The rows are read from the stored
/// results here, never sent by the page.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CellOutputItem {
    NotRun,
    Ran {
        messages: Vec<String>,
        results: Vec<CellResultItem>,
    },
    Failed {
        error: String,
    },
}

/// Writes the notebook as one self-contained HTML file to `path` (ADR-087, point 17).
#[command]
pub(crate) async fn export_notebook_html(
    path: String,
    title: String,
    connection: Option<String>,
    notebook: Notebook,
    outputs: Vec<CellOutputItem>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let mut read = Vec::with_capacity(outputs.len());
    for output in outputs {
        read.push(match output {
            CellOutputItem::NotRun => CellOutput::NotRun,
            CellOutputItem::Failed { error } => CellOutput::Failed { error },
            CellOutputItem::Ran { messages, results } => {
                let mut tables = Vec::with_capacity(results.len());
                for shown in results {
                    let stored = state
                        .results
                        .stored(ResultId(shown.result.into()))
                        .map_err(|e| e.to_string())?;
                    let mut table = tokio::task::spawn_blocking(move || {
                        stored
                            .read()
                            .map(|r| result_table(&r, MAX_EXPORT_ROWS))
                            .map_err(|_| "result lock poisoned".to_string())
                    })
                    .await
                    .map_err(|e| e.to_string())??;
                    table.chart_svg = shown.chart_svg;
                    tables.push(table);
                }
                CellOutput::Ran {
                    messages,
                    results: tables,
                }
            }
        });
    }
    let export = HtmlExport {
        title,
        connection,
        written_at: now_text(),
        outputs: read,
    };
    crate::jobs::write_listed(&state.jobs, crate::jobs::JobKind::Export, move || {
        let html = notebook_html(&notebook, &export)?;
        write_notebook_html(Path::new(&path), &html)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}
