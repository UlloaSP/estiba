fn main() {
    println!("cargo:rerun-if-changed=assets/logo/estiba.rc");
    println!("cargo:rerun-if-changed=assets/logo/estiba.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/logo/estiba.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the icon resource should compile");
    }
}
