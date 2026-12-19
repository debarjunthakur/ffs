fn main() {
    println!("cargo:rerun-if-changed=public/ffs.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new().set_icon("public/ffs.ico").compile().expect("the icon");
    }
}
