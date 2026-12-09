#[path = "../../platform/macos/build_support.rs"]
mod build_support;

fn main() {
    // The HTTPS loader and cache, the WebSocket transport and the downloads manager, all on
    // Foundation networking. The window, page sockets and module loader live in `gust`.
    build_support::compile(&build_support::Library {
        name: "gust_net_native",
        sources: &["net/net.m", "net/downloads.m", "net/socket.m"],
        frameworks: &["Foundation", "AppKit", "Security"],
        zlib: false,
    });
}
