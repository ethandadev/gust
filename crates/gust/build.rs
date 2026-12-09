#[path = "../../platform/macos/build_support.rs"]
mod build_support;

fn main() {
    build_support::compile(&build_support::Library {
        name: "gust_apple",
        sources: &[
            "net/net.m",
            "net/downloads.m",
            "regex/regex.m",
            "graphics/text.m",
            "graphics/boxes.m",
            "graphics/vector.m",
            "graphics/metal.m",
            "graphics/webgl.m",
            "window/chrome.m",
            "media/media.m",
            "net/modules.m",
            "net/page-socket.m",
            "net/socket.m",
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
