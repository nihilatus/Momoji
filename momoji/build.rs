use std::env;
use std::path::PathBuf;

fn main() {
    if env::var_os("CARGO_FEATURE_LEGACY_FBINK").is_none() {
        return;
    }

    println!("cargo:rerun-if-changed=c_shim/kdp_shim.h");
    println!("cargo:rerun-if-changed=c_shim/fbink_shim.c");
    println!("cargo:rerun-if-env-changed=FBINK_DIR");

    let mut build = cc::Build::new();
    build.file("c_shim/fbink_shim.c");

    if let Ok(fbink_dir) = env::var("FBINK_DIR") {
        let dir = PathBuf::from(&fbink_dir);
        let eink_dir = dir.join("eink");
        build.include(&dir);
        build.include(&eink_dir);
        println!(
            "cargo:rerun-if-changed={}",
            eink_dir.join("mtk-kobo.h").display()
        );
        build.define("FBINK_FOR_KOBO", None);
        build.compile("fbink_shim");

        // Link static libfbink.a produced by `make KOBO=1 static`
        let release_dir = dir.join("Release");
        if release_dir.exists() {
            println!("cargo:rustc-link-search=native={}", release_dir.display());
        }
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=fbink");

        // Link static libi2c.a staged by FBInk for Kobo MTK/Sunxi builds
        let i2c_lib_dir = dir.join("libi2c-staged").join("lib");
        if i2c_lib_dir.exists() {
            println!("cargo:rustc-link-search=native={}", i2c_lib_dir.display());
            println!("cargo:rustc-link-lib=static=i2c");
        }
        println!("cargo:rustc-link-lib=m");
    } else {
        // Keep host tests for the compatibility backend independent of the Kobo SDK.
        build.define("KDP_MOCK_FBINK", "1");
        build.compile("fbink_shim");
    }
}
