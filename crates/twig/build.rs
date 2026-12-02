//! Embeds the app icon in the Windows executable. GPUI loads icon resource 1
//! for the window, the taskbar and Alt+Tab.

fn main() {
    println!("cargo:rerun-if-changed=resources/twig.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("resources/twig.ico")
            .compile()
            .expect("embed the app icon");
    }
}
