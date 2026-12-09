#[path = "../../platform/macos/build_support.rs"]
mod build_support;

fn main() {
    // Text shaping and rasterization (Core Text, Core Graphics, zlib PNG output) and the
    // offscreen Metal surface behind WebGL. The window and network code live in other crates.
    build_support::compile(&build_support::Library {
        name: "gust_render_native",
        sources: &[
            "graphics/text.m",
            "graphics/boxes.m",
            "graphics/vector.m",
            "graphics/webgl.m",
        ],
        frameworks: &["Foundation", "CoreGraphics", "CoreText", "ImageIO", "Metal"],
        zlib: true,
    });
}
