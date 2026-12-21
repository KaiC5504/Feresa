use std::path::Path;

fn main() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/protocol");
    feresa_protocol::write_bindings(&dir)
}
