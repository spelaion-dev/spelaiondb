//! Automatic updates (ADR-021): Tauri's updater plugin behind our own commands. Nothing is
//! downloaded or installed until the user asks; the signature is checked by the plugin
//! against the public key in `tauri.conf.json`.
//!
//! On Linux the app only replaces itself when it runs as an AppImage. A `.deb` or `.rpm`
//! install belongs to the system's package manager, and a plain binary (built with
//! `--no-bundle`, unpacked from a tarball, a distribution's own package) is not something the
//! updater knows how to replace: those are told that a new version exists and where it is,
//! and `update_install` refuses them (SDB-198).
//!
//! An update is installed only in the one copy of this program that runs (SDB-806): the
//! installer of Windows closes the others without asking. Installing ends the app, so once the
//! update is downloaded the main window asks what it asks before quitting (SDB-809).

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_desktop_macros::command;
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tauri_specta::Event as _;
use tokio::sync::oneshot;

use spelaion_core::AppLog;
use spelaion_core::running::{Alone, Running};

use crate::CmdResult;
use crate::app_lifecycle::Quit;
pub use crate::update_state::UpdateStatus;
use crate::update_state::{Ended, Found, NotInstalled, UpdateChanged, UpdateState};

/// Where the app looks for `latest.json`: the latest public release (ADR-021). Releases are
/// published as "latest" (not as pre-releases), which this address follows.
const ENDPOINT: &str =
    "https://github.com/spelaion-dev/spelaiondb/releases/latest/download/latest.json";

/// The page of the latest release, for installs the app cannot update itself. Fixed here, so
/// the web view never chooses what is opened.
const RELEASES_PAGE: &str = "https://github.com/spelaion-dev/spelaiondb/releases/latest";

/// Set (to anything) to switch updates off: the app says they are not available and makes
/// no request. For tests and packaged builds whose updates come from elsewhere. It can only
/// switch them off, never point them somewhere else.
const SWITCH_OFF: &str = "SPELAION_NO_UPDATES";

/// The update's state (SDB-377): what the last check found, kept for `update_install` until
/// it is installed, also after a download that failed.
pub type PendingUpdate = UpdateState<Update>;

/// Why a window does not close now.
pub const INSTALLING: &str =
    "an update is being installed: SpelaionDB starts again by itself when it ends";

/// This copy of the app, for the others of the same program to see. `None` when it could not be
/// said: then nothing tells whether there are others, and that is no reason to have no update.
pub struct ThisCopy(Option<Running>);

impl ThisCopy {
    pub fn new(app: &AppHandle, log: &AppLog) -> Self {
        let running = program(app)
            .map_err(|e| e.to_string())
            .and_then(|program| {
                // The system's user's, the same whatever `SPELAION_USER_DIR` says.
                let shared = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
                Running::new(&shared, &program).map_err(|e| e.to_string())
            })
            .inspect_err(|e| {
                crate::startup::note(
                    log,
                    spelaion_core::LogLevel::Warning,
                    &format!("an update cannot tell whether another SpelaionDB is open: {e}"),
                );
            });
        Self(running.ok())
    }

    /// Refuses while another copy runs. No other counts until what this gives goes.
    fn alone(&self) -> Result<Option<Alone<'_>>, NotInstalled> {
        match &self.0 {
            Some(running) => match running.alone() {
                None => Err(NotInstalled::OtherCopyOpen),
                alone => Ok(alone),
            },
            None => Ok(None),
        }
    }
}

/// The file an update replaces. An AppImage runs from a folder of its own each time: it is the
/// image that counts.
fn program(app: &AppHandle) -> std::io::Result<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    if running_as_appimage(app)
        && let Some(image) = app.env().appimage
    {
        return Ok(image.into());
    }
    let _ = app;
    std::env::current_exe()
}

