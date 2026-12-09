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

    println!("cargo:rerun-if-changed=native/metal.h");
    for source in [
        "native/net.m",
        "native/downloads.m",
        "native/regex.m",
        "native/text.m",
        "native/vector.m",
        "native/metal.m",
        "native/webgl.m",
        "native/app.m",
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
    for framework in [
        "Foundation",
        "AppKit",
        "CoreGraphics",
        "CoreText",
        "ImageIO",
        "Metal",
        "QuartzCore",
        "Security",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
