//! Windows: the program file carries its icon and its name, version and publisher (shown by
//! Explorer, the task bar and the list of installed programs).

fn main() {
    println!("cargo:rerun-if-changed=windows/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("windows/icon.ico");
        res.set("ProductName", "OSULZER Connect");
        res.set("FileDescription", "OSULZER Connect");
        res.set("CompanyName", "OSULZER");
        res.set("LegalCopyright", "OSULZER");
        res.compile().expect("the Windows resources (icon, version) could not be built");
    }
}
