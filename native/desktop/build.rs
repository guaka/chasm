use std::process::Command;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=camera.m");
        println!("cargo:rerun-if-changed=drop_position.m");
        cc::Build::new()
            .file("drop_position.m")
            .file("camera.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("chasm_camera");
        for framework in [
            "Foundation",
            "AppKit",
            "AVFoundation",
            "CoreMedia",
            "CoreVideo",
            "Accelerate",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rustc-link-lib=objc");
    }
    // Include edits to the other crates that get linked into the desktop app.
    for package in [".", "../audio", "../engine", "../library", "../midi"] {
        println!("cargo:rerun-if-changed={package}/src");
        println!("cargo:rerun-if-changed={package}/Cargo.toml");
    }
    for path in ["build.rs", "Chasm.png", "../Cargo.toml", "../Cargo.lock"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let output = if cfg!(windows) {
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "Get-Date -Format 'yyyy-MM-dd HH:mm'",
            ])
            .output()
    } else {
        Command::new("date").arg("+%Y-%m-%d %H:%M").output()
    }
    .expect("read local build time");
    assert!(output.status.success(), "could not read local build time");
    let time = String::from_utf8(output.stdout).expect("build time is UTF-8");
    println!("cargo:rustc-env=CHASM_BUILD_TIME={}", time.trim());
}
