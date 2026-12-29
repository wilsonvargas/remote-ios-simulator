//! Gives the launcher the same details as `rsim.exe`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set("ProductName", "RemoteSimulator")
            .set("FileDescription", "RemoteSimulator for terminals")
            .compile()
            .expect("could not add the details to the program");
    }
}
