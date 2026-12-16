# Reference

Pages written from the code, not by hand, so that they say what the program does today. A test
renders each one and compares it with the committed file: a change to the code that changes a
page fails the test (`cargo test`, or the frontend's `npm run build`) until the page is rewritten
and committed with it.

| Page | Written from | Test |
| --- | --- | --- |
| [Command line](cli.md) | The clap definition in `apps/cli` (`spelaion_cli::reference`) | `cargo test -p spelaion-cli --test reference` |
| [Configuration files](configuration.md) | The JSON schemas of `crates/spelaion-config` (`spelaion_config::reference`) | `cargo test -p spelaion-config configuration_page` |
| [Supported engines](engines.md) | The engine catalog of `crates/spelaion-core` (`spelaion_core::reference`) | `cargo test -p spelaion-core --test core engines_page` |
| [Keyboard shortcuts](shortcuts.md) | The command registry and the English locale of `apps/desktop` (`scripts/docs-reference.mjs`) | `node --test scripts/docs-reference.test.mjs` in `apps/desktop` |
| [MCP tools](mcp-tools.md) | The tool router of `crates/spelaion-mcp` (`spelaion_mcp::reference`) | `cargo test -p spelaion-mcp --test reference` |

## Updating a page

Run the test with `SPELAION_UPDATE_DOCS=1`: it rewrites the page instead of comparing it.

```powershell
$env:SPELAION_UPDATE_DOCS = "1"; cargo test -p spelaion-cli --test reference; Remove-Item Env:SPELAION_UPDATE_DOCS
```

(or `-p spelaion-mcp` for the MCP tools page, and `-p spelaion-config configuration_page` for the
configuration files). The shortcuts page is JavaScript: run `node scripts/docs-reference.mjs` in
`apps/desktop`.

Then read the diff of the page: it is what users will read. Do not edit a generated page by
hand; change the doc comment or the definition it comes from.

## Adding a page

1. Write a function that returns the page as text, in the crate that owns what it describes,
   in a stable order and without anything that changes at each release (a version, a date).
2. Add a test that compares it with `docs/reference/<name>.md` and rewrites it when
   `SPELAION_UPDATE_DOCS=1` (copy `apps/cli/tests/reference.rs`).
3. Add a row to the table above.

`.github/workflows/needs-rust.sh` counts `docs/reference/` as something Rust reads, so a pull
request that only changes a page still runs the Rust jobs.
