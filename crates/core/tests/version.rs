#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::process::Command;

use feresa_core::store::migrations::MIGRATIONS;
use feresa_protocol::PROTOCOL_VERSION;

/// `tools/update.ps1` and the window's updater read this line.
#[test]
fn the_version_line_names_protocol_schema_and_helper_range() {
    let out = Command::new(env!("CARGO_BIN_EXE_feresa-core"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let [min, max] = feresa_helper_protocol::PROTOCOL;
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!(
            "feresa-core {} (protocol {PROTOCOL_VERSION}, schema {}, helper-protocol {min}-{max})",
            env!("CARGO_PKG_VERSION"),
            MIGRATIONS.len()
        )
    );
}
