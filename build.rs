fn main() {
    slint_build::compile("ui/main.slint").unwrap();
    // Exe icon and tray icon (resource id 1) on Windows.
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/velqit.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_resource::compile("assets/velqit.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
