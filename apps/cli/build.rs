//! Links the Visual C++ runtime into `spelaiondb.exe` (SDB-803). A new Windows does not have its
//! DLLs, and without them the program does not start. Tauri does the same, with the same crate,
//! to the app. It only adds arguments to this package's links, and nothing outside MSVC;
//! `tests/runtime.rs` checks the program.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    static_vcruntime::metabuild();
}
