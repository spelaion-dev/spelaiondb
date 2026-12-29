# ADR-021: Automatic updates, signed, asked for, off until there is a public source

- **Status:** Accepted
- **Date:** 2026-11-03

## Context
Each release means downloading and running the installer again. Tauri's updater plugin can
check a JSON file (`latest.json`), download the new installer, verify its signature and run
it. The repository is private, so its release assets cannot be downloaded without a
credential, and no credential may ship inside the app (a token in a binary is a published
token). The user has not chosen yet where public releases will live: this repository made
public, or a public repository that only holds releases.

## Decision
- **Tauri's updater plugin**, driven from the Rust side through our own commands
  (`update_check`, `update_install`): no updater permissions for the web view.
- **Signed updates:** every update artifact is signed with a minisign key (Tauri's
  `signer`). The public key is in `tauri.conf.json`; the private key is the repository secret
  `TAURI_SIGNING_PRIVATE_KEY` (no password: the key itself is the secret), and the user keeps
  a copy in a password manager. Losing it means installed copies can never update again;
  leaking it means anyone with the update source could ship code to every user. An update
  whose signature does not match is refused by the plugin.
- **Release artifacts:** only the release workflow builds them, with
  `src-tauri/tauri.release.conf.json` (`createUpdaterArtifacts`), so local builds need no
  key. `tauri-action` uploads the `.sig` files and `latest.json` to the release.
- **Never without the user:** the app may check at startup (a personal setting, on by
  default, in Settings → Updates) and shows a notice; downloading and installing happen only
  when the user clicks "Install and restart". After the restart nothing is re-run (AGENTS.md:
  open tabs come back with their SQL, not executed).
- **Off until there is a public source:** the list of endpoints in `src-tauri/src/update.rs`
  is empty, and with no endpoint the app says updates are not available in this build and
  never makes a request. Turning them on is one change: the URL of the public `latest.json`.
  Installs made before that change cannot update themselves; they need one manual install.
- **On since 0.4.0 (2026-11-04):** the repository is public (ADR-023), so the endpoint is
  `https://github.com/spelaion-dev/spelaiondb/releases/latest/download/latest.json`.
  GitHub's `/releases/latest` skips pre-releases, so releases are published as normal ones
  (marked "latest"); the version number (0.x) and the notes still say it is a preview.
  `SPELAION_NO_UPDATES` switches updates off for one run (tests, packaged builds updated by
  their own channel): it can only switch them off, never point them elsewhere. 0.4.0 is the
  first version that updates itself; earlier ones are installed by hand once.
- **What the updater can replace:** Windows (NSIS, run passively), macOS (`.app.tar.gz`) and
  Linux AppImage. `.deb`/`.rpm` installs are updated by their package manager, not by the app.
- **Linux decides by how the app was installed (2026-11-10):** the plugin writes an AppImage
  over the running binary for any bundle type it does not know, and runs `pkexec dpkg -i` /
  `rpm -U` for packages. So `update.rs` reads the bundle type Tauri's bundler patches into the
  binary (`tauri::utils::platform::bundle_type`) and whether the AppImage runtime started it
  (`APPIMAGE`, an existing file): only an AppImage running as one offers "Install and restart".
  A `.deb`/`.rpm` install is told to install the new package with its package manager, and any
  other binary (built with `--no-bundle`, a tarball, a distribution's own package) to download
  the new version; both get a button that opens the latest release's page (a fixed address in
  the core). `update_check` still finds the version through the signed `latest.json`, and
  `update_install` refuses those installs whatever the web view asks. Windows and macOS are
  unchanged.
- **Only in the one copy that runs (2026-12-29, SDB-806):** on Windows the installer closes
  whatever runs the program it replaces, and a passive one asks nothing. One app per personal
  folder (`instance.rs`) does not rule out another copy: a second personal folder
  (`SPELAION_USER_DIR`) is one. So nothing is downloaded or installed while another copy of the
  same installed program runs, on any system, and the app says so. Each copy holds a shared lock
  on a file of the system's user, named after the program (`running.rs`); the system frees it
  however the copy ends. While an update is being written no window closes, and an installer that
  does not start leaves the windows in sight. The `spelaiondb` CLI is still closed (SDB-648):
  the AI client starts it again.
- **Asked as quitting is (2026-12-29, SDB-809):** installing ends the app, so once the update is
  downloaded, and before anything closes, the main window asks what it asks before quitting:
  open transactions, running queries, row changes not applied and diagrams not saved, over every
  window. Going on working installs nothing and is not an error: the update stays offered. A copy
  that opened while another was installing counts as soon as that one ends its try, so the next
  try sees it.

## Alternatives
- **A token in the app to read the private releases:** a published secret. Refused.
- **Checking a private source through a server of ours:** a server to run and secure, which
  ADR-004 (no daemon) and the project's scale argue against.
- **Silent updates:** convenient, but a database client must not restart in the middle of
  someone's work. The notice and the click stay.

## Revisit if
The user picks the public source (then fill in the endpoint and update this ADR), or the app
gets Authenticode/notarization signing (then the installers stop warning on first run).
