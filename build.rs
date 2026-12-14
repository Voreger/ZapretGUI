fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile Slint UI");

    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    embed_resource::compile("app.rc", embed_resource::NONE);
}
