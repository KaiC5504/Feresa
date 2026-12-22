//! What more than one of the core's test binaries needs.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The fake claude, built once for each test binary (cargo builds only this crate's programs for
/// its tests), with its chat turns and background agents quick enough for a test.
/// `FERESA_TEST_FAKE_CLAUDE` names one the same cargo run has already built.
pub fn fake_claude() -> &'static Path {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| {
        // SAFETY: every test waits here before it starts a child.
        unsafe {
            std::env::set_var("FAKE_CLAUDE_INTERVAL_MS", "100");
            std::env::set_var("FAKE_CLAUDE_TASK_MS", "3000");
        }
        if let Some(built) = std::env::var_os("FERESA_TEST_FAKE_CLAUDE") {
            let fake = PathBuf::from(built);
            assert!(
                fake.is_file() && fake.ends_with("feresa-fake-claude.exe"),
                "no fake claude at {}",
                fake.display()
            );
            return fake;
        }
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let built = Command::new(cargo)
            .args(["build", "--quiet", "-p", "feresa-agents"])
            .args(["--bin", "feresa-fake-claude"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .expect("cargo runs");
        assert!(built.success(), "building the fake claude failed");
        let fake =
            Path::new(env!("CARGO_BIN_EXE_feresa-core")).with_file_name("feresa-fake-claude.exe");
        assert!(fake.is_file(), "no fake claude at {}", fake.display());
        fake
    })
}
