//! Icône, version et manifeste du programme Windows.
fn main() {
    println!("cargo::rerun-if-changed=windows");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("windows/passerelle.ico")
        .set_manifest_file("windows/passerelle.manifest")
        .set("ProductName", "Passerelle")
        .set("FileDescription", "Passerelle")
        .set("CompanyName", "Cyber-Lex")
        .set("LegalCopyright", "Cyber-Lex")
        .set_language(0x040c)
        .compile()
        .expect("ressources Windows");
}
