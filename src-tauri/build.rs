fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=native/video_macos.m");
        cc::Build::new()
            .file("native/video_macos.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("phonecam_video");
        for framework in [
            "AppKit",
            "Foundation",
            "CoreMedia",
            "CoreVideo",
            "VideoToolbox",
            "CoreMediaIO",
            "IOSurface",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    tauri_build::build()
}
