//! `spelaiondb.exe` starts on a Windows without the Visual C++ Redistributable (SDB-803): the
//! runtime is linked into it (`build.rs`), as Tauri links it into the app. It is what AI clients
//! start as their MCP server, so without it they would have none, and Windows only says that a
//! DLL is missing.

#![cfg(all(windows, target_env = "msvc"))]

/// A program names each DLL it loads in plain ASCII, the ones it imports and the ones it asks
/// for as it runs. The Redistributable's are these, followed by a version (`VCRUNTIME140.dll`).
/// The Universal C Runtime (`api-ms-win-crt-*.dll`) is not one of them: it is part of Windows.
#[test]
fn the_program_needs_no_visual_c_runtime() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_spelaiondb")).unwrap();
    let program = program.to_ascii_lowercase();
    for name in ["vcruntime", "msvcp", "concrt"] {
        let needed = program
            .windows(name.len() + 1)
            .any(|bytes| bytes.starts_with(name.as_bytes()) && bytes[name.len()].is_ascii_digit());
        assert!(
            !needed,
            "spelaiondb.exe needs {name}*.dll, which a Windows without Visual C++ does not have: \
             see apps/cli/build.rs"
        );
    }
}
