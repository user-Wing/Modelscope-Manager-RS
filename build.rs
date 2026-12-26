fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/manager.ico");
    println!("cargo:rerun-if-changed=manager.rc");
    embed_resource::compile("manager.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
