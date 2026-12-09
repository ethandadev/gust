#[path = "../../platform/macos/build_support.rs"]
mod build_support;

fn main() {
    build_support::compile(&build_support::Library {
        name: "gust_apple",
        sources: &[
            "regex/regex.m",
            "graphics/metal.m",
            "window/chrome.m",
            "media/media.m",
            "net/modules.m",
            "net/page-socket.m",
            "window/app.m",
        ],
        frameworks: &[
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
        ],
        zlib: true,
    });
}
