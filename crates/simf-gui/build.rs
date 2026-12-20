//! Puts SimF's icon in `simf-gui.exe` on Windows, for Explorer and the task bar. The
//! window sets its own icon at run time (`window_icon`), so a build without a
//! resource compiler still works: it only warns.

fn main() {
    println!("cargo::rerun-if-changed=assets/simf.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/simf.ico");
        if let Err(e) = resource.compile() {
            println!("cargo::warning=simf-gui.exe is built without its icon: {e}");
        }
    }
}
