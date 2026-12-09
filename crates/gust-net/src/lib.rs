//! Gust's network layer: the HTTPS loader with its cache and cookie jar, the WebSocket
//! transport and the downloads manager. Each module is a thin, checked Rust surface over the
//! Foundation code in `platform/macos/net`.

pub mod cookies;
pub mod downloads;
pub mod fetch;
pub mod net;
pub mod socket;
pub mod useragent;
