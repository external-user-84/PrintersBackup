fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "PrintersBackup")
        .set("FileDescription", "PrintersBackup")
        .set("OriginalFilename", "PrintersBackup.exe");
    r.compile().expect("zasoby Windows (ikona, manifest)");
}
