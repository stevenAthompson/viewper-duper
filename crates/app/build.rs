//! Gives the program its icon and version details in Explorer.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set("ProductName", "Viewper Duper").set("FileDescription", "Viewper Duper").set("CompanyName", "Infinidim Enterprises LLC").set("LegalCopyright", "Copyright 2026 Infinidim Enterprises LLC. GPL-3.0-or-later");
    r.compile().expect("the Windows SDK is needed for the program icon");
}
