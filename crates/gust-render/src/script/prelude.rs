//! Loads the page-facing JavaScript library into a fresh realm.
//!
//! The library is one strict-mode function expression assembled from the files under
//! `prelude/`. It runs once per document that has scripts, before the first page script,
//! and publishes its globals on `window`. See `native.rs` for the host interface it uses.

use gust_js::Realm;

use super::{flush_microtasks, DocumentHost};

const LIBRARY: &str = concat!(
    "(function (global, N) {\n'use strict';\n",
    include_str!("prelude/core.js"),
    "\n",
    include_str!("prelude/util.js"),
    "\n",
    include_str!("prelude/url.js"),
    "\n",
    include_str!("prelude/blob.js"),
    "\n",
    include_str!("prelude/fetch.js"),
    "\n",
    include_str!("prelude/window.js"),
    "\n",
    include_str!("prelude/dom.js"),
    "\n})(window, __gust);\n",
);

pub(super) fn load(realm: &mut Realm, host: &mut DocumentHost<'_>, errors: &mut Vec<String>) {
    if let Err(error) = realm.eval(LIBRARY, host) {
        errors.push(format!("page library: {error}"));
    }
    host.state.native_open = false;
    flush_microtasks(realm, host, errors);
}
