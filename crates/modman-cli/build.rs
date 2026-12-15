// Embeds the Ferrum logo and version info into the Windows .exe.
fn main() {
    println!("cargo:rerun-if-changed=../modman-gui/assets/ferrum.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../modman-gui/assets/ferrum.ico");
        res.set("ProductName", "Ferrum Mod Manager");
        res.set("FileDescription", "Ferrum Mod Manager - command line");
        if let Err(e) = res.compile() {
            // Don't fail the build over the icon (e.g. no Windows SDK); just warn.
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}