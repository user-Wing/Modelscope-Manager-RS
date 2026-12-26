fn main() {
    println!("cargo:rerun-if-changed=assets/manager.ico");
    println!("cargo:rerun-if-changed=manager.rc");
    embed_resource::compile("manager.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
