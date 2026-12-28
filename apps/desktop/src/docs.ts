// The documentation site (SDB-759). `src-tauri/src/docs_site.rs` has the addresses, all of them
// fixed: this only names one, and only on a click or a command.

import { call, commands } from "./api";
import type { DocsPageItem } from "./bindings";

/** Opens a page of the documentation in the system's browser. */
export async function openDocs(page: DocsPageItem): Promise<void> {
  await call(commands.openDocsPage(page));
}
