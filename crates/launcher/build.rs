fn main() {
    println!("cargo::rerun-if-env-changed=FERESA_WINDOW");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let icon = "../../apps/desktop/src-tauri/icons/icon.ico";
        println!("cargo::rerun-if-changed={icon}");
        let mut about = tauri_winres::WindowsResource::new();
        about
            .set_icon(icon)
            .set("ProductName", "Feresa")
            .set("FileDescription", "Feresa");
        about
            .compile()
            .expect("the icon and name could not be added");
    }
}
