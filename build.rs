fn main() {
    println!("cargo:rerun-if-changed=assets/open-omen-hub.ico");
    println!("cargo:rerun-if-changed=assets/open-omen-hub.manifest");
    let mut r = winresource::WindowsResource::new();
    r.set_icon_with_id("assets/open-omen-hub.ico", "1");
    r.set_manifest_file("assets/open-omen-hub.manifest");
    r.set("ProductName", "Open Omen Hub");
    r.set("FileDescription", "Open Omen Hub");
    r.set("LegalCopyright", "GPL-3.0-or-later");
    r.compile().expect("cannot embed the resources");
}
