//! Build-script support shared by every crate that compiles Objective-C from this directory.
//!
//! Each crate's `build.rs` includes this file with `#[path]` and calls [`compile`] with the
//! sources it owns, so a crate's tests link only the native code the crate needs.
//!
//! Test hooks. The Objective-C sources contain a few test-only trust hooks (a loopback
//! certificate authority that scripted runs may add). They are compiled in only when
//! `GUST_TEST_HOOKS` is 1, which this file defines for debug and test profiles and for builds
//! with the `test-hooks` cargo feature. A release build without that feature ignores them.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A static library built from Objective-C sources under `platform/macos`.
pub struct Library<'a> {
    /// Library name without the `lib` prefix, for example `gust_net_native`.
    pub name: &'a str,
    /// Source files relative to `platform/macos`.
    pub sources: &'a [&'a str],
    /// Apple frameworks the sources use.
    pub frameworks: &'a [&'a str],
    /// Whether to link the system zlib.
    pub zlib: bool,
}

fn run(command: &mut Command) {
    let status = command.status().expect("start macOS toolchain command");
    assert!(
        status.success(),
        "macOS toolchain command failed: {command:?}"
    );
}

fn test_hooks() -> bool {
    env::var("PROFILE").as_deref() == Ok("debug")
        || env::var_os("CARGO_FEATURE_TEST_HOOKS").is_some()
}

/// Compiles `library.sources`, archives them and emits the cargo link directives.
pub fn compile(library: &Library) {
    let target = env::var("TARGET").expect("Cargo always sets TARGET");
    let arch = match target.as_str() {
        "aarch64-apple-darwin" => "arm64",
        "x86_64-apple-darwin" => "x86_64",
        _ => panic!("Gust currently builds for macOS"),
    };
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets it"));
    let root = manifest.join("../../platform/macos");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo always sets OUT_DIR"));
    let hooks = if test_hooks() {
        "-DGUST_TEST_HOOKS=1"
    } else {
        "-DGUST_TEST_HOOKS=0"
    };

    // The headers and `.inc` files are shared, so watch the whole tree.
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_TEST_HOOKS");

    let mut objects = Vec::new();
    for source in library.sources {
        let stem = Path::new(source).file_stem().expect("native source name");
        let object = output.join(stem).with_extension("o");
        run(Command::new("xcrun")
            .args(["--sdk", "macosx", "clang", "-arch", arch])
            .args(["-fobjc-arc", "-fblocks", "-O2", "-Wall", "-Wextra", hooks])
            .arg("-I")
            .arg(&root)
            .arg("-c")
            .arg(root.join(source))
            .arg("-o")
            .arg(&object));
        objects.push(object);
    }

    run(Command::new("xcrun")
        .args(["--sdk", "macosx", "libtool", "-static", "-o"])
        .arg(output.join(format!("lib{}.a", library.name)))
        .args(objects));
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static={}", library.name);
    if library.zlib {
        println!("cargo:rustc-link-lib=z");
    }
    for framework in library.frameworks {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
