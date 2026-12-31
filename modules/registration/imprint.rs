use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../native/AnyaAppearance.h");
    let artwork = "../../artwork";
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=native/panel.m");
        cc::Build::new()
            .file("native/panel.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-mmacosx-version-min=26.0")
            .compile("registration_panel");
        for framework in ["AppKit", "Carbon", "CoreText", "AVFoundation"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    println!("cargo:rerun-if-changed={artwork}/anya.png");
    println!("cargo:rerun-if-changed={artwork}/anya.ico");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let logo = image::open(format!("{artwork}/anya.png"))
        .expect("read Anya mark")
        .into_rgba8();
    fs::write(out.join("logo.rgba"), logo.as_raw()).expect("write embedded mark");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && cfg!(windows) {
        winresource::WindowsResource::new()
            .set_icon(&format!("{artwork}/anya.ico"))
            .set("ProductName", "Anya")
            .set("FileDescription", "Anya")
            .compile()
            .expect("embed Windows application resources");
    }
}