/// An update is ready to be installed, which ends the app (SDB-809): the main window's page asks
/// whatever quitting would, over every window, and answers with `update_answer`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct InstallRequested {}

/// The question an update waits for before it is installed.
#[derive(Default)]
pub struct InstallQuestion(Mutex<Option<oneshot::Sender<bool>>>);

impl InstallQuestion {
    /// Asks through `send`. Whether the update may be installed: not when it could not be asked.
    async fn ask(&self, send: impl FnOnce() -> Result<(), String>) -> Result<(), NotInstalled> {
        let (answer, answered) = oneshot::channel();
        *self.pending() = Some(answer);
        send().map_err(NotInstalled::Failed)?;
        match answered.await {
            Ok(true) => Ok(()),
            Ok(false) | Err(_) => Err(NotInstalled::Declined),
        }
    }

    /// The person's answer; nothing when nothing waits for one.
    fn answer(&self, install: bool) {
        if let Some(question) = self.pending().take() {
            let _ = question.send(install);
        }
    }

    /// The answer of the page of `window`: only the main one's counts, which asks over every
    /// window.
    fn answer_from(&self, window: &str, install: bool) -> Result<(), String> {
        if window != crate::windows::MAIN {
            return Err("only the main window answers for the whole app".into());
        }
        self.answer(install);
        Ok(())
    }

    /// The page of `window` starts, the first time or again: one that was asking went with its
    /// question, which nobody would answer (SDB-813). Nothing is installed.
    pub fn page_started(&self, window: &str) {
        if window == crate::windows::MAIN {
            self.answer(false);
        }
    }

