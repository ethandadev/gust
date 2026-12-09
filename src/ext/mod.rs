//! WebExtensions runtime foundation.
//!
//! Everything in this module is pure Rust with no dependency on the JS engine,
//! the DOM, the renderer or AppKit. It is the data model and the decision logic
//! (what a manifest means, which scripts run where, what an extension may do,
//! how messages are routed). The JS/DOM/UI/network layers consume it through the
//! hooks described in `docs/EXTENSIONS.md`.
//!
//! Nothing here is reachable from a running page yet; see the document for what
//! is and is not wired.

// The module is intentionally ahead of its callers; they land in later changes.
#![allow(dead_code)]

pub mod api;
pub mod content_scripts;
pub mod json;
pub mod manifest;
pub mod match_patterns;
pub mod messaging;
pub mod permissions;
pub mod storage;
pub mod zip;
