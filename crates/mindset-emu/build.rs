//! Give the Windows program its icon (see packaging/make_icon.py).
fn main() {
    let res = "../../packaging/mindset.res";
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={res}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins={dir}/{res}");
    }
}
