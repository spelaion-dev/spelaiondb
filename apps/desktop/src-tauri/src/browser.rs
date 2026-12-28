//! Opening a page in the system's browser. Each caller names the page: a fixed address of its own
//! (`docs_site`, `diagnostics`) or one the core checked (`tiles`), never text from the page as is.

use crate::CmdResult;

/// The file a smoke build writes each page to, instead of opening a browser on the screen of
/// whoever runs it. Only with the `e2e` feature: a release build has no code that reads it.
#[cfg(feature = "e2e")]
const SWITCH: &str = "SPELAION_E2E_BROWSER";

/// Opens `page` in the system's browser, without waiting for it. The error names the page, so the
/// person can open it by hand.
pub(crate) fn open_page(page: &str) -> CmdResult<()> {
    start(page).map_err(|e| format!("could not open the browser: {e}; the page is {page}"))
}

fn start(page: &str) -> std::io::Result<()> {
    #[cfg(feature = "e2e")]
    if let Some(file) = std::env::var_os(SWITCH) {
        let mut file = std::fs::File::options()
            .append(true)
            .create(true)
            .open(file)?;
        return std::io::Write::write_all(&mut file, format!("{page}\n").as_bytes());
    }
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(program)
        .arg(page)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    // The opener may stay with the browser it started: reap it without waiting here.
    std::thread::spawn(move || child.wait());
    Ok(())
}
