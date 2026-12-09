use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(command: &mut Command) {
    let status = command.status().expect("start macOS toolchain command");
    assert!(
        status.success(),
        "macOS toolchain command failed: {command:?}"
    );
}

fn main() {
    let target = env::var("TARGET").expect("Cargo always sets TARGET");
    let arch = match target.as_str() {
        "aarch64-apple-darwin" => "arm64",
        "x86_64-apple-darwin" => "x86_64",
        _ => panic!("Gust currently builds for macOS"),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo always sets OUT_DIR"));
    let mut objects = Vec::new();

    println!("cargo:rerun-if-changed=platform/macos");
    for source in [
        "platform/macos/net/net.m",
        "platform/macos/net/downloads.m",
        "platform/macos/regex/regex.m",
        "platform/macos/graphics/text.m",
        "platform/macos/graphics/boxes.m",
        "platform/macos/graphics/vector.m",
        "platform/macos/graphics/metal.m",
        "platform/macos/graphics/webgl.m",
        "platform/macos/window/chrome.m",
        "platform/macos/media/media.m",
        "platform/macos/net/modules.m",
        "platform/macos/net/page-socket.m",
        "platform/macos/net/socket.m",
        "platform/macos/window/app.m",
    ] {
        println!("cargo:rerun-if-changed={source}");
        let stem = Path::new(source).file_stem().expect("native source name");
        let object = output.join(stem).with_extension("o");
        run(Command::new("xcrun")
            .args(["--sdk", "macosx", "clang", "-arch", arch])
            .args([
                "-fobjc-arc",
                "-fblocks",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Iplatform/macos",
                "-c",
                source,
                "-o",
            ])
            .arg(&object));
        objects.push(object);
    }

    run(Command::new("xcrun")
        .args(["--sdk", "macosx", "libtool", "-static", "-o"])
        .arg(output.join("libgust_apple.a"))
        .args(objects));
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=gust_apple");
    println!("cargo:rustc-link-lib=z");
    for framework in [
        "Foundation",
        "AppKit",
        "AVFoundation",
        "AVKit",
        "CoreGraphics",
        "CoreMedia",
        "CoreText",
        "CoreVideo",
        "ImageIO",
        "Metal",
        "QuartzCore",
        "Security",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
