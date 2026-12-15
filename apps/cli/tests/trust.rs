//! `spelaiondb trust` (ADR-022, ADR-076 point 7): the real binary prints what the repository's
//! files can start before it trusts them, read as written.

use std::path::PathBuf;
use std::process::Command;

struct Dirs(PathBuf);

impl Dirs {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("spelaion-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo/.spelaion/connections")).unwrap();
        std::fs::create_dir_all(dir.join("user")).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.0.join("repo").join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn trust(&self) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_spelaiondb"))
            .arg("trust")
            .arg(self.0.join("repo"))
            .env("SPELAION_USER_DIR", self.0.join("user"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn trust_prints_what_the_files_can_start_before_trusting() {
    let dirs = Dirs::new("programs");
    dirs.write(
        ".spelaion/connections/orders.toml",
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nport = 5432\ndatabase = \"app\"\n\
         user = \"app\"\npassword = { secret = \"cmd:pass show ${env:HOME}\" }\n",
    );
    dirs.write(
        ".spelaion/tunnels/ssm.toml",
        "schema_version = 1\n\n[ssm]\ntarget = \"i-0123456789abcdef0\"\n",
    );
    dirs.write(
        ".spelaion/tunnels/broken.toml",
        "schema_version = 1\nnope = 1\n",
    );
    let (ok, text) = dirs.trust();
    assert!(ok, "{text}");
    let listed = text
        .find("Its files can start these programs")
        .unwrap_or_else(|| panic!("{text}"));
    let trusted = text
        .find("is now trusted")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(listed < trusted, "the list comes before the trust: {text}");
    assert!(
        text.contains(
            "  .spelaion/connections/orders.toml password.secret: a shell command, for a password: cmd:pass show ${env:HOME}\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "  .spelaion/tunnels/ssm.toml ssm.aws: the AWS CLI, for an SSM session: (not set: the usual program)\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("These files could not be read")
            && text.contains("  .spelaion/tunnels/broken.toml: "),
        "{text}"
    );
    assert!(!text.contains("start no program"), "{text}");
}

#[test]
fn trust_says_when_the_files_start_no_program() {
    let dirs = Dirs::new("none");
    dirs.write(
        ".spelaion/connections/shop.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"shop.db\"\n",
    );
    let (ok, text) = dirs.trust();
    assert!(ok, "{text}");
    assert!(
        text.contains("Its connection and tunnel files start no program.\n"),
        "{text}"
    );
}