    /// Whether the page of `window` has a question to answer: sent before it listened, nobody
    /// would (SDB-816).
    pub fn waits_for(&self, window: &str) -> bool {
        window == crate::windows::MAIN && self.pending().is_some()
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<oneshot::Sender<bool>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Brings the main window forward, which may not be the one the update is installed from, and
/// asks its page.
fn ask_main_window(app: &AppHandle) -> Result<(), String> {
    let main = app
        .get_webview_window(crate::windows::MAIN)
        .ok_or("the main window is closed")?;
    let _ = main.unminimize();
    let _ = main.set_focus();
    InstallRequested {}
        .emit_to(app, crate::windows::MAIN)
        .map_err(|e| e.to_string())
}

/// The longest the end of the app waits for the tabs to be written: the page did it already.
const KEEP_WAIT: Duration = Duration::from_secs(5);

/// Waits for `kept` (the tabs, written) before the app ends, at most [`KEEP_WAIT`]: a disk that
/// does not answer never keeps the app from ending (SDB-820).
pub fn keep_before_end<T>(kept: impl Future<Output = T>) {
    keep_within(KEEP_WAIT, kept);
}

fn keep_within<T>(limit: Duration, kept: impl Future<Output = T>) {
    let _ = tauri::async_runtime::block_on(async { tokio::time::timeout(limit, kept).await });
}

/// A window that may have been hidden.
trait Hidden: Send {
    fn show_again(&self);
}

impl Hidden for tauri::WebviewWindow {
    fn show_again(&self) {
        let _ = self.show();
    }
}

/// Installs what was downloaded, unless another copy runs or the person, once `asked`, goes on
/// working. Meanwhile no window closes: ending halfway could leave half a program, since an
/// AppImage is written over the one there is. When it fails, `windows` are shown again: on
/// Windows the plugin hides them before it starts the installer, which may not start.
async fn install_alone<W: Hidden>(
    this: &ThisCopy,
    quit: &Quit,
    asked: impl Future<Output = Result<(), NotInstalled>>,
    windows: impl FnOnce() -> Vec<W>,
    install: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), NotInstalled> {
    // Nobody is asked about an update that cannot be installed.
    drop(this.alone()?);
    asked.await?;
    // Another copy may have opened while the person answered.
    let _alone = this.alone()?;
    let _installing = quit
        .installing()
        .ok_or_else(|| NotInstalled::Failed("SpelaionDB is closing".into()))?;
    // Those left: answering may have closed some.
    let windows = windows();
    // Off the async threads: on Linux it may wait for a password.
    let installed = tauri::async_runtime::spawn_blocking(install)
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if installed.is_err() {
        for window in &windows {
            window.show_again();
        }
    }
    installed.map_err(NotInstalled::Failed)
}

/// How this copy of the app gets a new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMethod {
    /// The app downloads, verifies and installs it itself ("Install and restart"): Windows,
    /// macOS and a Linux AppImage.
    InApp,
    /// Installed from a `.deb` package: the new `.deb` is installed with the package manager.
    Deb,
    /// Installed from an `.rpm` package: the new `.rpm` is installed with the package manager.
    Rpm,
    /// A Linux binary that is none of those: the new version is downloaded by hand.
    ReleasesPage,
}

/// Decides how a copy of the app is updated. `bundle` is the bundle type Tauri's bundler
/// patched into this binary (`None` when it was built without bundling); `appimage` says
/// whether the AppImage runtime started it (`APPIMAGE` names an existing file).
///
/// On Linux the updater plugin writes the new AppImage over `APPIMAGE`, or over the running
/// executable when that is unset, for any bundle type it does not know: only a binary that is
/// both bundled as an AppImage and running as one may replace itself. Other systems are not
/// changed: their installers are always ones the plugin can run.
fn update_method(linux: bool, bundle: Option<BundleType>, appimage: bool) -> UpdateMethod {
    if !linux {
        return UpdateMethod::InApp;
    }
    match bundle {
        Some(BundleType::AppImage) if appimage => UpdateMethod::InApp,
        Some(BundleType::Deb) => UpdateMethod::Deb,
        Some(BundleType::Rpm) => UpdateMethod::Rpm,
        _ => UpdateMethod::ReleasesPage,
    }
}

/// Why `update_install` refuses an install it cannot replace, or `None` when it can.
fn refusal(method: UpdateMethod) -> Option<String> {
    let how = "download the new version from the releases page";
    match method {
        UpdateMethod::InApp => None,
        UpdateMethod::Deb => Some(format!(
            "this copy of SpelaionDB was installed from a .deb package, so the app does not \
             replace it: {how} and install the .deb with your package manager"
        )),
        UpdateMethod::Rpm => Some(format!(
            "this copy of SpelaionDB was installed from an .rpm package, so the app does not \
             replace it: {how} and install the .rpm with your package manager"
        )),
        UpdateMethod::ReleasesPage => Some(format!(
            "this copy of SpelaionDB is not an AppImage or a package, so the app cannot \
             replace it: {how}"
        )),
    }
}

/// Whether the AppImage runtime started this process: Tauri reads `APPIMAGE` at startup,
/// and it must name an existing file by an absolute path.
fn running_as_appimage(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    {
        app.env().appimage.is_some_and(|path| {
            let path = std::path::Path::new(&path);
            path.is_absolute() && path.is_file()
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        false
    }
}

fn this_install(app: &AppHandle) -> UpdateMethod {
    update_method(
        cfg!(target_os = "linux"),
        tauri::utils::platform::bundle_type(),
        running_as_appimage(app),
    )
}

#[command]
pub async fn update_check(
    app: AppHandle,
    pending: State<'_, PendingUpdate>,
    state: State<'_, crate::AppState>,
) -> CmdResult<UpdateStatus> {
    if std::env::var_os(SWITCH_OFF).is_some() {
        return Ok(pending.switched_off());
    }
    // A download is running: what is known, without checking again.
    if pending.downloading() {
        return Ok(pending.status());
    }
    // The plugin catalogue is read with the app's updates (ADR-055, point 7), under the core's
    // rule (`fetch::updates_allowed`), without holding this check up.
    crate::plugins::refresh_in_background(app.clone());
    let checked = async {
        let endpoint = ENDPOINT.parse().map_err(|e| format!("{ENDPOINT}: {e}"))?;
        let ending = app.clone();
        app.updater_builder()
            // Windows ends the app here, without `RunEvent::Exit`: what the tabs keep in a
            // second is written now (SDB-813). The rest is what the plugin does by itself.
            .on_before_exit(move || {
                let tabs = ending.state::<crate::AppState>().tabs.clone();
                keep_before_end(tabs.flush());
                ending.cleanup_before_exit();
            })
            .endpoints(vec![endpoint])
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    // A check that fails goes to the app log too (SDB-537); the page is told as before.
    let update = checked.inspect_err(|e| {
        state.log(
            spelaion_core::LogLevel::Warning,
            &format!("could not check for updates: {e}"),
        );
    })?;
    // Only an update this copy can install is kept for `update_install` (`UpdateState`).
    let found = update.map(|update| {
        let found = Found {
            version: update.version.clone(),
            current_version: update.current_version.clone(),
            notes: update.body.clone(),
        };
        (update, found)
    });
    Ok(pending.checked(found, this_install(&app)))
}

/// What the page shows about updates now (SDB-377).
#[command]
pub async fn update_status(pending: State<'_, PendingUpdate>) -> CmdResult<UpdateStatus> {
    Ok(pending.status())
}

/// Downloads and installs the update the last check found, then restarts the app. Open tabs
/// come back with their SQL, not executed (AGENTS.md). Refused for an install the app cannot
/// replace (see `update_method`), whatever the web view asks. The download's progress goes to
/// the page (`UpdateChanged`); when it fails, the update stays to be installed again (SDB-377).
/// Nothing is installed while another copy of the app runs (SDB-806), nor until the main window
/// asked what would be lost (SDB-809); it returns when the person chose to go on working.
#[command]
pub async fn update_install(
    app: AppHandle,
    pending: State<'_, PendingUpdate>,
    this: State<'_, ThisCopy>,
    question: State<'_, InstallQuestion>,
    state: State<'_, crate::AppState>,
) -> CmdResult<()> {
    if let Some(reason) = refusal(this_install(&app)) {
        return Err(reason);
    }
    let changed = |status| {
        let _ = UpdateChanged { status }.emit(&app);
    };
    let ended = crate::update_state::install(
        &pending,
        |update, progress| async {
            // Asked again to install it, since one may open meanwhile: this is only to say it
            // before the download.
            drop(this.alone()?);
            let installer = update
                .download(progress, || {})
                .await
                .map_err(|e| NotInstalled::Failed(e.to_string()))?;
            let windows = || {
                app.webview_windows()
                    .into_values()
                    .filter(|window| window.is_visible().unwrap_or(true))
                    .collect()
            };
            let asked = question.ask(|| ask_main_window(&app));
            // On Windows this ends the app, and its installer starts the new version. The
            // signature is checked once more.
            install_alone(&this, &state.quit, asked, windows, move || {
                update.install(&installer).map_err(|e| e.to_string())
            })
            .await
        },
        &changed,
    )
    .await?;
    match ended {
        Ended::Installed => app.restart(),
        Ended::Declined => Ok(()),
    }
}

/// The main window's answer to [`InstallRequested`]: `install` when nothing would be lost, or the
/// person accepted losing it.
#[command]
pub async fn update_answer(
    install: bool,
    window: tauri::Window,
    question: State<'_, InstallQuestion>,
) -> CmdResult<()> {
    question.answer_from(window.label(), install)
}

/// Opens the latest release's page in the system's browser, for an install that is updated by
/// hand or by the package manager. Only that fixed address can be opened.
#[command]
pub fn update_open_releases_page() -> CmdResult<()> {
    open_in_browser(RELEASES_PAGE)
}

#[cfg(target_os = "linux")]
fn open_in_browser(url: &str) -> CmdResult<()> {
    let mut child = std::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run xdg-open: {e}; the page is {url}"))?;
    // xdg-open may stay with the browser it started: reap it without waiting here.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Only Linux installs are sent to the releases page (`update_method`).
#[cfg(not(target_os = "linux"))]
fn open_in_browser(url: &str) -> CmdResult<()> {
    Err(format!("open {url} in a browser"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::app_lifecycle::CloseDecision;

    struct Window(Arc<AtomicBool>);

    impl Hidden for Window {
        fn show_again(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// A copy of this very program, seen by the others in `folder`.
    fn copy(folder: &std::path::Path) -> ThisCopy {
        ThisCopy(Some(
            Running::new(folder, &std::env::current_exe().unwrap()).unwrap(),
        ))
    }

    /// Installs with `outcome`; whether it ran, what closing the app got meanwhile, whether the
    /// window was shown again, and how it ended.
    async fn try_to_install(
        this: &ThisCopy,
        quit: &Arc<Quit>,
        outcome: Result<(), String>,
    ) -> (Option<CloseDecision>, bool, Result<(), NotInstalled>) {
        let shown = Arc::new(AtomicBool::new(false));
        let meanwhile = Arc::new(std::sync::Mutex::new(None));
        let (asked, heard) = (quit.clone(), meanwhile.clone());
        let ended = install_alone(
            this,
            quit,
            async { Ok(()) },
            || vec![Window(shown.clone())],
            move || {
                *heard.lock().unwrap() = Some(asked.close_requested(true));
                outcome
            },
        )
        .await;
        let meanwhile = *meanwhile.lock().unwrap();
        (meanwhile, shown.load(Ordering::SeqCst), ended)
    }

    #[tokio::test]
    async fn an_update_installs_nothing_while_another_copy_is_open() {
        let folder = std::env::temp_dir().join(format!("spelaion-copies-{}", std::process::id()));
        let quit = Arc::new(Quit::default());
        let (one, other) = (copy(&folder), copy(&folder));
        let (ran, _, ended) = try_to_install(&one, &quit, Ok(())).await;
        assert_eq!(ran, None, "the installer never starts");
        assert_eq!(ended, Err(NotInstalled::OtherCopyOpen));
        drop(other);
        let (ran, _, ended) = try_to_install(&one, &quit, Ok(())).await;
        assert_eq!(ran, Some(CloseDecision::Stay), "no window closes meanwhile");
        assert_eq!(ended, Ok(()));
        drop(one);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Installs once the person answers `answers`, which gets the question; whether the
    /// installer ran, and how it ended.
    async fn asked_first(
        this: &ThisCopy,
        quit: &Quit,
        answers: impl FnOnce(&InstallQuestion),
    ) -> (bool, Result<(), NotInstalled>) {
        let question = InstallQuestion::default();
        let ran = Arc::new(AtomicBool::new(false));
        let runs = ran.clone();
        let asked = question.ask(|| {
            answers(&question);
            Ok(())
        });
        let none = Vec::<Window>::new;
        let ended = install_alone(this, quit, asked, none, move || {
            runs.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
        (ran.load(Ordering::SeqCst), ended)
    }

    /// SDB-809: it closed the app whatever was open in it.
    #[tokio::test]
    async fn an_update_is_installed_only_once_the_person_agreed() {
        let quit = Quit::default();
        let this = ThisCopy(None);
        let (ran, ended) = asked_first(&this, &quit, |question| question.answer(false)).await;
        assert!(!ran, "the installer never starts");
        assert_eq!(ended, Err(NotInstalled::Declined));
        assert_eq!(
            quit.close_requested(false),
            CloseDecision::AskTheUi,
            "and the app closes as before"
        );
        quit.cancelled();
        let (ran, ended) = asked_first(&this, &quit, |question| question.answer(true)).await;
        assert!(ran);
        assert_eq!(ended, Ok(()));
        // A page that is asked nothing answers nothing.
        InstallQuestion::default().answer(true);
    }

    /// SDB-813: the update stayed downloading until the app was started again.
    #[tokio::test]
    async fn a_page_that_loads_again_while_it_asks_installs_nothing() {
        let quit = Quit::default();
        let this = ThisCopy(None);
        let reloaded = asked_first(&this, &quit, |question| {
            let windows = crate::windows::Windows::new();
            // Another window's page is not the one that asks.
            crate::windows::page_starts(&windows, question, "w1");
            assert!(question.pending().is_some());
            crate::windows::page_starts(&windows, question, crate::windows::MAIN);
        });
        // With nobody to answer it would wait for ever.
        let reloaded = tokio::time::timeout(Duration::from_secs(10), reloaded)
            .await
            .expect("the page that started again answers");
        assert_eq!(reloaded, (false, Err(NotInstalled::Declined)));
    }

    /// SDB-816: the question was sent before the page listened, and nobody answered it.
    #[tokio::test]
    async fn a_page_that_listens_late_learns_that_it_is_asked() {
        let quit = Quit::default();
        let this = ThisCopy(None);
        assert!(!InstallQuestion::default().waits_for(crate::windows::MAIN));
        let late = asked_first(&this, &quit, |question| {
            assert!(!question.waits_for("w1"), "only the main window answers");
            assert!(question.waits_for(crate::windows::MAIN));
            question.answer(true);
            assert!(!question.waits_for(crate::windows::MAIN), "answered once");
        })
        .await;
        assert_eq!(late, (true, Ok(())));
    }

    /// SDB-816: on Windows the installer ends the app with no other chance to write the tabs.
    #[test]
    fn the_tabs_are_written_before_the_installer_ends_the_app() {
        let written = AtomicBool::new(false);
        keep_before_end(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            written.store(true, Ordering::SeqCst);
        });
        assert!(written.load(Ordering::SeqCst), "written first");
    }

    /// A disk that does not answer: the app hung after "Quit anyway" (SDB-820).
    #[test]
    fn tabs_that_are_never_written_do_not_keep_the_app_from_ending() {
        let started = std::time::Instant::now();
        keep_within(Duration::from_millis(50), std::future::pending::<()>());
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(50), "{waited:?}");
        assert!(waited < KEEP_WAIT, "{waited:?}");
    }

    #[tokio::test]
    async fn only_the_main_window_answers() {
        let quit = Quit::default();
        let this = ThisCopy(None);
        let (ran, ended) = asked_first(&this, &quit, |question| {
            assert!(question.answer_from("w1", true).is_err());
            assert!(question.pending().is_some(), "it still waits");
            question.answer_from(crate::windows::MAIN, false).unwrap();
        })
        .await;
        assert!(!ran);
        assert_eq!(ended, Err(NotInstalled::Declined));
    }

    #[tokio::test]
    async fn a_copy_opened_while_the_person_answered_is_not_closed() {
        let folder = std::env::temp_dir().join(format!("spelaion-asked-{}", std::process::id()));
        let quit = Quit::default();
        let this = copy(&folder);
        let mut other = None;
        let (ran, ended) = asked_first(&this, &quit, |question| {
            other = Some(copy(&folder));
            question.answer(true);
        })
        .await;
        assert!(!ran);
        assert_eq!(ended, Err(NotInstalled::OtherCopyOpen));
        drop((this, other));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test]
    async fn an_installer_that_does_not_start_leaves_the_windows_in_sight() {
        let quit = Arc::new(Quit::default());
        let failed = Err("the installer did not start".to_string());
        let (_, shown, ended) = try_to_install(&ThisCopy(None), &quit, failed).await;
        assert!(shown);
        assert!(matches!(ended, Err(NotInstalled::Failed(why)) if why.contains("did not start")));
        assert_eq!(
            quit.close_requested(true),
            CloseDecision::Close,
            "and the app closes as before"
        );
    }

    #[tokio::test]
    async fn an_installer_that_panics_leaves_the_windows_in_sight() {
        let quit = Quit::default();
        let shown = Arc::new(AtomicBool::new(false));
        let windows = vec![Window(shown.clone())];
        let ended = install_alone(
            &ThisCopy(None),
            &quit,
            async { Ok(()) },
            || windows,
            || panic!("on purpose"),
        )
        .await;
        assert!(ended.is_err() && shown.load(Ordering::SeqCst));
    }

    const ALL: [Option<BundleType>; 8] = [
        None,
        Some(BundleType::Deb),
        Some(BundleType::Rpm),
        Some(BundleType::AppImage),
        Some(BundleType::Msi),
        Some(BundleType::Nsis),
        Some(BundleType::App),
        Some(BundleType::Dmg),
    ];

    #[test]
    fn only_an_appimage_running_as_one_replaces_itself_on_linux() {
        for bundle in ALL {
            for appimage in [false, true] {
                let method = update_method(true, bundle.clone(), appimage);
                let expected = bundle == Some(BundleType::AppImage) && appimage;
                assert_eq!(
                    method == UpdateMethod::InApp,
                    expected,
                    "{bundle:?}, APPIMAGE set: {appimage}"
                );
            }
        }
    }

    #[test]
    fn packages_go_to_their_package_manager_whatever_appimage_says() {
        for appimage in [false, true] {
            assert_eq!(
                update_method(true, Some(BundleType::Deb), appimage),
                UpdateMethod::Deb
            );
            assert_eq!(
                update_method(true, Some(BundleType::Rpm), appimage),
                UpdateMethod::Rpm
            );
        }
    }

    #[test]
    fn a_plain_or_extracted_binary_is_sent_to_the_releases_page() {
        // `tauri build --no-bundle`, a tarball, or a distribution's own package: no bundle type,
        // even when something exported `APPIMAGE`.
        assert_eq!(update_method(true, None, false), UpdateMethod::ReleasesPage);
        assert_eq!(update_method(true, None, true), UpdateMethod::ReleasesPage);
        // An AppImage's binary run outside its runtime (`--appimage-extract`).
        assert_eq!(
            update_method(true, Some(BundleType::AppImage), false),
            UpdateMethod::ReleasesPage
        );
    }

    #[test]
    fn other_systems_keep_updating_in_the_app() {
        for bundle in ALL {
            for appimage in [false, true] {
                assert_eq!(
                    update_method(false, bundle.clone(), appimage),
                    UpdateMethod::InApp
                );
            }
        }
    }

    #[test]
    fn install_is_refused_unless_the_app_can_replace_itself() {
        assert_eq!(refusal(UpdateMethod::InApp), None);
        let deb = refusal(UpdateMethod::Deb).unwrap();
        assert!(
            deb.contains(".deb") && deb.contains("package manager"),
            "{deb}"
        );
        let rpm = refusal(UpdateMethod::Rpm).unwrap();
        assert!(
            rpm.contains(".rpm") && rpm.contains("package manager"),
            "{rpm}"
        );
        let plain = refusal(UpdateMethod::ReleasesPage).unwrap();
        assert!(plain.contains("releases page"), "{plain}");
    }

    #[test]
    fn the_method_reaches_the_web_view_in_camel_case() {
        let status = UpdateStatus::Available {
            version: "0.8.0".into(),
            current_version: "0.7.99".into(),
            notes: None,
            method: UpdateMethod::ReleasesPage,
            install: crate::update_state::InstallStatus::Ready,
        };
        let json = serde_json::to_value(status).unwrap();
        assert_eq!(json["kind"], "available");
        assert_eq!(json["method"], "releasesPage");
        assert_eq!(serde_json::to_value(UpdateMethod::InApp).unwrap(), "inApp");
    }
}
