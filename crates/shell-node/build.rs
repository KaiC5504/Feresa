fn main() {
    napi_build::setup();
    // The same code gives the same bytes, without the time of the build in them: an update tells by
    // them whether the window's own program changed.
    println!("cargo:rustc-cdylib-link-arg=/Brepro");
}
