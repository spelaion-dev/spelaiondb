//! Whether the app tells a Linux keyring that only lives in memory from one that is saved
//! (SDB-228), against a real gnome-keyring. The keyring is the test's own: a D-Bus session and
//! home folders made for it, so the user's is never reached.
//!
//! `#[ignore]`d because it needs `gnome-keyring` and `dbus`; CI's Linux job runs it by name:
//! `cargo test -p spelaion-config --test config -- --ignored --exact
//! linux_keyring::a_default_keyring_only_in_memory_is_told_from_a_saved_one`.

use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use spelaion_config::{KeychainState, SecretBackend as _, SystemBackend};

/// What the test run inside the isolated session expects, set only by the test that starts it.
const EXPECTED: &str = "SPELAION_TEST_ISOLATED_KEYRING";

/// Starts gnome-keyring with a saved login keyring, waits until it answers, points the default
/// alias where `$2` says (when it says) and runs this binary's inner test.
const SESSION: &str = r#"
set -eu
printf 'spelaion-test' | gnome-keyring-daemon --unlock --components=secrets > /dev/null
service() {
  dbus-send --session --print-reply --dest=org.freedesktop.secrets /org/freedesktop/secrets \
    "org.freedesktop.Secret.Service.$@"
}
tries=0
until service ReadAlias string:default; do
  tries=$((tries + 1))
  [ "$tries" -lt 50 ] || { echo "gnome-keyring did not answer" >&2; exit 1; }
  sleep 0.2
done
if [ -n "$2" ]; then
  service SetAlias string:default "objpath:$2"
fi
exec "$1" --ignored --exact linux_keyring::inside_the_isolated_session --nocapture
"#;

fn run_isolated(name: &str, default_alias: &str, expected: &str) {
    let base = std::env::temp_dir().join(format!("spelaion-keyring-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let runtime = base.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new("dbus-run-session")
        .args(["--", "sh", "-c", SESSION, "sh"])
        .arg(std::env::current_exe().unwrap())
        .arg(default_alias)
        .env("HOME", &base)
        .env("XDG_DATA_HOME", base.join("data"))
        .env("XDG_CONFIG_HOME", base.join("config"))
        .env("XDG_CACHE_HOME", base.join("cache"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env(EXPECTED, expected)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("GNOME_KEYRING_CONTROL")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("dbus-run-session (install the dbus and gnome-keyring packages)");
    let _ = std::fs::remove_dir_all(&base);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{name}: {}\n{stdout}\n{stderr}",
        output.status
    );
}

#[test]
#[ignore = "needs gnome-keyring and dbus: CI's Linux job runs it by name"]
fn a_default_keyring_only_in_memory_is_told_from_a_saved_one() {
    let _turn = crate::serial::file_turn(module_path!());
    run_isolated("login", "", "Kept");
    run_isolated(
        "session",
        "/org/freedesktop/secrets/collection/session",
        "InMemory",
    );
}

/// The half that runs inside the isolated session; on its own it does nothing.
#[test]
#[ignore = "only a_default_keyring_only_in_memory_is_told_from_a_saved_one starts it"]
fn inside_the_isolated_session() {
    let _turn = crate::serial::file_turn(module_path!());
    let Ok(expected) = std::env::var(EXPECTED) else {
        return;
    };
    assert!(SystemBackend.keychain_available());
    let state = SystemBackend.keychain_state();
    assert_ne!(state, KeychainState::Missing);
    assert_eq!(format!("{state:?}"), expected);
}
