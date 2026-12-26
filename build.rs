fn main() {
    // Embed the program icon in fastmixer.exe on Windows builds.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=windows/app.rc");
        println!("cargo:rerun-if-changed=windows/app.ico");
        embed_resource::compile("windows/app.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
