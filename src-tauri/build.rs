fn main() {
    tauri_build::build();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=native/macos/SanceNative.h");
        let mut build = cc::Build::new();
        for unit in [
            "Capture",
            "Overlay",
            "Recording",
            "PinPanel",
            "Recognition",
            "System",
        ] {
            let path = format!("native/macos/{unit}.m");
            println!("cargo:rerun-if-changed={path}");
            build.file(path);
        }
        build
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-mmacosx-version-min=15.0")
            .compile("sance_native");
        for framework in [
            "AppKit",
            "Foundation",
            "CoreGraphics",
            "CoreImage",
            "CoreFoundation",
            "ScreenCaptureKit",
            "AVFoundation",
            "VideoToolbox",
            "CoreMedia",
            "CoreVideo",
            "ApplicationServices",
            "Vision",
            "ImageIO",
            "QuartzCore",
            "Security",
            "UniformTypeIdentifiers",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
