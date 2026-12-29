//! Gives `rsim.exe` its icon.

fn main() {
    const ICON: &str = "assets/icon.ico";
    println!("cargo::rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon(ICON)
            .set("ProductName", "RemoteSimulator")
            .set("FileDescription", "RemoteSimulator")
            .compile()
            .expect("could not add the icon to the program");
    }
}
