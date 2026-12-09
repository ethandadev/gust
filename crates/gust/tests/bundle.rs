//! Checks on the files that make up the signed app bundle. They read the repository
//! (`platform/macos/resources` and `tools/package/package.sh`) and need no compiled code.

use std::path::{Path, PathBuf};

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn renderer_entitlements_stay_minimal() {
    let root = repository_root();
    let entitlements =
        std::fs::read_to_string(root.join("platform/macos/resources/renderer.entitlements"))
            .unwrap();
    let keys: Vec<&str> = entitlements
        .split("<key>")
        .skip(1)
        .map(|part| part.split("</key>").next().unwrap())
        .collect();
    // The renderer parses untrusted pages. It may have the sandbox and nothing else: no
    // network, no files, no JIT or unsigned memory, no disabled library validation.
    assert_eq!(keys, ["com.apple.security.app-sandbox"]);
    assert_eq!(entitlements.matches("<true/>").count(), 1);
    assert!(!entitlements.contains("<false/>"));

    // Only the renderer gets entitlements, and the signing flags keep the hardened runtime.
    let script = std::fs::read_to_string(root.join("tools/package/package.sh")).unwrap();
    let signs: Vec<&str> = script
        .lines()
        .filter(|line| line.contains("codesign --force"))
        .collect();
    assert_eq!(signs.len(), 2, "{signs:?}");
    assert!(signs.iter().all(|line| line.contains("--options runtime")));
    assert_eq!(
        signs
            .iter()
            .filter(|line| line.contains("--entitlements"))
            .count(),
        1
    );
    assert!(signs[0].contains("renderer.entitlements") && signs[0].contains("$helper"));
    let renderer_info =
        std::fs::read_to_string(root.join("platform/macos/resources/Renderer-Info.plist")).unwrap();
    assert!(!renderer_info.contains("NSAppTransportSecurity"));
    let app_info =
        std::fs::read_to_string(root.join("platform/macos/resources/Info.plist")).unwrap();
    assert!(
        !app_info.contains("NSAppTransportSecurity"),
        "ATS must not be relaxed"
    );
}
