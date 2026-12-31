fn main() {
    println!("cargo:rerun-if-changed=../../native/AnyaAppearance.h");
    println!("cargo:rerun-if-changed=native/bed.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/bed.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-mmacosx-version-min=26.0")
            .compile("platen_bed");
        for name in [
            "AppKit",
            "ApplicationServices",
            "CoreGraphics",
            "QuartzCore",
            "ScreenCaptureKit",
            "Vision",
        ] {
            println!("cargo:rustc-link-lib=framework={name}");
        }
    }
}
