//! The documentation site (SDB-759): the only place of the app with its addresses. The page names
//! one of these and never sends an address; it is opened only on the user's click or command.
//! `apps/desktop/scripts/docs-pages.test.mjs` reads this file and fails if a page here is not in
//! `docs/`: an installed version keeps these addresses, so a page may not be renamed or deleted
//! without leaving something at the old one.

use serde::Deserialize;
use specta::Type;
use spelaion_desktop_macros::command;

use crate::CmdResult;
use crate::browser::open_page;

/// The stable docs, those of the latest release (ADR-115).
const DOCS_SITE: &str = "https://spelaion.dev/db/docs/";

/// A page of the docs that the app links to.
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum DocsPageItem {
    Home,
    Tunnels,
    Mcp,
    Team,
}

impl DocsPageItem {
    fn path(self) -> &'static str {
        match self {
            Self::Home => "",
            Self::Tunnels => "guide/connections-tunnels/",
            Self::Mcp => "guide/mcp/",
            Self::Team => "guide/team/",
        }
    }
}

/// Opens a page of the documentation in the system's browser.
#[command]
pub fn open_docs_page(page: DocsPageItem) -> CmdResult<()> {
    open_page(&format!("{DOCS_SITE}{}", page.path()))
}
