fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo::rustc-link-search=native={manifest_dir}/lib/x64");
        println!("cargo::rustc-link-lib=PCANBasic");
    }
}
