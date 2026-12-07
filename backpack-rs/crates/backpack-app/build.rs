//! Embeds the app icon in the Windows executable (Explorer, taskbar,
//! shortcuts). The window icon at runtime comes from `assets/icon.png`.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.compile().expect("embed the Windows icon");
    }
}
