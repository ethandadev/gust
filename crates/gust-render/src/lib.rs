//! Gust's renderer: HTML parsing, the CSS engine, layout, painting and page scripting.
//!
//! A [`RenderDocument`] owns one parsed page and its script realm (`gust-js`). The embedding
//! process feeds it external resources and input events and asks it to paint pixels. Text and
//! pixel work is done by the Core Text and Core Graphics code in `platform/macos/graphics`,
//! which this crate's build script compiles.

mod boxes;
mod csp;
mod css;
mod dom;
mod flex;
mod forms;
mod gl_buffer;
mod gl_program;
mod grid;
mod html;
mod loader;
mod mse;
mod position;
mod script;
mod selectors;
mod sri;
mod svg;
mod table;
mod url;
mod values;
mod video;
mod webgl;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use boxes::Decor;
use css::{Display, Length, Style, TextAlign, TextStyle, TextTransform, VerticalAlign, WhiteSpace};
use forms::{input_kind, InputKind};
use html::{Kind, Node};

pub use forms::{FormMethod, FormSubmission};
pub use script::{
    Navigation, NetRequest, NetResponse, StorageWrite, VideoPlaybackEvent, VideoPlaybackState,
    WebSocketCommand, WebSocketEvent,
};

const MAX_FRAME_PIXELS: usize = 16 * 1024 * 1024;
const MAX_PAINT_ITEMS: usize = 100_000;
const MAX_STYLESHEET_BYTES: usize = 2 * 1024 * 1024;
/// One external script. The JavaScript engine applies its own, smaller source limit.
const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
/// All external scripts of one document together.
const MAX_SCRIPT_TOTAL_BYTES: usize = 48 * 1024 * 1024;

/// What the browser process knows about a document that the renderer cannot see: where it
/// came from and the response's Content-Security-Policy. An empty context describes a document
/// loaded from a local file or a string, which has no policy and no base URL.
#[derive(Clone, Debug, Default)]
pub struct SecurityContext {
    /// The document's URL after redirects.
    pub url: String,
    /// The enforced `Content-Security-Policy` header value (several policies are joined with
    /// commas). `Content-Security-Policy-Report-Only` must not be passed here.
    pub csp: String,
    /// The `User-Agent` the browser sends for this document, reported as `navigator.userAgent`.
    /// Empty means "unknown": the property is then undefined, as for a document with no network.
    pub user_agent: String,
    /// The cookies the page's scripts may read (`document.cookie`): `name=value` pairs joined with
    /// `"; "`, without `HttpOnly` cookies. Taken from the browser's jar when the document opens.
    pub cookies: String,
}

/// What a running page may learn about its own embedding, and the rules it must obey.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageEnv {
    pub csp: csp::Policies,
    pub user_agent: String,
}

/// An external script the browser process should fetch.
#[derive(Debug, PartialEq, Eq)]
pub struct ScriptFetch<'a> {
    pub slot: usize,
    /// Absolute when the document has a URL.
    pub url: &'a str,
    /// `Some` when the script element has a `crossorigin` attribute (a CORS fetch).
    pub cors: Option<CrossOrigin>,
}

pub use dom::CrossOrigin;

pub struct Frame {
    pub pixels: Vec<u8>,
    pub links: Vec<Link>,
    pub hits: Vec<HitRegion>,
    pub videos: Vec<VideoRegion>,
    pub title: Option<String>,
    pub scroll_y: f64,
    pub content_height: f64,
    pub timings: Timings,
}

pub struct Link {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub href: String,
}

pub struct HitRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub element: usize,
}

pub struct VideoRegion {
    pub rect: HitRegion,
    pub source: String,
    pub muted: bool,
    pub controls: bool,
}

struct VideoRegionSource {
    source: String,
    muted: bool,
    controls: bool,
}

pub struct Timings {
    pub parse: Duration,
    pub script: Duration,
    pub style: Duration,
    pub layout: Duration,
    pub raster: Duration,
}

pub struct RenderDocument {
    document: dom::Document,
    parse: Duration,
    script: Duration,
    script_errors: Vec<String>,
    script_state: Option<script::ScriptState>,
    pending_scripts: Vec<dom::PageScript>,
    /// Parallel to `pending_scripts`: phase, integrity and CSP inputs of each script.
    script_meta: Vec<loader::ScriptMeta>,
    /// Scripts the document policy refused, integrity failures and similar load errors.
    policy_errors: Vec<String>,
    policies: csp::Policies,
    user_agent: String,
    script_bytes: usize,
    /// The document's base URL, to resolve the `src` of scripts inserted at run time.
    base_url: Option<url::Url>,
    /// How many entries of `script_errors` the browser has already been told about.
    errors_reported: usize,
    /// Scripts inserted at run time: how many were started, those waiting for the browser to
    /// fetch them, and the fetches not yet handed out.
    inserted_total: usize,
    next_insert_token: u32,
    awaiting_scripts: Vec<AwaitedScript>,
    script_fetches: Vec<InsertedScriptFetch>,
    stylesheets: Vec<LinkedStylesheet>,
    modules: ModuleGraph,
    display_list: RefCell<Option<DisplayList>>,
    media_restricted: bool,
    dark: Cell<bool>,
    page: script::PageInfo,
}

/// The most scripts a document may insert at run time.
const MAX_INSERTED_SCRIPTS: usize = 256;
/// Executing an inserted script can insert more; this bounds how many rounds one event runs.
const MAX_INSERT_ROUNDS: usize = 16;

/// An external script that script inserted into the document and the browser must fetch. The
/// browser answers with [`RenderDocument::complete_inserted_script`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertedScriptFetch {
    pub token: u32,
    /// Absolute, already allowed by the document's Content Security Policy.
    pub url: String,
    /// `Some` when the element has a `crossorigin` attribute (a CORS fetch).
    pub cors: Option<CrossOrigin>,
}

struct AwaitedScript {
    token: u32,
    node: dom::NodeId,
    url: url::Url,
    integrity: sri::IntegrityMetadata,
    nonce: Option<String>,
}

#[derive(Default)]
pub struct ModuleGraph {
    pub sources: HashMap<String, String>,
    pub edges: HashMap<String, HashMap<String, String>>,
}

impl ModuleGraph {
    fn resolve(&self, importer: &str, specifier: &str) -> Result<(String, String), String> {
        let resolved = self
            .edges
            .get(importer)
            .and_then(|edges| edges.get(specifier))
            .ok_or_else(|| format!("Module dependency unavailable: {specifier}"))?;
        let source = self
            .sources
            .get(resolved)
            .ok_or_else(|| format!("Module source unavailable: {resolved}"))?;
        Ok((resolved.clone(), source.clone()))
    }
}

struct LinkedStylesheet {
    node: dom::NodeId,
    href: String,
    source: Option<String>,
}

struct DisplayList {
    viewport: (f64, f64),
    background: u32,
    content_height: f64,
    paint: Vec<Paint>,
    links: Vec<Link>,
    /// Ranges of `links` that belong to `position: fixed` boxes.
    fixed_links: Vec<(usize, usize)>,
}

impl RenderDocument {
    pub fn new(body: &[u8], scripts_allowed: bool) -> Result<Self, String> {
        let mut document = Self::prepare(body, scripts_allowed)?;
        document.run_scripts();
        Ok(document)
    }

    pub fn prepare(body: &[u8], scripts_allowed: bool) -> Result<Self, String> {
        Self::prepare_in(body, scripts_allowed, &SecurityContext::default())
    }

    /// Parses `body` as the document described by `context`. `scripts_allowed` says whether
    /// the document may run scripts at all (it is false for a sandbox without `allow-scripts`);
    /// the Content-Security-Policy then decides, script by script, which of them do.
    pub fn prepare_in(
        body: &[u8],
        scripts_allowed: bool,
        context: &SecurityContext,
    ) -> Result<Self, String> {
        let started = Instant::now();
        let mut document = dom::Document::parse(body)?;
        let has_meta_csp = document.has_meta_csp();
        let mut policies = csp::Policies::from_header(&context.csp, &context.url);
        for (position, content) in document.meta_csp_policies() {
            policies.add_meta(&content, position);
        }
        let document_url = url::Url::parse(&context.url);
        let base = document_url.as_ref().map(|document_url| {
            document
                .base_href()
                .and_then(|href| document_url.resolve(href))
                .unwrap_or_else(|| document_url.clone())
        });
        let plan = if scripts_allowed {
            loader::plan(document.script_elements(true), &policies, base.as_ref())
        } else {
            // With scripting off a <noscript> fallback is content, not an inert element.
            document.show_noscript();
            loader::Plan {
                scripts: Vec::new(),
                errors: Vec::new(),
            }
        };
        let (pending_scripts, script_meta) = plan.scripts.into_iter().unzip();
        let stylesheets = if document.meta_csp_allows_stylesheets() {
            document
                .external_stylesheets()
                .map(|(node, href)| LinkedStylesheet {
                    node,
                    href: href.to_owned(),
                    source: None,
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            document,
            parse: started.elapsed(),
            script: Duration::ZERO,
            script_errors: Vec::new(),
            script_state: None,
            pending_scripts,
            script_meta,
            policy_errors: plan.errors,
            policies,
            user_agent: context.user_agent.clone(),
            script_bytes: 0,
            base_url: base,
            errors_reported: 0,
            inserted_total: 0,
            next_insert_token: 1,
            awaiting_scripts: Vec::new(),
            script_fetches: Vec::new(),
            stylesheets,
            modules: ModuleGraph::default(),
            display_list: RefCell::new(None),
            media_restricted: has_meta_csp,
            dark: Cell::new(false),
            page: {
                // What the browser knows about the document seeds the page info scripts read.
                let mut page = script::PageInfo::default();
                if !context.url.is_empty() {
                    page.url = context.url.clone();
                    page.cookie = context.cookies.clone();
                }
                if !context.user_agent.is_empty() {
                    page.user_agent = context.user_agent.clone();
                }
                page
            },
        })
    }

    /// Tells scripts where the document came from (`location`, `document.URL`, relative URL
    /// resolution). Call before `run_scripts`; defaults to `about:blank`.
    pub fn set_document_url(&mut self, url: &str) {
        self.page.url = url.to_owned();
    }

    /// The `navigator.userAgent` string scripts see.
    pub fn set_user_agent(&mut self, user_agent: &str) {
        self.page.user_agent = user_agent.to_owned();
    }

    /// The viewport size in CSS pixels and the device pixel ratio scripts see.
    pub fn set_script_viewport(&mut self, width: f64, height: f64, scale: f64) {
        self.page.viewport = (width, height);
        self.page.scale = scale;
        if let Some(state) = &mut self.script_state {
            state.set_viewport(&mut self.document, width, height, scale);
            self.display_list.get_mut().take();
        }
    }

    /// The `document.referrer` scripts see.
    pub fn set_referrer(&mut self, referrer: &str) {
        self.page.referrer = referrer.to_owned();
    }

    /// The origin's `localStorage` contents, visible to scripts as `localStorage`.
    pub fn set_local_storage(&mut self, entries: Vec<(String, String)>) {
        self.page.local_storage = entries;
    }

    /// Navigations scripts asked for (`location.assign`, `location.href = ...`, `reload`).
    pub fn take_navigations(&mut self) -> Vec<Navigation> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_navigations)
    }

    /// `localStorage` changes scripts made, for the embedder to persist.
    pub fn take_storage_writes(&mut self) -> Vec<StorageWrite> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_storage_writes)
    }

    /// `document.cookie` writes scripts made, for the embedder's cookie jar.
    pub fn take_cookie_writes(&mut self) -> Vec<String> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_cookie_writes)
    }

    pub fn external_stylesheets(&self) -> impl Iterator<Item = (usize, &str)> {
        self.stylesheets
            .iter()
            .map(|sheet| (sheet.node, sheet.href.as_str()))
    }

    pub fn provide_stylesheet(&mut self, slot: usize, css: &str) {
        if css.len() <= MAX_STYLESHEET_BYTES {
            if let Some(sheet) = self.stylesheets.iter_mut().find(|sheet| sheet.node == slot) {
                sheet.source = Some(css.to_owned());
                self.display_list.get_mut().take();
            }
        }
    }

    fn stylesheet_source(&self, id: dom::NodeId) -> Option<&str> {
        let href = self.document.stylesheet_href(id)?;
        self.stylesheets
            .iter()
            .find(|sheet| sheet.node == id && sheet.href == href)?
            .source
            .as_deref()
    }

    pub fn external_scripts(&self) -> impl Iterator<Item = (usize, &str)> {
        self.pending_scripts
            .iter()
            .enumerate()
            .filter_map(|(slot, script)| {
                if let dom::PageScript::External { src, .. } = script {
                    Some((slot, src.as_str()))
                } else {
                    None
                }
            })
    }

    /// Like [`Self::external_scripts`], with the CORS mode each fetch needs.
    pub fn external_script_fetches(&self) -> impl Iterator<Item = ScriptFetch<'_>> {
        self.pending_scripts
            .iter()
            .enumerate()
            .filter_map(|(slot, script)| {
                if let dom::PageScript::External { src, .. } = script {
                    Some(ScriptFetch {
                        slot,
                        url: src.as_str(),
                        cors: self.script_meta.get(slot).and_then(|meta| meta.crossorigin),
                    })
                } else {
                    None
                }
            })
    }

    /// Supplies the bytes of the external script in `slot`. A script over the size budget or
    /// whose `integrity` attribute does not match its bytes is dropped and reported.
    pub fn provide_script(&mut self, slot: usize, fetched: &str) {
        let Some(dom::PageScript::External { source, src, .. }) =
            self.pending_scripts.get_mut(slot)
        else {
            return;
        };
        if fetched.len() > MAX_SCRIPT_BYTES
            || fetched.len() > MAX_SCRIPT_TOTAL_BYTES.saturating_sub(self.script_bytes)
        {
            self.policy_errors
                .push(format!("Script '{src}' exceeds the renderer's size budget"));
            return;
        }
        if let Some(meta) = self.script_meta.get(slot) {
            if !meta.integrity.matches(fetched.as_bytes()) {
                self.policy_errors
                    .push(loader::integrity_error(src, fetched.as_bytes()));
                return;
            }
        }
        self.script_bytes += fetched.len();
        *source = Some(fetched.to_owned());
    }

    pub fn provide_script_url(&mut self, slot: usize, url: &str) {
        if let Some(dom::PageScript::External { resolved_url, .. }) =
            self.pending_scripts.get_mut(slot)
        {
            *resolved_url = Some(url.to_owned());
        }
    }

    pub fn module_requests(&self) -> impl Iterator<Item = (usize, bool, &str)> {
        self.pending_scripts
            .iter()
            .enumerate()
            .filter_map(|(slot, script)| match script {
                dom::PageScript::Module { input, inline, .. } => {
                    Some((slot, *inline, input.as_str()))
                }
                _ => None,
            })
    }

    pub fn provide_module_entry(&mut self, slot: usize, resolved: &str) {
        if let Some(dom::PageScript::Module { key, .. }) = self.pending_scripts.get_mut(slot) {
            *key = Some(resolved.to_owned());
        }
    }

    pub fn provide_module_source(&mut self, key: &str, source: &str) {
        if self.modules.sources.len() < 64 && source.len() <= 256 * 1024 {
            self.modules
                .sources
                .entry(key.to_owned())
                .or_insert_with(|| source.to_owned());
        }
    }

    pub fn provide_module_edge(&mut self, importer: &str, specifier: &str, resolved: &str) {
        if self.modules.sources.contains_key(importer) {
            let edges = self.modules.edges.entry(importer.to_owned()).or_default();
            if edges.len() < 32 {
                edges
                    .entry(specifier.to_owned())
                    .or_insert_with(|| resolved.to_owned());
            }
        }
    }

    pub fn run_scripts(&mut self) {
        if !self.pending_scripts.is_empty() {
            let started = Instant::now();
            let pending = std::mem::take(&mut self.pending_scripts);
            let metas = std::mem::take(&mut self.script_meta);
            let mut ordered: Vec<_> = pending.into_iter().zip(metas).collect();
            // Parser-blocking scripts, then deferred and module scripts, then async scripts,
            // each group in document order (the sort is stable).
            ordered.sort_by_key(|(_, meta)| meta.phase);
            let mut scripts = Vec::with_capacity(ordered.len());
            let mut errors = std::mem::take(&mut self.policy_errors);
            for (script, meta) in ordered {
                if let Some(error) = self.redirect_violation(&script, &meta) {
                    errors.push(error);
                    continue;
                }
                scripts.push(script);
            }
            let (state, run_errors) = script::run_with_env(
                &mut self.document,
                scripts,
                std::mem::take(&mut self.modules),
                PageEnv {
                    csp: self.policies.clone(),
                    user_agent: self.user_agent.clone(),
                },
                self.page.clone(),
            );
            errors.extend(run_errors);
            self.script_state = Some(state);
            self.script_errors = errors;
            self.script = started.elapsed();
            self.pump_inserted_scripts();
            self.display_list.get_mut().take();
        }
    }

    /// Starts the scripts that running scripts inserted into the document. An inline script runs
    /// right away (after the script that inserted it finishes); an external one is checked
    /// against the Content Security Policy as a script that is not parser-inserted (so
    /// `'strict-dynamic'` trusts it) and queued for [`Self::drain_script_fetches`].
    fn pump_inserted_scripts(&mut self) {
        for _ in 0..MAX_INSERT_ROUNDS {
            let inserted = self.document.take_inserted_scripts();
            if inserted.is_empty() {
                return;
            }
            for node in inserted {
                self.start_inserted_script(node);
            }
        }
    }

    fn start_inserted_script(&mut self, node: dom::NodeId) {
        if self.script_state.is_none() {
            return;
        }
        let Some(element) = self.document.script_element(node) else {
            return;
        };
        if self.inserted_total >= MAX_INSERTED_SCRIPTS {
            self.script_errors
                .push("Too many scripts were inserted into the document".into());
            return;
        }
        self.inserted_total += 1;
        if element.module {
            self.script_errors
                .push("Inserting a module script at run time is not supported".into());
            return;
        }
        let integrity = element
            .integrity
            .as_deref()
            .map(sri::IntegrityMetadata::parse)
            .unwrap_or_default();
        let Some(src) = element.src.as_deref() else {
            let allowed =
                self.policies
                    .check_inline_script(element.nonce.as_deref(), &element.text, None);
            match allowed {
                Ok(()) => self.run_inserted(node, &element.text, ""),
                Err(violation) => self.script_errors.push(violation.to_string()),
            }
            return;
        };
        let resolved = match &self.base_url {
            Some(base) => base.resolve(src),
            None => url::Url::parse(src),
        };
        let Some(url) = resolved else {
            self.script_errors
                .push(format!("Refused to load the script '{src}': invalid URL"));
            self.fire_script_event(node, "error");
            return;
        };
        let cross_origin = self
            .base_url
            .as_ref()
            .is_some_and(|base| base.origin() != url.origin());
        if cross_origin && !integrity.is_empty() && element.crossorigin.is_none() {
            self.script_errors.push(format!(
                "Refused to load the script '{}': it has an 'integrity' attribute but is \
                 cross-origin and was not requested with CORS (add crossorigin)",
                url.serialize()
            ));
            self.fire_script_event(node, "error");
            return;
        }
        let request = csp::ScriptRequest {
            url: &url,
            nonce: element.nonce.as_deref(),
            integrity: &integrity,
            parser_inserted: false,
            after_redirect: false,
        };
        if let Err(violation) = self.policies.check_script_request(&request, None) {
            self.script_errors
                .push(format!("{} ({})", violation, url.serialize()));
            self.fire_script_event(node, "error");
            return;
        }
        let token = self.next_insert_token;
        self.next_insert_token += 1;
        self.script_fetches.push(InsertedScriptFetch {
            token,
            url: url.serialize(),
            cors: element.crossorigin,
        });
        self.awaiting_scripts.push(AwaitedScript {
            token,
            node,
            url,
            integrity,
            nonce: element.nonce,
        });
    }

    fn run_inserted(&mut self, node: dom::NodeId, source: &str, url: &str) {
        let Some(state) = &mut self.script_state else {
            return;
        };
        let errors = state.run_inserted_script(&mut self.document, source, url);
        self.script_errors.extend(errors);
        if !url.is_empty() {
            self.fire_script_event(node, "load");
        }
        self.display_list.get_mut().take();
    }

    fn fire_script_event(&mut self, node: dom::NodeId, name: &'static str) {
        if let Some(state) = &mut self.script_state {
            let errors = state.dispatch_script_event(&mut self.document, node, name);
            self.script_errors.extend(errors);
        }
    }

    /// The external scripts that script inserted since the last call. The browser fetches each
    /// (with `crossorigin` as a CORS request) and answers [`Self::complete_inserted_script`].
    pub fn drain_script_fetches(&mut self) -> Vec<InsertedScriptFetch> {
        self.pump_inserted_scripts();
        std::mem::take(&mut self.script_fetches)
    }

    /// Delivers the fetched source and final URL of an inserted script, or the reason the fetch
    /// failed. The script runs if its integrity metadata matches, the size budget allows it and,
    /// when the request was redirected, the policy allows where it ended up. Returns false for a
    /// token that is not waiting.
    pub fn complete_inserted_script(
        &mut self,
        token: u32,
        response: Result<(&str, &str), &str>,
    ) -> bool {
        let Some(index) = self
            .awaiting_scripts
            .iter()
            .position(|awaited| awaited.token == token)
        else {
            return false;
        };
        let awaited = self.awaiting_scripts.remove(index);
        let (source, landed) = match response {
            Ok(fetched) => fetched,
            Err(message) => {
                self.script_errors.push(format!(
                    "Failed to load the script '{}': {message}",
                    awaited.url.serialize()
                ));
                self.fire_script_event(awaited.node, "error");
                self.pump_inserted_scripts();
                return true;
            }
        };
        let refusal = if source.len() > MAX_SCRIPT_BYTES
            || source.len() > MAX_SCRIPT_TOTAL_BYTES.saturating_sub(self.script_bytes)
        {
            Some(format!(
                "Script '{}' exceeds the renderer's size budget",
                awaited.url.serialize()
            ))
        } else if !awaited.integrity.matches(source.as_bytes()) {
            Some(loader::integrity_error(
                &awaited.url.serialize(),
                source.as_bytes(),
            ))
        } else {
            self.redirect_refusal(&awaited, landed)
        };
        if let Some(message) = refusal {
            self.script_errors.push(message);
            self.fire_script_event(awaited.node, "error");
        } else {
            self.script_bytes += source.len();
            self.run_inserted(awaited.node, source, landed);
        }
        self.pump_inserted_scripts();
        true
    }

    /// An inserted script whose request was redirected must be allowed where it ended up.
    fn redirect_refusal(&self, awaited: &AwaitedScript, landed: &str) -> Option<String> {
        let Some(landed_url) = url::Url::parse(landed) else {
            return Some(format!(
                "Refused to run the script: its final URL '{landed}' is not valid"
            ));
        };
        if landed_url == awaited.url {
            return None;
        }
        let request = csp::ScriptRequest {
            url: &landed_url,
            nonce: awaited.nonce.as_deref(),
            integrity: &awaited.integrity,
            parser_inserted: false,
            after_redirect: true,
        };
        self.policies
            .check_script_request(&request, None)
            .err()
            .map(|violation| format!("{violation} (redirected to {landed})"))
    }

    /// A script whose request was redirected must still be allowed where it ended up.
    fn redirect_violation(
        &self,
        script: &dom::PageScript,
        meta: &loader::ScriptMeta,
    ) -> Option<String> {
        let dom::PageScript::External {
            resolved_url: Some(resolved),
            source: Some(_),
            ..
        } = script
        else {
            return None;
        };
        let original = meta.url.as_ref()?;
        let Some(landed) = url::Url::parse(resolved) else {
            return Some(format!(
                "Refused to run the script: its final URL '{resolved}' is not valid"
            ));
        };
        if &landed == original {
            return None;
        }
        let request = csp::ScriptRequest {
            url: &landed,
            nonce: meta.nonce.as_deref(),
            integrity: &meta.integrity,
            parser_inserted: true,
            after_redirect: true,
        };
        self.policies
            .check_script_request(&request, Some(meta.position))
            .err()
            .map(|violation| format!("{violation} (redirected to {resolved})"))
    }

    pub fn click(&mut self, node: dom::NodeId, trusted: bool) -> bool {
        let Some(state) = &mut self.script_state else {
            return false;
        };
        let (prevented, errors) = state.dispatch_click(&mut self.document, node, trusted);
        for error in errors {
            eprintln!("page event: {error}");
        }
        self.pump_inserted_scripts();
        self.display_list.get_mut().take();
        prevented
    }

    pub fn is_editable_input(&self, node: usize) -> bool {
        self.document.is_editable_input(node)
    }

    pub fn input_is_password(&self, node: usize) -> bool {
        self.document.node(node).and_then(input_kind) == Some(InputKind::Password)
    }

    pub fn input_value(&self, node: usize) -> Option<&str> {
        self.document.input_value(node)
    }

    pub fn set_input_value(&mut self, node: usize, value: String) -> Result<(), String> {
        self.document.set_input_value(node, value)?;
        self.display_list.get_mut().take();
        Ok(())
    }

    pub fn form_submission(&self, node: usize, implicit: bool) -> Option<FormSubmission> {
        self.document.form_submission(node, implicit)
    }

    /// Selects the `prefers-color-scheme` the page is styled for. Pages that
    /// do not use it, and all author colors, are unaffected.
    /// Switches the colour scheme (`prefers-color-scheme`) used for layout, paint and scripts.
    pub fn set_dark(&mut self, dark: bool) {
        if self.dark.get() != dark {
            self.dark.set(dark);
            self.page.dark = dark;
            if let Some(state) = &mut self.script_state {
                state.set_color_scheme(&mut self.document, dark);
            }
            self.display_list.get_mut().take();
        }
    }

    pub fn script_errors(&self) -> &[String] {
        &self.script_errors
    }

    /// The script and policy errors recorded since the last call, so the browser can report the
    /// first missing Web API or script failure of a page.
    pub fn take_new_script_errors(&mut self) -> Vec<String> {
        let new = self
            .script_errors
            .get(self.errors_reported..)
            .map(<[String]>::to_vec)
            .unwrap_or_default();
        self.errors_reported = self.script_errors.len();
        new
    }

    pub fn run_due_timers(&mut self) {
        if self
            .script_state
            .as_mut()
            .is_some_and(|state| state.run_due_timers(&mut self.document))
        {
            self.pump_inserted_scripts();
            self.display_list.get_mut().take();
        }
    }

    pub fn next_timer_delay(&self) -> Option<Duration> {
        self.script_state
            .as_ref()
            .and_then(script::ScriptState::next_timer_delay)
    }

    /// The `document.cookie` assignments the page made since the last call, in order. The browser
    /// applies each to its cookie jar.
    pub fn drain_cookie_writes(&mut self) -> Vec<String> {
        let writes = self.take_cookie_writes();
        // A document without a network origin has no cookies to write to.
        if self.page.url.starts_with("https://") {
            writes
        } else {
            Vec::new()
        }
    }

    pub fn drain_websocket_commands(&mut self) -> Vec<WebSocketCommand> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::drain_websocket_commands)
    }

    /// Network requests the page started (`fetch`, `XMLHttpRequest`, beacons) since the last
    /// call. Answer each with [`RenderDocument::complete_net_request`].
    pub fn take_net_requests(&mut self) -> Vec<NetRequest> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_net_requests)
    }

    /// Ids of requests the page abandoned (abort, timeout) after they were taken.
    pub fn take_net_aborts(&mut self) -> Vec<u32> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_net_aborts)
    }

    /// Delivers a request's outcome (a response, or a network error message) to the page.
    pub fn complete_net_request(&mut self, id: u32, outcome: Result<NetResponse, String>) {
        if let Some(state) = &mut self.script_state {
            for error in state.complete_net_request(&mut self.document, id, outcome) {
                eprintln!("page request: {error}");
            }
            self.display_list.get_mut().take();
        }
    }

    /// Reports download progress of a request still in flight.
    pub fn progress_net_request(&mut self, id: u32, loaded: u64, total: u64) {
        if let Some(state) = &mut self.script_state {
            for error in state.progress_net_request(&mut self.document, id, loaded, total) {
                eprintln!("page request: {error}");
            }
            self.display_list.get_mut().take();
        }
    }

    pub fn drain_module_imports(&mut self) -> Vec<gust_js::DynamicImportRequest> {
        self.script_state
            .as_mut()
            .map_or_else(Vec::new, script::ScriptState::take_dynamic_imports)
    }

    pub fn complete_module_import(&mut self, request: u32, response: Result<&str, &str>) -> bool {
        let graph = std::mem::take(&mut self.modules);
        let Some(state) = &mut self.script_state else {
            return false;
        };
        for error in state.complete_dynamic_import(&mut self.document, request, response, graph) {
            eprintln!("page import: {error}");
        }
        self.pump_inserted_scripts();
        self.display_list.get_mut().take();
        true
    }

    pub fn dispatch_websocket_event(&mut self, id: u32, event: WebSocketEvent) {
        if let Some(state) = &mut self.script_state {
            for error in state.dispatch_websocket_event(&mut self.document, id, event) {
                eprintln!("page event: {error}");
            }
            self.display_list.get_mut().take();
        }
    }

    pub fn update_video_playback(
        &mut self,
        node: usize,
        source: &str,
        state: VideoPlaybackState,
        event: VideoPlaybackEvent,
    ) -> bool {
        if self
            .video_source(node)
            .is_none_or(|current| current.source != source)
        {
            return false;
        }
        let Some(script) = &mut self.script_state else {
            return false;
        };
        let (needs_paint, errors) =
            script.update_video_playback(&mut self.document, node, state, Some(event));
        for error in errors {
            eprintln!("page media event: {error}");
        }
        if needs_paint {
            self.display_list.get_mut().take();
        }
        needs_paint
    }

    fn buffered_video_key(&self, node: usize) -> Option<String> {
        let script = self.script_state.as_ref()?;
        let id = script.media_source_for_video(&self.document, node)?;
        script.media_bytes_for_video(&self.document, node)?;
        Some(format!("gust-media:{id}"))
    }

    pub fn buffered_video(&self, node: usize, key: &str) -> Option<&[u8]> {
        if self.media_restricted
            || !key.starts_with("gust-media:")
            || self.buffered_video_key(node)?.as_str() != key
        {
            return None;
        }
        self.script_state
            .as_ref()?
            .media_bytes_for_video(&self.document, node)
    }

    fn video_source(&self, node: usize) -> Option<VideoRegionSource> {
        if let Some(source) = video::direct_source(&self.document, node) {
            return Some(VideoRegionSource {
                source: source.src.to_owned(),
                muted: source.muted,
                controls: source.controls,
            });
        }
        let source = self.buffered_video_key(node)?;
        let element = self.document.node(node)?;
        Some(VideoRegionSource {
            source,
            muted: element.attribute("muted").is_some(),
            controls: element.attribute("controls").is_some(),
        })
    }

    pub fn paint(&self, width: u32, height: u32, scale: f64) -> Result<Frame, String> {
        self.paint_at(width, height, scale, 0.0)
    }

    pub fn paint_at(
        &self,
        width: u32,
        height: u32,
        scale: f64,
        requested_scroll: f64,
    ) -> Result<Frame, String> {
        let pixels = (width as usize).checked_mul(height as usize);
        let count = pixels
            .filter(|&n| n > 0 && n <= MAX_FRAME_PIXELS)
            .ok_or("Frame exceeds the renderer size limit")?;
        if !scale.is_finite() || !(0.25..=8.0).contains(&scale) {
            return Err("Invalid display scale".into());
        }

        let nodes = &self.document.nodes;
        let title = document_title(nodes);

        let viewport = (f64::from(width) / scale, f64::from(height) / scale);
        let mut cache = self.display_list.borrow_mut();
        let (style, layout_time) = if cache.as_ref().is_none_or(|list| list.viewport != viewport) {
            let started = Instant::now();
            let computed = css::compute_all(nodes, viewport, self.dark.get(), |id| {
                self.stylesheet_source(id)
            });
            let styles = computed.styles;
            let layout_nodes: &[Node] = computed.nodes.as_deref().unwrap_or(nodes);
            let style = started.elapsed();

            let started = Instant::now();
            let mut layout = Layout::new(&self.document, layout_nodes, &styles, viewport);
            layout.dark = self.dark.get();
            layout.track_hits = self
                .script_state
                .as_ref()
                .is_some_and(script::ScriptState::has_click_handlers);
            let content_height = layout.block(0, 0.0, 0.0, viewport.0)?.max(viewport.1);
            *self.page.rects.borrow_mut() = std::mem::take(&mut layout.rects);
            *cache = Some(DisplayList {
                viewport,
                background: page_background(layout_nodes, &styles, self.dark.get()),
                content_height,
                paint: layout.paint,
                links: layout.links,
                fixed_links: layout.fixed_links,
            });
            (style, started.elapsed())
        } else {
            (Duration::ZERO, Duration::ZERO)
        };
        let list = cache.as_ref().expect("layout was just set");
        let scroll_y = if requested_scroll.is_finite() {
            requested_scroll.clamp(0.0, list.content_height - viewport.1)
        } else {
            0.0
        };

        let started = Instant::now();
        let mut pixels = vec![0; count * 4];
        let mut hits = Vec::new();
        let mut videos = Vec::new();
        {
            let canvas = Canvas::new(&mut pixels, width, height, scale)?;
            canvas.fill(0.0, 0.0, viewport.0, viewport.1, list.background);
            let page_scroll = scroll_y;
            let mut fixed = false;
            for item in &list.paint {
                match item {
                    Paint::FixedStart => fixed = true,
                    Paint::FixedEnd => fixed = false,
                    _ => {}
                }
                let scroll_y = if fixed { 0.0 } else { page_scroll };
                let viewport_bottom = scroll_y + viewport.1;
                match item {
                    Paint::Video {
                        x,
                        y,
                        width,
                        height,
                        element,
                    } if !self.media_restricted
                        && *x < viewport.0
                        && x + width > 0.0
                        && *y < viewport_bottom
                        && y + height > scroll_y
                        && videos.len() < 8 =>
                    {
                        if let Some(source) = self.video_source(*element) {
                            videos.push(VideoRegion {
                                rect: HitRegion {
                                    x: *x,
                                    y: *y - scroll_y,
                                    width: *width,
                                    height: *height,
                                    element: *element,
                                },
                                source: source.source,
                                muted: source.muted,
                                controls: source.controls,
                            });
                        }
                    }
                    Paint::Hit {
                        x,
                        y,
                        width,
                        height,
                        element,
                    } => {
                        let left = x.max(0.0);
                        let right = (x + width).min(viewport.0);
                        let top = y.max(scroll_y);
                        let bottom = (y + height).min(viewport_bottom);
                        if right > left && bottom > top && hits.len() < 4096 {
                            hits.push(HitRegion {
                                x: left,
                                y: top - scroll_y,
                                width: right - left,
                                height: bottom - top,
                                element: *element,
                            });
                        }
                    }
                    Paint::Fill {
                        x,
                        y,
                        width,
                        height,
                        color,
                    } if y + height > scroll_y && *y < viewport_bottom => {
                        canvas.fill(*x, *y - scroll_y, *width, *height, *color)
                    }
                    Paint::Box(decor)
                        if decor.y + decor.height + 64.0 > scroll_y
                            && decor.y - 64.0 < viewport_bottom =>
                    {
                        decor.paint(canvas.handle.as_ptr(), scroll_y)
                    }
                    Paint::ClipPush {
                        x,
                        y,
                        width,
                        height,
                        radii,
                    } => boxes::clip_push(
                        canvas.handle.as_ptr(),
                        (*x, *y - scroll_y, *width, *height),
                        radii,
                    ),
                    Paint::ClipPop => boxes::clip_pop(canvas.handle.as_ptr()),
                    Paint::OpacityPush(alpha) => {
                        boxes::opacity_push(canvas.handle.as_ptr(), *alpha)
                    }
                    Paint::OpacityPop => boxes::opacity_pop(canvas.handle.as_ptr()),
                    Paint::Line {
                        x,
                        baseline,
                        line,
                        targets,
                    } if *baseline >= scroll_y - 512.0 && *baseline <= viewport_bottom + 512.0 => {
                        canvas.line(*x, *baseline - scroll_y, line);
                        for target in targets {
                            let left = (x + target.left).max(0.0);
                            let right = (x + target.right).min(viewport.0);
                            let top = (baseline + target.top).max(scroll_y);
                            let bottom =
                                (baseline + target.top + target.height).min(viewport_bottom);
                            if right > left && bottom > top && hits.len() < 4096 {
                                hits.push(HitRegion {
                                    x: left,
                                    y: top - scroll_y,
                                    width: right - left,
                                    height: bottom - top,
                                    element: target.element,
                                });
                            }
                        }
                    }
                    Paint::Canvas {
                        x,
                        y,
                        width,
                        height,
                        element,
                    } if y + height > scroll_y && *y < viewport_bottom => {
                        if let Some((w, h, pixels)) = self
                            .script_state
                            .as_ref()
                            .and_then(|s| s.canvas_pixels(*element))
                        {
                            canvas.image((*x, *y - scroll_y, *width, *height), (w, h), &pixels);
                        }
                    }
                    Paint::Vector { x, y, graphic }
                        if y + graphic.height() > scroll_y && *y < viewport_bottom =>
                    {
                        canvas.vector(*x, *y - scroll_y, graphic)
                    }
                    _ => {}
                }
            }
        }
        let links = list
            .links
            .iter()
            .enumerate()
            .filter_map(|(position, link)| {
                let scroll_y = if list
                    .fixed_links
                    .iter()
                    .any(|&(start, end)| (start..end).contains(&position))
                {
                    0.0
                } else {
                    scroll_y
                };
                let viewport_bottom = scroll_y + viewport.1;
                let top = link.y.max(scroll_y);
                let bottom = (link.y + link.height).min(viewport_bottom);
                (bottom > top).then(|| Link {
                    x: link.x,
                    y: top - scroll_y,
                    width: link.width,
                    height: bottom - top,
                    href: link.href.clone(),
                })
            })
            .collect();
        let raster = started.elapsed();
        Ok(Frame {
            pixels,
            links,
            hits,
            videos,
            title,
            scroll_y,
            content_height: list.content_height,
            timings: Timings {
                parse: self.parse,
                script: self.script,
                style,
                layout: layout_time,
                raster,
            },
        })
    }
}

#[cfg(test)]
fn render(body: &[u8], width: u32, height: u32, scale: f64) -> Result<Frame, String> {
    RenderDocument::new(body, false)?.paint(width, height, scale)
}

fn document_title(nodes: &[Node]) -> Option<String> {
    const MAX_TITLE_CHARS: usize = 256;
    let title = html::preorder(nodes, 0)
        .map(|id| &nodes[id])
        .find(|node| node.name() == "title")?;
    let text = title
        .children
        .iter()
        .find_map(|&id| match &nodes[id].kind {
            Kind::Text(text) => Some(text),
            _ => None,
        })?;
    let mut result = String::new();
    let mut count = 0;
    for word in text.split(html::html_space).filter(|word| !word.is_empty()) {
        if count >= MAX_TITLE_CHARS - 1 {
            break;
        }
        if !result.is_empty() {
            result.push(' ');
            count += 1;
        }
        for character in word.chars().take(MAX_TITLE_CHARS - count) {
            result.push(character);
            count += 1;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn page_background(nodes: &[Node], styles: &[Style], dark: bool) -> u32 {
    ["html", "body"]
        .iter()
        .find_map(|&tag| {
            nodes
                .iter()
                .position(|node| node.name() == tag)
                .and_then(|index| styles[index].background)
                .filter(|color| color & 255 != 0)
        })
        .unwrap_or(if dark { 0x121214ff } else { 0xffffffff })
}

enum Paint {
    Hit {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
    },
    Canvas {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
    },
    Video {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
    },
    Fill {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        color: u32,
    },
    /// Background, gradient, borders and shadows of one CSS box.
    Box(Box<boxes::Decor>),
    ClipPush {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radii: [f64; 4],
    },
    ClipPop,
    OpacityPush(f64),
    OpacityPop,
    /// Items between these markers keep their viewport position when the page scrolls.
    FixedStart,
    FixedEnd,
    Line {
        x: f64,
        baseline: f64,
        line: Line,
        targets: Vec<InlineHit>,
    },
    Vector {
        x: f64,
        y: f64,
        graphic: svg::Graphic,
    },
}

struct InlineHit {
    left: f64,
    right: f64,
    top: f64,
    height: f64,
    element: usize,
}

struct Layout<'a> {
    document: &'a dom::Document,
    nodes: &'a [Node],
    styles: &'a [Style],
    viewport: (f64, f64),
    paint: Vec<Paint>,
    hrefs: Vec<&'a str>,
    links: Vec<Link>,
    track_hits: bool,
    dark: bool,
    /// Set while laying out an inline-level box so an `auto` width shrinks to
    /// its content.
    shrink_to_fit: bool,
    /// Out-of-flow boxes waiting for each open containing block; index 0 is
    /// the initial containing block.
    frames: Vec<Vec<position::Pending>>,
    fixed_links: Vec<(usize, usize)>,
    /// Bottom margins of a box's last in-flow descendants that collapsed
    /// through its bottom edge, for the caller to merge with its own.
    escaped_bottom: Option<Margin>,
    /// Border-box width of the box most recently laid out by `block_with_link`.
    last_outer_width: f64,
    /// Border boxes of the laid-out elements, for scripts' geometry queries.
    rects: HashMap<usize, [f64; 4]>,
}

struct Flow {
    x: f64,
    y: f64,
    width: f64,
    containing_height: Option<f64>,
    trailing_margin: Option<Margin>,
    /// The first child's top margin was already merged into this box's own
    /// when the box was positioned.
    first_top_included: bool,
    inline: Inline,
    text: TextStyle,
}

impl Flow {
    fn advance_margin(&mut self) {
        self.y += self.trailing_margin.take().map_or(0.0, Margin::value);
    }
}

/// Background, border and padding of an inline element, painted behind the
/// text between its two spacer atoms.
struct Deco {
    first: usize,
    last: usize,
    style: Style,
    margin: (f64, f64),
}

#[derive(Default)]
struct Inline {
    decos: Vec<Deco>,
    runs: Vec<Run>,
    space: Option<(TextStyle, Option<usize>, Option<usize>)>,
}

struct Run {
    text: String,
    style: TextStyle,
    link: Option<usize>,
    element: Option<usize>,
    /// Set for inline-level boxes (inline-block, replaced elements, form
    /// controls): the run is one placeholder character reserving the box.
    atom: Option<Atom>,
}

struct Atom {
    width: f64,
    ascent: f64,
    descent: f64,
    fragment: flex::Fragment,
}

impl Inline {
    fn push(&mut self, text: &str, style: TextStyle, link: Option<usize>, element: Option<usize>) {
        if let Some(last) = self.runs.last_mut().filter(|last| {
            last.atom.is_none()
                && last.style == style
                && last.link == link
                && last.element == element
        }) {
            last.text.push_str(text);
        } else {
            self.runs.push(Run {
                text: text.to_owned(),
                style,
                link,
                element,
                atom: None,
            });
        }
    }

    fn push_atom(
        &mut self,
        atom: Atom,
        style: TextStyle,
        link: Option<usize>,
        element: Option<usize>,
    ) {
        if let Some((style, link, element)) = self.space.take() {
            if !self.runs.is_empty() {
                self.push(" ", style, link, element);
            }
        }
        self.runs.push(Run {
            text: "\u{fffc}".to_owned(),
            style,
            link,
            element,
            atom: Some(atom),
        });
    }

    fn append(
        &mut self,
        text: &str,
        style: TextStyle,
        link: Option<usize>,
        element: Option<usize>,
    ) {
        let transformed;
        let text = match style.transform {
            TextTransform::None => text,
            TextTransform::Upper => {
                transformed = text.to_uppercase();
                &transformed
            }
            TextTransform::Lower => {
                transformed = text.to_lowercase();
                &transformed
            }
            TextTransform::Capitalize => {
                let mut previous_letter = false;
                transformed = text
                    .chars()
                    .flat_map(|c| {
                        let word_start = !previous_letter && c.is_alphanumeric();
                        previous_letter = c.is_alphanumeric() || c == '\'';
                        if word_start {
                            c.to_uppercase().collect::<Vec<_>>()
                        } else {
                            vec![c]
                        }
                    })
                    .collect::<String>();
                &transformed
            }
        };
        match style.white_space {
            WhiteSpace::Normal => self.append_collapsed(text, style, link, element, " "),
            WhiteSpace::Nowrap => self.append_collapsed(text, style, link, element, "\u{a0}"),
            WhiteSpace::PreLine => {
                for (number, line) in text.split('\n').enumerate() {
                    if number > 0 {
                        self.space = None;
                        self.push("\n", style, link, element);
                    }
                    self.append_collapsed(line, style, link, element, " ");
                }
            }
            WhiteSpace::Pre | WhiteSpace::PreWrap => {
                if let Some((style, link, element)) = self.space.take() {
                    self.push(" ", style, link, element);
                }
                let wrap = style.white_space == WhiteSpace::PreWrap;
                let mut out = String::with_capacity(text.len());
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\r' => {}
                        '\t' => out.push_str(&"\u{a0}".repeat(8)),
                        ' ' if wrap && chars.peek() != Some(&' ') && !out.ends_with('\u{a0}') => {
                            out.push(' ');
                        }
                        ' ' => out.push('\u{a0}'),
                        c => out.push(c),
                    }
                }
                if !out.is_empty() {
                    self.push(&out, style, link, element);
                }
            }
        }
    }

    /// Normal white-space processing: runs of white space collapse into one `space`.
    fn append_collapsed(
        &mut self,
        text: &str,
        style: TextStyle,
        link: Option<usize>,
        element: Option<usize>,
        space: &str,
    ) {
        let mut start = None;
        for (index, character) in text.char_indices() {
            if html::html_space(character) {
                if let Some(start) = start.take() {
                    self.push(&text[start..index], style, link, element);
                }
                if !self.runs.is_empty() {
                    self.space.get_or_insert((style, link, element));
                }
            } else if start.is_none() {
                if let Some((style, link, element)) = self.space.take() {
                    self.push(space, style, link, element);
                }
                start = Some(index);
            }
        }
        if let Some(start) = start {
            self.push(&text[start..], style, link, element);
        }
    }
}

impl<'a> Layout<'a> {
    fn new(
        document: &'a dom::Document,
        nodes: &'a [Node],
        styles: &'a [Style],
        viewport: (f64, f64),
    ) -> Self {
        Self {
            document,
            nodes,
            styles,
            viewport,
            paint: Vec::new(),
            hrefs: Vec::new(),
            links: Vec::new(),
            track_hits: false,
            dark: false,
            shrink_to_fit: false,
            frames: Vec::new(),
            fixed_links: Vec::new(),
            escaped_bottom: None,
            last_outer_width: 0.0,
            rects: HashMap::new(),
        }
    }

    fn length(&self, value: Length, box_width: f64, style: Style) -> Option<f64> {
        value.resolve(box_width, style.text.size, self.viewport)
    }

    fn block(&mut self, index: usize, x: f64, y: f64, available: f64) -> Result<f64, String> {
        self.block_with_link(index, x, y, available, None, None)
    }

    fn block_with_link(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        available: f64,
        containing_height: Option<f64>,
        inherited_link: Option<usize>,
    ) -> Result<f64, String> {
        let bottom = self.block_inner(index, x, y, available, containing_height, inherited_link)?;
        if self.rects.len() < 20_000 && !self.nodes[index].name().is_empty() {
            self.rects
                .insert(index, [x, y, self.last_outer_width, (bottom - y).max(0.0)]);
        }
        Ok(bottom)
    }

    fn block_inner(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        available: f64,
        containing_height: Option<f64>,
        inherited_link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let padding = self.insets(index, available);
        let [_, right, _, left] = padding;
        let [_, mr, _, ml] = style
            .margin
            .map(|value| self.length(value, available, style));
        let auto_width = available - ml.unwrap_or(0.0) - mr.unwrap_or(0.0) - left - right;
        let shrink = std::mem::take(&mut self.shrink_to_fit);
        let (ml, mr) = if shrink {
            (Some(ml.unwrap_or(0.0)), Some(mr.unwrap_or(0.0)))
        } else {
            (ml, mr)
        };
        let preferred_width = self.length(style.width, available, style);
        let preferred_height = self.definite(style.height, containing_height, style);
        let (extra_width, extra_height) = if style.border_box {
            (left + right, padding[0] + padding[2])
        } else {
            (0.0, 0.0)
        };
        let mut preferred_width = preferred_width.map(|w| (w - extra_width).max(0.0));
        let preferred_height = preferred_height.map(|h| (h - extra_height).max(0.0));
        if preferred_width.is_none()
            && (shrink || self.nodes[index].name() == "button" || style.display == Display::Table)
            && self
                .preferred_media_size(index, None, None, available)
                .0
                .is_none()
        {
            preferred_width = Some(self.intrinsic_width(index)?.min(auto_width.max(0.0)));
        }
        let (preferred_width, preferred_height) =
            self.preferred_media_size(index, preferred_width, preferred_height, available);
        let width = self
            .limits(style.min_width, style.max_width, Some(available), style)
            .shrink(extra_width)
            .clamp(preferred_width.unwrap_or(auto_width));
        let unused = available - (width + left + right + ml.unwrap_or(0.0) + mr.unwrap_or(0.0));
        let x = x + ml.unwrap_or_else(|| {
            if mr.is_none() {
                unused.max(0.0) / 2.0
            } else {
                unused.max(0.0)
            }
        });
        self.last_outer_width = width + left + right;
        let collapse = self.collapses_through(index);
        let area = flex::BoxArea {
            collapse,
            x,
            y,
            width,
            height: preferred_height,
            padding,
            height_limits: self
                .limits(style.min_height, style.max_height, containing_height, style)
                .shrink(extra_height),
        };
        let paint_start = self.paint.len();
        let links_start = self.links.len();
        let end = self.box_contents(index, area, inherited_link)?;
        self.shift_relative(
            index,
            available,
            containing_height,
            paint_start,
            links_start,
        );
        Ok(end)
    }

    fn flow(&mut self, index: usize, flow: &mut Flow, link: Option<usize>) -> Result<(), String> {
        let style = self.styles[index];
        if style.display == Display::None {
            return Ok(());
        }
        if position::is_out_of_flow(&style) && !matches!(self.nodes[index].kind, Kind::Text(_)) {
            let pending = flow.trailing_margin.map_or(0.0, Margin::value);
            let (x, y) = (flow.x, flow.y + pending);
            self.defer_absolute(index, x, y, link);
            return Ok(());
        }
        let replaced = is_replaced(self.nodes[index].name());
        if matches!(
            style.display,
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable
        ) || (replaced && style.display == Display::Inline)
        {
            return self.inline_atom(index, flow, link);
        }
        if !matches!(style.display, Display::Inline) {
            self.flush(flow)?;
            if self.is_empty_block(index, 0) {
                // A box without height lets its own margins collapse together
                // and with the neighbours'.
                let mut margin = flow.trailing_margin.take().unwrap_or_default();
                margin.merge(self.empty_margins(index, flow.width, 0));
                flow.trailing_margin = Some(margin);
                return Ok(());
            }
            let included = std::mem::take(&mut flow.first_top_included);
            let mut margin = flow.trailing_margin.take().unwrap_or_default();
            if !included {
                margin.merge(self.top_chain(index, flow.width));
            }
            flow.y += margin.value();
            flow.y = self.block_with_link(
                index,
                flow.x,
                flow.y,
                flow.width,
                flow.containing_height,
                link,
            )?;
            let mut bottom = Margin::of(
                self.length(style.margin[2], flow.width, style)
                    .unwrap_or(0.0),
            );
            if let Some(escaped) = self.escaped_bottom.take() {
                bottom.merge(escaped);
            }
            flow.trailing_margin = Some(bottom);
            return Ok(());
        }
        let node = &self.nodes[index];
        if let Kind::Text(text) = &node.kind {
            let element = if self.track_hits { node.parent } else { None };
            flow.inline.append(text, style.text, link, element);
            return Ok(());
        }
        if node.name() == "br" {
            if flow.inline.runs.is_empty() {
                flow.advance_margin();
                flow.y += style
                    .text
                    .line_height
                    .resolve(style.text.size)
                    .unwrap_or(style.text.size * 1.2);
            } else {
                self.flush(flow)?;
            }
            return Ok(());
        }
        let link = self.href_for(index, link);
        let open = self.open_decoration(index, flow, link);
        for &child in &node.children {
            self.flow(child, flow, link)?;
        }
        if let Some((first, margin)) = open {
            self.close_decoration(index, flow, link, first, margin);
        }
        Ok(())
    }

    fn spacer(flow: &mut Flow, width: f64, style: TextStyle, link: Option<usize>) {
        let atom = Atom {
            width: width.max(0.0),
            ascent: 0.0,
            descent: 0.0,
            fragment: flex::Fragment {
                paint: Vec::new(),
                links: Vec::new(),
            },
        };
        flow.inline.push_atom(atom, style, link, None);
    }

    /// Reserves the left margin, border and padding of an inline element that
    /// paints a box or has horizontal spacing. Returns the spacer's run index.
    fn open_decoration(
        &mut self,
        index: usize,
        flow: &mut Flow,
        link: Option<usize>,
    ) -> Option<(usize, (f64, f64))> {
        let style = self.styles[index];
        let insets = self.insets(index, flow.width);
        let margin = (
            self.length(style.margin[3], flow.width, style)
                .unwrap_or(0.0),
            self.length(style.margin[1], flow.width, style)
                .unwrap_or(0.0),
        );
        let paints = Decor::new(&style, 0.0, 0.0, 1.0, self.viewport).visible();
        if !paints && insets[1] == 0.0 && insets[3] == 0.0 && margin == (0.0, 0.0) {
            return None;
        }
        Self::spacer(flow, margin.0 + insets[3], style.text, link);
        Some((flow.inline.runs.len() - 1, margin))
    }

    fn close_decoration(
        &mut self,
        index: usize,
        flow: &mut Flow,
        link: Option<usize>,
        first: usize,
        margin: (f64, f64),
    ) {
        let style = self.styles[index];
        let insets = self.insets(index, flow.width);
        Self::spacer(flow, margin.1 + insets[1], style.text, link);
        let last = flow.inline.runs.len() - 1;
        // A block inside the inline element flushed the runs the opening spacer belonged to.
        if first >= last {
            return;
        }
        flow.inline.decos.push(Deco {
            first,
            last,
            style,
            margin,
        });
    }

    /// May the margins of this box's first and last in-flow children collapse
    /// through its edges (a plain block that does not establish a new
    /// formatting context)?
    fn collapses_through(&self, index: usize) -> bool {
        let style = self.styles[index];
        let node = &self.nodes[index];
        matches!(style.display, Display::Block | Display::ListItem)
            && !style.flow_root
            && !style.clip
            && node.parent.is_some()
            && node.name() != "html"
            && !is_replaced(node.name())
    }

    /// First in-flow child that is a block-level box whose top margin
    /// adjoins this box's top margin.
    fn first_block_child(&self, index: usize) -> Option<usize> {
        for &child in &self.nodes[index].children {
            let style = self.styles[child];
            if style.display == Display::None
                || matches!(&self.nodes[child].kind, Kind::Text(text) if text.chars().all(html::html_space))
                || matches!(
                    style.position,
                    css::Position::Absolute | css::Position::Fixed
                )
            {
                continue;
            }
            let block = matches!(
                style.display,
                Display::Block | Display::Flex | Display::Grid | Display::ListItem | Display::Table
            ) && !matches!(self.nodes[child].kind, Kind::Text(_));
            if !block || is_replaced(self.nodes[child].name()) || self.is_empty_block(child, 0) {
                return None;
            }
            return Some(child);
        }
        None
    }

    /// The margins adjoining a block's top edge: its own and those of its
    /// first descendants that collapse through.
    fn top_chain(&self, index: usize, width: f64) -> Margin {
        let style = self.styles[index];
        let mut margin = Margin::of(self.length(style.margin[0], width, style).unwrap_or(0.0));
        let mut current = index;
        for _ in 0..64 {
            if !self.collapses_through(current) || self.insets(current, width)[0] != 0.0 {
                break;
            }
            let Some(child) = self.first_block_child(current) else {
                break;
            };
            let child_style = self.styles[child];
            margin.merge(Margin::of(
                self.length(child_style.margin[0], width, child_style)
                    .unwrap_or(0.0),
            ));
            current = child;
        }
        margin
    }

    /// A block with nothing in it: no height, border, padding or content.
    fn is_empty_block(&self, index: usize, depth: usize) -> bool {
        let style = self.styles[index];
        let node = &self.nodes[index];
        if depth > 8
            || position::is_out_of_flow(&style)
            || !matches!(style.display, Display::Block | Display::ListItem)
            || style.flow_root
            || style.clip
            || is_replaced(node.name())
            || !matches!(node.kind, Kind::Element { .. })
            || !matches!(style.height, Length::Auto | Length::Px(0.0))
            || !matches!(style.min_height, Length::Auto | Length::Px(0.0))
            || style.border_widths().iter().any(|w| *w > 0.0)
            || style
                .padding
                .iter()
                .any(|p| !matches!(p, Length::Px(v) if *v == 0.0))
            || node.name() == "hr"
            || style.aspect.is_some()
        {
            return false;
        }
        node.children.iter().all(|&child| {
            let child_style = self.styles[child];
            child_style.display == Display::None
                || matches!(&self.nodes[child].kind, Kind::Text(text) if text.chars().all(html::html_space))
                || (!matches!(self.nodes[child].kind, Kind::Text(_))
                    && self.is_empty_block(child, depth + 1))
        })
    }

    fn empty_margins(&self, index: usize, width: f64, depth: usize) -> Margin {
        let style = self.styles[index];
        let mut margin = Margin::of(self.length(style.margin[0], width, style).unwrap_or(0.0));
        margin.merge(Margin::of(
            self.length(style.margin[2], width, style).unwrap_or(0.0),
        ));
        if depth < 8 {
            for &child in &self.nodes[index].children {
                if self.styles[child].display != Display::None
                    && !matches!(self.nodes[child].kind, Kind::Text(_))
                {
                    margin.merge(self.empty_margins(child, width, depth + 1));
                }
            }
        }
        margin
    }

    /// Lays an inline-level box out on its own and queues it on the line.
    fn inline_atom(
        &mut self,
        index: usize,
        flow: &mut Flow,
        link: Option<usize>,
    ) -> Result<(), String> {
        if self.paint.len() >= MAX_PAINT_ITEMS {
            return Err("Document contains too many painted items".into());
        }
        let style = self.styles[index];
        let margin = style
            .margin
            .map(|value| self.length(value, flow.width, style).unwrap_or(0.0));
        let paint_start = self.paint.len();
        let links_start = self.links.len();
        self.shrink_to_fit = true;
        let end = self.block_with_link(index, 0.0, margin[0], flow.width, None, link)?;
        self.shrink_to_fit = false;
        let width = self.last_outer_width + margin[1] + margin[3];
        let fragment = flex::Fragment {
            paint: self.paint.split_off(paint_start),
            links: self.links.split_off(links_start),
        };
        let height = end + margin[2];
        let media = matches!(self.nodes[index].name(), "svg" | "canvas" | "video" | "img");
        let text_baseline = (!media)
            .then(|| {
                fragment.paint.iter().rev().find_map(|item| match item {
                    Paint::Line { baseline, .. } => Some(*baseline),
                    _ => None,
                })
            })
            .flatten();
        let ascent = match (style.vertical_align, text_baseline) {
            (VerticalAlign::Middle, _) => height / 2.0 + style.text.size * 0.25,
            (_, Some(baseline)) => baseline,
            (_, None) => height - margin[2],
        };
        let atom = Atom {
            width,
            ascent: ascent.max(0.0),
            descent: (height - ascent).max(0.0),
            fragment,
        };
        let element = if self.track_hits { Some(index) } else { None };
        flow.inline.push_atom(atom, flow.text, link, element);
        Ok(())
    }

    fn flush(&mut self, flow: &mut Flow) -> Result<(), String> {
        flow.inline.space = None;
        if flow.inline.runs.is_empty() {
            return Ok(());
        }
        flow.advance_margin();
        let mut runs = std::mem::take(&mut flow.inline.runs);
        let decos = std::mem::take(&mut flow.inline.decos);
        if flow.width <= 0.0 {
            return Ok(());
        }
        let starts = run_starts(&runs);
        let atoms = atom_offsets(&runs);
        let mut atom_cursor = 0;
        let strut = font_metrics(flow.text.size, flow.text.flags);
        let (native_runs, spans, elements, length) = text_runs(&runs);
        let text = Paragraph::new(&native_runs)?;
        let mut start = 0;
        let mut link_index = 0;
        let mut element_index = 0;
        // Decorations by the UTF-16 range they cover. `entering` lists them by start so each line
        // only looks at the ones that overlap it, not every decoration of the paragraph.
        let ranges: Vec<(usize, usize)> = decos
            .iter()
            .map(|deco| (starts[deco.first], starts[deco.last] + 1))
            .collect();
        let mut entering: Vec<usize> = (0..decos.len()).collect();
        entering.sort_by_key(|&index| ranges[index].0);
        let mut next_entering = 0;
        let mut active: Vec<usize> = Vec::new();
        while start < length {
            if self.paint.len() >= MAX_PAINT_ITEMS {
                return Err("Document contains too many painted items".into());
            }
            let line_width =
                if matches!(flow.text.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
                    1.0e7
                } else {
                    flow.width
                };
            let (line, metrics) = text.break_line(start, length, line_width)?;
            let first_atom = atom_cursor;
            while atom_cursor < atoms.len() && atoms[atom_cursor].0 < metrics.next {
                atom_cursor += 1;
            }
            let has_atoms = atom_cursor > first_atom;
            let (mut ascent, mut descent) = (metrics.ascent, metrics.descent);
            if has_atoms {
                // The parent's strut always contributes to the line box.
                ascent = ascent.max(strut.0);
                descent = descent.max(strut.1);
            }
            let glyph_height = ascent + descent;
            let mut line_height = flow
                .text
                .line_height
                .resolve(flow.text.size)
                .unwrap_or(glyph_height + metrics.leading.max(0.0))
                .max(1.0);
            if has_atoms {
                line_height = line_height.max(glyph_height);
            }
            let baseline = flow.y + ascent + (line_height - glyph_height) / 2.0;
            let extra_width = (flow.width - metrics.width).max(0.0);
            let x = flow.x
                + match flow.text.align {
                    TextAlign::Start => 0.0,
                    TextAlign::Center => extra_width / 2.0,
                    TextAlign::End => extra_width,
                };
            for &(left, right, id) in &spans[link_index..] {
                if left >= metrics.next {
                    break;
                }
                if right > start {
                    let x1 = line.offset(left.max(start));
                    let x2 = line.offset(right.min(metrics.next));
                    self.link(x + x1.min(x2), x + x1.max(x2), flow.y, line_height, id);
                }
                if right <= metrics.next {
                    link_index += 1;
                }
            }
            let mut targets = Vec::new();
            for &(left, right, element) in &elements[element_index..] {
                if left >= metrics.next {
                    break;
                }
                if right > start {
                    let x1 = line.offset(left.max(start));
                    let x2 = line.offset(right.min(metrics.next));
                    targets.push(InlineHit {
                        left: x1.min(x2),
                        right: x1.max(x2),
                        top: flow.y - baseline,
                        height: line_height,
                        element,
                    });
                }
                if right <= metrics.next {
                    element_index += 1;
                }
            }
            let line_start = start;
            start = metrics.next;
            while next_entering < entering.len() && ranges[entering[next_entering]].0 < metrics.next
            {
                active.push(entering[next_entering]);
                next_entering += 1;
            }
            active.retain(|&index| ranges[index].1 > line_start);
            // Paint in document (closing) order, as before.
            active.sort_unstable();
            for &deco_index in &active {
                let deco = &decos[deco_index];
                let (from, to) = ranges[deco_index];
                let left = x
                    + line.offset(from.max(line_start))
                    + if from >= line_start {
                        deco.margin.0
                    } else {
                        0.0
                    };
                let right = x + line.offset(to.min(metrics.next))
                    - if to <= metrics.next {
                        deco.margin.1
                    } else {
                        0.0
                    };
                let insets = self.insets_of(&deco.style, flow.width);
                let (font_ascent, font_descent) =
                    font_metrics(deco.style.text.size, deco.style.text.flags);
                let mut decor = Decor::new(
                    &deco.style,
                    left,
                    baseline - font_ascent - insets[0],
                    right - left,
                    self.viewport,
                );
                decor.set_height(font_ascent + font_descent + insets[0] + insets[2]);
                if decor.visible() && self.paint.len() < MAX_PAINT_ITEMS {
                    self.paint.push(Paint::Box(Box::new(decor)));
                }
            }
            let places: Vec<(f64, usize)> = atoms[first_atom..atom_cursor]
                .iter()
                .map(|&(offset, run)| (line.offset(offset), run))
                .collect();
            // Layout has every offset it needs from the shaped line; keep only its text.
            text.compact(&line, line_start, metrics.next);
            self.paint.push(Paint::Line {
                x,
                baseline,
                line,
                targets,
            });
            for (offset, run) in places {
                if let Some(mut atom) = runs[run].atom.take() {
                    let mut fragment = std::mem::replace(
                        &mut atom.fragment,
                        flex::Fragment {
                            paint: Vec::new(),
                            links: Vec::new(),
                        },
                    );
                    flex::move_items(
                        &mut fragment.paint,
                        &mut fragment.links,
                        x + offset,
                        baseline - atom.ascent,
                    );
                    if self.paint.len() + fragment.paint.len() > MAX_PAINT_ITEMS {
                        return Err("Document contains too many painted items".into());
                    }
                    self.paint.append(&mut fragment.paint);
                    self.links.append(&mut fragment.links);
                }
            }
            flow.y += line_height;
        }
        Ok(())
    }

    fn link(&mut self, left: f64, right: f64, top: f64, height: f64, id: usize) {
        let x = left.max(0.0);
        let y = top.max(0.0);
        let width = right.min(self.viewport.0) - x;
        let height = top + height - y;
        if width > 0.0 && height > 0.0 {
            self.links.push(Link {
                x,
                y,
                width,
                height,
                href: self.hrefs[id].to_owned(),
            });
        }
    }
}

/// A set of adjoining vertical margins. They collapse to the largest positive
/// margin plus the most negative one.
#[derive(Clone, Copy, Default)]
struct Margin {
    positive: f64,
    negative: f64,
}

impl Margin {
    fn of(value: f64) -> Self {
        Self {
            positive: value.max(0.0),
            negative: value.min(0.0),
        }
    }

    fn merge(&mut self, other: Margin) {
        self.positive = self.positive.max(other.positive);
        self.negative = self.negative.min(other.negative);
    }

    fn value(self) -> f64 {
        self.positive + self.negative
    }
}

type Span = (usize, usize, usize);

fn add_span(spans: &mut Vec<Span>, id: Option<usize>, start: usize, end: usize) {
    if let Some(id) = id {
        if let Some(last) = spans
            .last_mut()
            .filter(|last| last.1 == start && last.2 == id)
        {
            last.1 = end;
        } else {
            spans.push((start, end, id));
        }
    }
}

fn is_replaced(name: &str) -> bool {
    matches!(
        name,
        "svg" | "canvas" | "video" | "button" | "input" | "select" | "textarea" | "img"
    )
}

/// UTF-16 offset at which each run starts.
fn run_starts(runs: &[Run]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(runs.len() + 1);
    let mut start = 0;
    for run in runs {
        starts.push(start);
        start += if run.text.is_ascii() {
            run.text.len()
        } else {
            run.text.encode_utf16().count()
        };
    }
    starts.push(start);
    starts
}

fn atom_offsets(runs: &[Run]) -> Vec<(usize, usize)> {
    let mut offsets = Vec::new();
    let mut start = 0;
    for (index, run) in runs.iter().enumerate() {
        if run.atom.is_some() {
            offsets.push((start, index));
        }
        start += if run.text.is_ascii() {
            run.text.len()
        } else {
            run.text.encode_utf16().count()
        };
    }
    offsets
}

fn text_runs(runs: &[Run]) -> (Vec<NativeRun>, Vec<Span>, Vec<Span>, usize) {
    let mut native = Vec::with_capacity(runs.len());
    let mut spans = Vec::new();
    let mut elements = Vec::new();
    let mut start = 0;
    for run in runs {
        native.push(NativeRun {
            text: run.text.as_ptr(),
            length: run.text.len(),
            size: run.style.size,
            color: run.style.color,
            flags: run.style.flags | if run.atom.is_some() { 64 } else { 0 },
            letter_spacing: run.style.letter_spacing,
            atom_width: run.atom.as_ref().map_or(0.0, |atom| atom.width),
            atom_ascent: run.atom.as_ref().map_or(0.0, |atom| atom.ascent),
            atom_descent: run.atom.as_ref().map_or(0.0, |atom| atom.descent),
        });
        let length = if run.text.is_ascii() {
            run.text.len()
        } else {
            run.text.encode_utf16().count()
        };
        let end = start + length;
        add_span(&mut spans, run.link, start, end);
        add_span(&mut elements, run.element, start, end);
        start = end;
    }
    (native, spans, elements, start)
}

/// Ascent and descent of the font a run with these properties uses.
fn font_metrics(size: f64, flags: u32) -> (f64, f64) {
    let mut out = [0.0; 3];
    unsafe { gust_font_metrics(size, flags, out.as_mut_ptr()) };
    (out[0], out[1])
}

#[repr(C)]
struct NativeRun {
    text: *const u8,
    length: usize,
    size: f64,
    color: u32,
    flags: u32,
    letter_spacing: f64,
    atom_width: f64,
    atom_ascent: f64,
    atom_descent: f64,
}

#[repr(C)]
#[derive(Default)]
struct LineMetrics {
    ascent: f64,
    descent: f64,
    leading: f64,
    width: f64,
    next: usize,
}

unsafe extern "C" {
    fn gust_canvas_new(pixels: *mut u8, width: usize, height: usize, scale: f64) -> *mut c_void;
    fn gust_canvas_drop(canvas: *mut c_void);
    fn gust_canvas_fill(canvas: *mut c_void, x: f64, y: f64, w: f64, h: f64, color: u32);
    fn gust_canvas_image(
        canvas: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        pixel_width: u32,
        pixel_height: u32,
        pixels: *const u8,
    );
    fn gust_canvas_line(canvas: *mut c_void, line: *mut c_void, x: f64, baseline: f64);
    fn gust_text_new(runs: *const NativeRun, count: usize) -> *mut c_void;
    fn gust_font_metrics(size: f64, flags: u32, out: *mut f64);
    fn gust_text_line(
        text: *mut c_void,
        start: usize,
        end: usize,
        width: f64,
        metrics: *mut LineMetrics,
    ) -> *mut c_void;
    fn gust_line_offset(line: *mut c_void, offset: usize) -> f64;
    fn gust_text_drop(text: *mut c_void);
    fn gust_line_drop(line: *mut c_void);
    fn gust_line_compact(line: *mut c_void, text: *mut c_void, start: usize, end: usize);
}

struct Canvas<'a> {
    handle: NonNull<c_void>,
    _pixels: &'a mut [u8],
}

impl<'a> Canvas<'a> {
    fn new(pixels: &'a mut [u8], width: u32, height: u32, scale: f64) -> Result<Self, String> {
        // The canvas borrows the whole pixel allocation until the native context is released.
        let handle =
            unsafe { gust_canvas_new(pixels.as_mut_ptr(), width as usize, height as usize, scale) };
        Ok(Self {
            handle: NonNull::new(handle).ok_or("Core Graphics could not create a frame")?,
            _pixels: pixels,
        })
    }

    fn fill(&self, x: f64, y: f64, width: f64, height: f64, color: u32) {
        unsafe { gust_canvas_fill(self.handle.as_ptr(), x, y, width, height, color) };
    }

    fn image(&self, rect: (f64, f64, f64, f64), size: (u32, u32), pixels: &[u8]) {
        let (x, y, width, height) = rect;
        let (w, h) = size;
        unsafe {
            gust_canvas_image(
                self.handle.as_ptr(),
                x,
                y,
                width,
                height,
                w,
                h,
                pixels.as_ptr(),
            )
        };
    }

    fn line(&self, x: f64, baseline: f64, line: &Line) {
        unsafe { gust_canvas_line(self.handle.as_ptr(), line.0.as_ptr(), x, baseline) };
    }

    fn vector(&self, x: f64, y: f64, graphic: &svg::Graphic) {
        graphic.paint(self.handle, x, y);
    }
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        unsafe { gust_canvas_drop(self.handle.as_ptr()) };
    }
}

struct Paragraph(NonNull<c_void>);

impl Paragraph {
    fn new(runs: &[NativeRun]) -> Result<Self, String> {
        // Core Text copies each UTF-8 run before returning the typesetter.
        let pointer = unsafe { gust_text_new(runs.as_ptr(), runs.len()) };
        Ok(Self(
            NonNull::new(pointer).ok_or("Core Text could not shape the text")?,
        ))
    }

    fn break_line(
        &self,
        start: usize,
        end: usize,
        width: f64,
    ) -> Result<(Line, LineMetrics), String> {
        let mut metrics = LineMetrics::default();
        let pointer = unsafe { gust_text_line(self.0.as_ptr(), start, end, width, &mut metrics) };
        let line = Line(NonNull::new(pointer).ok_or("Core Text could not break the line")?);
        if metrics.next <= start || metrics.next > end {
            return Err("Core Text returned an invalid line range".into());
        }
        Ok((line, metrics))
    }
}

impl Paragraph {
    /// Releases the shaped glyphs of `line`, which covers `start..end` of this paragraph. The line
    /// is shaped again if it is drawn or asked for an offset.
    fn compact(&self, line: &Line, start: usize, end: usize) {
        unsafe { gust_line_compact(line.0.as_ptr(), self.0.as_ptr(), start, end) };
    }
}

impl Drop for Paragraph {
    fn drop(&mut self) {
        unsafe { gust_text_drop(self.0.as_ptr()) };
    }
}

struct Line(NonNull<c_void>);

impl Line {
    fn offset(&self, offset: usize) -> f64 {
        unsafe { gust_line_offset(self.0.as_ptr(), offset) }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        unsafe { gust_line_drop(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_html_flows_to_dom_insertion_sinks() {
        let html = br#"<title>Before</title><div id='target'><b>Old</b></div><script>
            const policy = trustedTypes.createPolicy('renderer-fixture', {createHTML(value) { return value; }});
            const target = document.getElementById('target');
            target.innerHTML = policy.createHTML('<span>New</span>');
            target.insertAdjacentHTML('beforeend', policy.createHTML('<strong> HTML</strong>'));
            document.querySelector('title').textContent = target.textContent;
        </script>"#;
        let document = RenderDocument::new(html, true).unwrap();
        assert!(
            document.script_errors().is_empty(),
            "{:?}",
            document.script_errors()
        );
        assert_eq!(
            document.paint(200, 100, 1.0).unwrap().title.as_deref(),
            Some("New HTML")
        );
    }

    #[test]
    fn deferred_classic_scripts_run_after_parser_blocking_scripts_in_document_order() {
        let page = br#"
            <script defer src='first.js'></script>
            <script src='blocking.js'></script>
            <script defer>trace += 'inline ';</script>
            <script defer src='second.js'></script>
            <script defer async src='async.js'></script>
            <script defer integrity='sha256-invalid' src='integrity.js'></script>
            <script type='module' src='module.js'></script>
            <body id='result'></body>
        "#;
        let mut doc = RenderDocument::prepare(page, true).unwrap();
        assert_eq!(
            doc.external_scripts().collect::<Vec<_>>(),
            [
                (0, "first.js"),
                (1, "blocking.js"),
                (3, "second.js"),
                (4, "async.js"),
                (5, "integrity.js")
            ]
        );

        doc.provide_script(4, "document.body.textContent = trace + 'async';");
        doc.provide_script(5, "trace += 'integrity ';");
        doc.provide_script(3, "trace += 'second ';");
        doc.provide_script(1, "let trace = 'blocking ';");
        doc.provide_script(0, "trace += 'first ';");
        doc.run_scripts();

        assert!(doc.script_errors().is_empty(), "{:?}", doc.script_errors());
        let result = doc.document.by_id("result").unwrap();
        // Parser-blocking scripts, then deferred ones in order, then async scripts.
        assert_eq!(
            doc.document.text_content(result).as_deref(),
            Some("blocking inline first second integrity async")
        );
    }

    #[test]
    fn integrity_mismatches_drop_the_script_and_report_it() {
        let good = sri::base64_encode(&sri::Algorithm::Sha256.digest(b"window.ran = 'good';"));
        let other = sri::base64_encode(&sri::Algorithm::Sha256.digest(b"something else"));
        let page = format!(
            "<script src='good.js' integrity='sha256-{good}'></script>\
             <script src='bad.js' integrity='sha256-{other}'></script>\
             <body id='result'></body>"
        );
        let mut doc = RenderDocument::prepare(page.as_bytes(), true).unwrap();
        doc.provide_script(0, "window.ran = 'good';");
        doc.provide_script(1, "window.ran = 'bad';");
        doc.run_scripts();
        assert_eq!(doc.script_errors().len(), 1, "{:?}", doc.script_errors());
        assert!(
            doc.script_errors()[0].contains("bad.js"),
            "{:?}",
            doc.script_errors()
        );
        assert!(doc.script_errors()[0].contains("integrity"));
    }

    fn secure(csp: &str) -> SecurityContext {
        SecurityContext {
            url: "https://m.example.com/watch?v=1".into(),
            csp: csp.into(),
            user_agent: "Test/1.0".into(),
            cookies: "seen=1; other=2".into(),
        }
    }

    fn run_in(page: &str, csp: &str) -> RenderDocument {
        let mut doc = RenderDocument::prepare_in(page.as_bytes(), true, &secure(csp)).unwrap();
        let slots: Vec<_> = doc.external_scripts().map(|(slot, _)| slot).collect();
        for slot in slots {
            doc.provide_script(slot, "document.body.textContent += '[ext]';");
        }
        doc.run_scripts();
        doc
    }

    fn body_text(doc: &RenderDocument) -> String {
        let body = doc.document.body().unwrap();
        doc.document.text_content(body).unwrap_or_default()
    }

    const INSERTER: &str = "<body><p id=out></p><div id=holder></div><script nonce='n'>\
        var s = document.createElement('script');\
        s.setAttribute('nonce', 'n');\
        s.setAttribute('src', '/dyn.js');\
        s.onload = function () { document.getElementById('out').textContent += '[onload]'; };\
        s.onerror = function () { document.getElementById('out').textContent += '[onerror]'; };\
        document.getElementById('holder').appendChild(s);\
        var t = document.createElement('script');\
        t.setAttribute('nonce', 'n');\
        t.textContent = \"document.getElementById('out').textContent += '[inline]';\";\
        document.getElementById('holder').appendChild(t);\
        </script>";

    fn out(doc: &RenderDocument) -> String {
        let node = doc.document.by_id("out").unwrap();
        doc.document.text_content(node).unwrap_or_default()
    }

    #[test]
    fn inserted_inline_scripts_run_and_external_ones_wait_for_the_browser() {
        let mut doc = RenderDocument::prepare_in(
            INSERTER.as_bytes(),
            true,
            &secure("script-src 'nonce-n' 'strict-dynamic'"),
        )
        .unwrap();
        doc.run_scripts();
        assert_eq!(out(&doc), "[inline]", "{:?}", doc.script_errors());
        let fetches = doc.drain_script_fetches();
        assert_eq!(fetches.len(), 1, "{:?}", doc.script_errors());
        assert_eq!(fetches[0].url, "https://m.example.com/dyn.js");
        assert_eq!(fetches[0].cors, None);
        assert!(doc.drain_script_fetches().is_empty());

        let url = "https://m.example.com/dyn.js";
        assert!(doc.complete_inserted_script(
            fetches[0].token,
            Ok((
                "document.getElementById('out').textContent += '[dyn]';",
                url
            ))
        ));
        assert_eq!(
            out(&doc),
            "[inline][dyn][onload]",
            "{:?}",
            doc.script_errors()
        );
        // A token answers once.
        assert!(!doc.complete_inserted_script(fetches[0].token, Ok(("", url))));
    }

    #[test]
    fn a_failed_or_refused_inserted_script_fires_error_and_never_runs() {
        let policy = "script-src 'nonce-n' 'strict-dynamic'";
        let run = |response: Result<(&str, &str), &str>| {
            let mut doc =
                RenderDocument::prepare_in(INSERTER.as_bytes(), true, &secure(policy)).unwrap();
            doc.run_scripts();
            let token = doc.drain_script_fetches()[0].token;
            doc.complete_inserted_script(token, response);
            doc
        };
        let failed = run(Err("HTTP 404"));
        assert_eq!(out(&failed), "[inline][onerror]");
        assert!(failed.script_errors()[0].contains("HTTP 404"));
        // Redirected somewhere the policy does not trust is refused; strict-dynamic trusts the
        // script only while it stays where it was allowed to load from, so a redirect is checked.
        let redirected = run(Ok((
            "document.getElementById('out').textContent += '[bad]';",
            "not a url",
        )));
        assert_eq!(out(&redirected), "[inline][onerror]");
        // Integrity metadata is checked against the bytes.
        let page = INSERTER.replace(
            "s.setAttribute('src', '/dyn.js');",
            "s.setAttribute('src', '/dyn.js'); s.setAttribute('integrity', 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=');",
        );
        let mut doc = RenderDocument::prepare_in(page.as_bytes(), true, &secure(policy)).unwrap();
        doc.run_scripts();
        let token = doc.drain_script_fetches()[0].token;
        doc.complete_inserted_script(
            token,
            Ok((
                "document.getElementById('out').textContent += '[x]';",
                "https://m.example.com/dyn.js",
            )),
        );
        assert_eq!(out(&doc), "[inline][onerror]");
        assert!(doc
            .script_errors()
            .iter()
            .any(|error| error.contains("integrity")));
    }

    #[test]
    fn inserted_scripts_obey_the_content_security_policy() {
        // A nonce the policy does not know blocks both the inline and the external script.
        let mut doc = RenderDocument::prepare_in(
            INSERTER.as_bytes(),
            true,
            &secure("script-src 'nonce-n' 'nonce-m'"),
        )
        .unwrap();
        doc.run_scripts();
        assert_eq!(doc.drain_script_fetches().len(), 1);
        let mut blocked = RenderDocument::prepare_in(
            INSERTER
                .replace("<script nonce='n'>", "<script>")
                .as_bytes(),
            true,
            &secure("script-src 'unsafe-inline'"),
        )
        .unwrap();
        blocked.run_scripts();
        assert!(
            blocked.drain_script_fetches().is_empty(),
            "{:?}",
            blocked.script_errors()
        );
        // The same page with a policy that allows only another origin queues nothing.
        let mut other = RenderDocument::prepare_in(
            INSERTER.as_bytes(),
            true,
            &secure("script-src 'unsafe-inline' https://cdn.example.net"),
        )
        .unwrap();
        other.run_scripts();
        let fetches = other.drain_script_fetches();
        assert!(
            fetches.is_empty(),
            "{fetches:?} {:?}",
            other.script_errors()
        );
        assert!(other
            .script_errors()
            .iter()
            .any(|error| error.contains("Content Security Policy")));
        // Without a policy, a script not made by createElement (innerHTML) never runs.
        let mut html = RenderDocument::prepare_in(
            b"<body><div id=d></div><script>document.getElementById('d').innerHTML = \"<script>document.title='x'</script>\";</script>",
            true,
            &secure(""),
        )
        .unwrap();
        html.run_scripts();
        assert!(html.drain_script_fetches().is_empty());
    }

    #[test]
    fn script_src_nonce_and_strict_dynamic_gate_inline_and_external_scripts() {
        let page = "<body></body>\
            <script nonce='abc'>document.body.textContent += '[nonced]';</script>\
            <script>document.body.textContent += '[plain]';</script>\
            <script nonce='abc' src='/ok.js'></script>\
            <script src='https://evil.example/x.js'></script>";
        let doc = run_in(page, "script-src 'nonce-abc' 'strict-dynamic'");
        assert_eq!(body_text(&doc), "[nonced][ext]");
        assert_eq!(doc.script_errors().len(), 2, "{:?}", doc.script_errors());
        assert!(doc.script_errors()[0].contains("Content Security Policy"));
        let prepared = RenderDocument::prepare_in(
            page.as_bytes(),
            true,
            &secure("script-src 'nonce-abc' 'strict-dynamic'"),
        )
        .unwrap();
        let urls: Vec<_> = prepared
            .external_scripts()
            .map(|(_, url)| url.to_owned())
            .collect();
        assert_eq!(urls, ["https://m.example.com/ok.js"]);
    }

    #[test]
    fn script_src_self_allows_same_origin_and_blocks_inline_and_eval() {
        let page = "<body></body><script src='/app.js'></script>\
            <script>document.body.textContent += '[inline]';</script>\
            <script src='https://cdn.example/x.js'></script>";
        let doc = run_in(page, "script-src 'self'");
        assert_eq!(body_text(&doc), "[ext]");
        assert_eq!(doc.script_errors().len(), 2, "{:?}", doc.script_errors());

        let page = "<body></body><script>\
            try { eval('1'); } catch (e) { document.body.textContent += e.name; }\
            try { new Function('return 1'); } catch (e) { document.body.textContent += e.name; }\
            </script>";
        let blocked = run_in(page, "script-src 'unsafe-inline'");
        assert_eq!(body_text(&blocked), "EvalErrorEvalError");
        let allowed = run_in(page, "script-src 'unsafe-inline' 'unsafe-eval'");
        assert_eq!(body_text(&allowed), "");
    }

    #[test]
    fn report_only_policy_headers_are_not_part_of_the_context() {
        // The browser never passes Content-Security-Policy-Report-Only: an empty policy allows.
        let page = "<body></body><script>document.body.textContent += '[inline]';</script>";
        assert_eq!(body_text(&run_in(page, "")), "[inline]");
    }

    #[test]
    fn meta_policies_apply_only_to_later_scripts() {
        let page = "<head><script>document.body.textContent += '[before]';</script>\
            <meta http-equiv='Content-Security-Policy' content=\"script-src 'none'\">\
            <script>document.body.textContent += '[after]';</script></head><body></body>";
        let doc = run_in(page, "");
        assert_eq!(body_text(&doc), "[before]");
        assert_eq!(doc.script_errors().len(), 1);
    }

    #[test]
    fn noscript_contents_are_not_scripts_when_scripting_is_on() {
        let page = "<body></body><noscript><script>document.body.textContent += '[ns]';</script></noscript>\
            <script>document.body.textContent += '[js]';</script>";
        let doc = run_in(page, "");
        assert_eq!(body_text(&doc), "[js]");
    }

    #[test]
    fn external_scripts_are_budgeted_at_sixty_four_and_cross_origin_integrity_needs_cors() {
        let many: String = (0..80)
            .map(|i| format!("<script src='/s{i}.js'></script>"))
            .collect();
        let doc = RenderDocument::prepare_in(many.as_bytes(), true, &secure("")).unwrap();
        assert_eq!(doc.external_scripts().count(), 64);

        let digest = sri::base64_encode(&sri::Algorithm::Sha256.digest(b"x"));
        let page = format!(
            "<script src='https://cdn.example/a.js' integrity='sha256-{digest}'></script>\
             <script src='https://cdn.example/b.js' integrity='sha256-{digest}' crossorigin></script>"
        );
        let doc = RenderDocument::prepare_in(page.as_bytes(), true, &secure("")).unwrap();
        let fetches: Vec<_> = doc.external_script_fetches().collect();
        assert_eq!(fetches.len(), 1);
        assert_eq!(fetches[0].url, "https://cdn.example/b.js");
        assert_eq!(fetches[0].cors, Some(CrossOrigin::Anonymous));
        assert_eq!(doc.script_errors().len(), 0);
    }

    #[test]
    fn trusted_types_policy_creation_follows_the_document_policy() {
        let page = "<body></body><script>\
            try { trustedTypes.createPolicy('good', {}); document.body.textContent += 'a'; }\
            catch (e) { document.body.textContent += 'A'; }\
            try { trustedTypes.createPolicy('bad', {}); document.body.textContent += 'b'; }\
            catch (e) { document.body.textContent += 'B'; }\
            try { document.body.innerHTML = '<i>x</i>'; document.body.textContent += 'c'; }\
            catch (e) { document.body.textContent += 'C'; }\
            </script>";
        let doc = run_in(
            page,
            "script-src 'unsafe-inline'; require-trusted-types-for 'script'; trusted-types good",
        );
        assert_eq!(body_text(&doc), "aBC");
    }

    #[test]
    fn document_cookie_reads_the_snapshot_and_queues_writes_for_the_browser() {
        let page = "<body></body><script>\
            var before = document.cookie;\
            document.cookie = 'theme=dark; Path=/';\
            document.cookie = 'seen=2';\
            document.cookie = 'tracker=1; HttpOnly';\
            document.body.textContent = before + ' | ' + document.cookie;\
            </script>";
        let mut doc = run_in(page, "");
        let text = body_text(&doc);
        assert!(text.starts_with("seen=1; other=2 | "), "{text}");
        assert!(
            text.contains("theme=dark") && text.contains("seen=2"),
            "{text}"
        );
        // The page's own HttpOnly write is queued like any other; the browser's jar refuses it.
        assert_eq!(
            doc.drain_cookie_writes(),
            ["theme=dark; Path=/", "seen=2", "tracker=1; HttpOnly"]
        );
        assert!(doc.drain_cookie_writes().is_empty());
    }

    #[test]
    fn documents_without_a_network_origin_have_no_document_cookie() {
        let page = "<body></body><script>document.cookie = 'a=1'; \
            document.body.textContent = String(document.cookie);</script>";
        let mut doc = RenderDocument::prepare(page.as_bytes(), true).unwrap();
        doc.run_scripts();
        assert!(doc.drain_cookie_writes().is_empty());
    }

    #[test]
    fn navigator_user_agent_is_the_one_the_browser_sends() {
        let page = "<body></body><script>document.body.textContent = navigator.userAgent;</script>";
        assert_eq!(body_text(&run_in(page, "")), "Test/1.0");
        let mut doc = RenderDocument::prepare(page.as_bytes(), true).unwrap();
        doc.run_scripts();
        // No browser told the document its user agent: the built-in default is reported.
        assert!(body_text(&doc).contains("Gust/"), "{}", body_text(&doc));
    }

    #[test]
    fn linked_stylesheets_cascade_in_document_order() {
        let page = br#"
            <link rel='stylesheet' href='before.css'>
            <style>body { background: red }</style>
            <link rel='StyleSheet' href='after.css'>
            <link rel='alternate stylesheet' href='alternate.css'>
            <template><link rel='stylesheet' href='template.css'></template>
            <body></body>
        "#;
        let mut doc = RenderDocument::prepare(page, false).unwrap();
        let links: Vec<_> = doc.external_stylesheets().collect();
        let [(before, "before.css"), (after, "after.css")] = links.as_slice() else {
            panic!("unexpected stylesheet links: {links:?}");
        };
        let (before, after) = (*before, *after);

        assert_eq!(
            &doc.paint(16, 16, 1.0).unwrap().pixels[..4],
            &[0, 0, 255, 255]
        );
        doc.provide_stylesheet(after, "body { background: blue }");
        doc.provide_stylesheet(before, "body { background: red }");
        assert_eq!(
            &doc.paint(16, 16, 1.0).unwrap().pixels[..4],
            &[255, 0, 0, 255]
        );
        doc.provide_stylesheet(after, "");
        doc.provide_stylesheet(before, "body { background: blue }");
        assert_eq!(
            &doc.paint(16, 16, 1.0).unwrap().pixels[..4],
            &[0, 0, 255, 255]
        );
    }

    #[test]
    fn meta_csp_limits_linked_stylesheets_to_allowed_policies() {
        for (policy, allowed) in [
            ("style-src 'none'", false),
            ("style-src 'self' 'unsafe-inline'; default-src 'none'", true),
            ("STYLE-SRC-ELEM 'SELF'; style-src 'none'", true),
            ("style-src-elem; style-src 'self'", false),
            ("default-src 'self'; style-src-attr 'none'", true),
            ("default-src https:", false),
            ("script-src 'none'", true),
            ("sandbox allow-same-origin; style-src 'self'", true),
            ("sandbox allow-scripts; style-src 'self'", false),
            ("style-src 'self'; style-src 'none'", true),
            ("style-src 'none'; style-src 'self'", false),
            ("style-src 'self', default-src 'none'", false),
            ("style-src 'self', script-src 'none'", true),
            ("style-src 'self' 'unclosed", false),
            ("", false),
        ] {
            let page = format!(
                r#"<html><head><link rel='stylesheet' href='before.css'>
                <meta http-equiv='Content-Security-Policy' content="{policy}">
                <link rel='stylesheet' href='after.css'><script src='main.js'></script>
                </head></html>"#,
            );
            let doc = RenderDocument::prepare(page.as_bytes(), true).unwrap();
            assert_eq!(
                doc.external_stylesheets().count(),
                if allowed { 2 } else { 0 },
                "{policy}"
            );
            assert!(doc.media_restricted);
        }
    }

    #[test]
    fn meta_csp_requires_all_policies_in_document_head() {
        let allow = r#"<meta http-equiv='Content-Security-Policy' content="style-src 'self'">"#;
        let deny = r#"<meta http-equiv='Content-Security-Policy' content="style-src-elem 'none'">"#;
        let link = "<link rel='stylesheet' href='site.css'>";
        for page in [
            format!("<head>{allow}{deny}{link}</head>"),
            format!("<head>{link}</head><body>{allow}</body>"),
            format!("<head><template><head>{allow}</head></template>{link}</head>"),
            format!("<head><meta http-equiv='Content-Security-Policy'>{link}</head>"),
        ] {
            let doc = RenderDocument::prepare(page.as_bytes(), false).unwrap();
            assert_eq!(doc.external_stylesheets().count(), 0, "{page}");
        }
    }

    #[test]
    fn inputs_paint_and_hit_independently_of_page_scripts() {
        let page = br#"<body style='margin:0'><form>
            <input id='hidden' type='HIDDEN' value='never paint' style='display:block'>
            <input id='password' type='password' style='width:100px;height:40px'>
            <button id='submit'><span id='label'>Go</span></button></form>"#;
        let mut doc = RenderDocument::new(page, false).unwrap();
        let password = doc.document.by_id("password").unwrap();
        let hidden = doc.document.by_id("hidden").unwrap();
        let submit = doc.document.by_id("submit").unwrap();
        let label = doc.document.by_id("label").unwrap();
        assert!(doc.input_is_password(password));
        assert!(doc.is_editable_input(password));
        assert!(!doc.is_editable_input(hidden));
        assert!(doc.form_submission(label, false).is_some());
        assert!(doc.form_submission(password, false).is_none());

        let empty = doc.paint(200, 100, 1.0).unwrap();
        let hit = empty
            .hits
            .iter()
            .find(|hit| hit.element == password)
            .unwrap();
        assert!(hit.width >= 100.0 && hit.height >= 40.0);
        assert!(empty.hits.iter().any(|hit| hit.element == submit));
        assert!(!empty.hits.iter().any(|hit| hit.element == hidden));

        doc.set_input_value(password, "aaaa".into()).unwrap();
        let first = doc.paint(200, 100, 1.0).unwrap();
        assert_ne!(first.pixels, empty.pixels);
        doc.set_input_value(password, "WWWW".into()).unwrap();
        let second = doc.paint(200, 100, 1.0).unwrap();
        assert_eq!(first.pixels, second.pixels);
        assert_eq!(doc.input_value(password), Some("WWWW"));
    }

    #[test]
    fn form_submission_preserves_control_order_and_submitter_overrides() {
        let page = br#"<input form='login' name='locale' value='en'>
          <form id='login' action='/default' method='get'>
            <input type='hidden' name='token' value='a&amp;b'>
            <input id='email' type='email' name='account' required>
            <input id='password' type='password' name='password' maxlength='4' required>
            <fieldset disabled><legend><input name='hint' value='allowed'></legend>
              <input name='ignored' value='disabled'></fieldset>
            <input name='account' value='alias' readonly>
            <input name='skip' form='missing'>
            <input name='remember' type='checkbox' checked>
            <input name='unchecked' type='checkbox'>
            <select name='language'><option>English</option><option value='ja' selected>Japanese</option></select>
            <template><input name='inert' value='ignored'></template>
            <button id='next' name='next' value='continue' formaction='/session' formmethod='POST'>Next</button>
            <button id='preview' formmethod='post'>Preview</button>
            <button id='unsafe'>Unsafe GET</button>
          </form>
          <input form='login' name='locale' value='zh'>"#;
        let mut doc = RenderDocument::new(page, false).unwrap();
        let email = doc.document.by_id("email").unwrap();
        let password = doc.document.by_id("password").unwrap();
        let next = doc.document.by_id("next").unwrap();
        let preview = doc.document.by_id("preview").unwrap();
        let unsafe_get = doc.document.by_id("unsafe").unwrap();
        assert!(doc.form_submission(next, false).is_none());
        doc.set_input_value(
            email,
            " alice@example.test
 "
            .into(),
        )
        .unwrap();
        doc.set_input_value(password, "ö🔒xz".into()).unwrap();

        let submission = doc.form_submission(email, true).unwrap();
        assert_eq!(submission.action, "/session");
        assert_eq!(submission.method, FormMethod::Post);
        assert_eq!(
            submission
                .fields
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect::<Vec<_>>(),
            [
                ("locale", "en"),
                ("token", "a&b"),
                ("account", "alice@example.test"),
                ("password", "ö🔒x"),
                ("hint", "allowed"),
                ("account", "alias"),
                ("remember", "on"),
                ("language", "ja"),
                ("next", "continue"),
                ("locale", "zh"),
            ]
        );
        let preview = doc.form_submission(preview, false).unwrap();
        assert_eq!(preview.action, "/default");
        assert_eq!(preview.method, FormMethod::Post);
        assert!(doc.form_submission(unsafe_get, false).is_none());
        assert!(!preview.fields.iter().any(|(key, _)| key == "next"));
    }

    #[test]
    fn forms_respect_meta_policy_and_allow_ordinary_get_forms() {
        let form = "<form action='/search'><input id='q' name='q' value='test'></form>";
        let doc = RenderDocument::new(form.as_bytes(), false).unwrap();
        let q = doc.document.by_id("q").unwrap();
        let submission = doc.form_submission(q, true).unwrap();
        assert_eq!(submission.action, "/search");
        assert_eq!(submission.method, FormMethod::Get);
        assert_eq!(submission.fields, [("q".into(), "test".into())]);

        let page = format!(
            "<meta http-equiv='Content-Security-Policy' content=\"default-src 'self'; form-action 'none'\">{form}"
        );
        let doc = RenderDocument::new(page.as_bytes(), false).unwrap();
        assert!(doc
            .form_submission(doc.document.by_id("q").unwrap(), true)
            .is_none());
    }

    #[test]
    fn button_box_paints_and_receives_clicks_outside_text_in_flex() {
        let page = br#"<body style='margin:0'><div style='display:flex;justify-content:end;width:200px'>
        <button id='b' style='width:100px;height:60px;background:red'>OK</button></div><script>
        document.body.addEventListener('click', () => { document.getElementById('b').style.background = 'blue'; });
        </script></body>"#;
        let mut doc = RenderDocument::new(page, true).unwrap();
        assert!(doc.script_errors().is_empty(), "{:?}", doc.script_errors());
        let frame = doc.paint(200, 100, 1.0).unwrap();
        assert_eq!(
            &frame.pixels[(50 * 200 + 190) * 4..][..4],
            &[0, 0, 255, 255]
        );
        let hit = frame
            .hits
            .iter()
            .rev()
            .find(|hit| {
                190.0 >= hit.x
                    && 190.0 < hit.x + hit.width
                    && 50.0 >= hit.y
                    && 50.0 < hit.y + hit.height
            })
            .unwrap();
        doc.click(hit.element, true);
        let updated = doc.paint(200, 100, 1.0).unwrap();
        assert_eq!(
            &updated.pixels[(50 * 200 + 190) * 4..][..4],
            &[255, 0, 0, 255]
        );
    }

    #[test]
    fn webgl_canvas_clear_composites_and_keeps_context_across_scripts() {
        let page = br#"<body style='margin:0;background:#ffffff'><canvas id='c' width='4' height='3' style='display:block;width:8px;height:6px'></canvas><script>
        let c = document.getElementById('c');
        let gl = c.getContext('webgl');
        gl.clearColor(1, 0, 0, 0.5);
        gl.clear(gl.COLOR_BUFFER_BIT);
        </script></body>"#;
        let document = RenderDocument::new(page, true).unwrap();
        assert!(
            document.script_errors().is_empty(),
            "{:?}",
            document.script_errors()
        );
        let frame = document.paint(16, 12, 1.0).unwrap();
        let pixel = &frame.pixels[(2 * 16 + 2) * 4..][..4];
        assert!(pixel[0] >= 125 && pixel[0] <= 128, "{pixel:?}");
        assert!(pixel[1] >= 125 && pixel[1] <= 128, "{pixel:?}");
        assert_eq!(pixel[2], 255);
        assert_eq!(pixel[3], 255);
        assert_eq!(
            &frame.pixels[(8 * 16 + 8) * 4..][..4],
            &[255, 255, 255, 255]
        );
    }

    #[test]
    fn paints_markup_in_viewport_and_preserves_word_wrapped_links() {
        let document = br#"
            <style>
                body { margin: 0; padding: 8px; background: #abc; font: 16px/1.5 system-ui; }
                p { margin: 0; text-align: center; }
                a:link { color: #123456; }
            </style>
            <body><p><a href="/field?a=1&amp;b=2">A winding riverside path</a></p>
        "#;
        let wide = render(document, 320, 160, 1.0).unwrap();
        let narrow = render(document, 140, 320, 2.0).unwrap();
        let background = [0xcc, 0xbb, 0xaa, 0xff];

        assert_eq!(wide.pixels.len(), 320 * 160 * 4);
        assert_eq!(&wide.pixels[..4], &background);
        assert!(wide
            .pixels
            .chunks_exact(4)
            .skip(8 * 320)
            .take(40 * 320)
            .any(|pixel| pixel != background));
        assert!(wide
            .pixels
            .chunks_exact(4)
            .skip(70 * 320)
            .all(|pixel| pixel == background));

        let [link] = &wide.links[..] else {
            panic!("expected a single link rectangle on the wide page");
        };
        assert_eq!(link.href, "/field?a=1&b=2");
        assert!(link.x > 8.0 && link.y < 40.0);
        assert!(narrow.links.len() > 1);
        assert!(narrow.links.iter().all(|link| link.x >= 0.0
            && link.x + link.width <= 70.0
            && link.href == "/field?a=1&b=2"));
    }

    #[test]
    fn hides_raw_script_and_head_content() {
        let document = br#"
            <head><title>  Example &amp;
            Domain  </title></head>
            <body style="margin:0"><script>let fake = "<a href='fake'>wrong</a>";</script>
            <p style="margin:0"><a href="real">One visible link</a></p></body>
        "#;
        let frame = render(document, 220, 70, 1.0).unwrap();
        assert_eq!(frame.title.as_deref(), Some("Example & Domain"));
        let [link] = &frame.links[..] else {
            panic!("only the body link should have a hit region");
        };
        assert_eq!(link.href, "real");
        assert_eq!(link.x, 0.0);
        assert_eq!(link.y, 0.0);
    }

    #[test]
    fn tiny_viewports_and_non_ascii_text_remain_renderable() {
        let document = r#"<body style="margin:0"><a href="page">🏔️ café 中文</a></body>"#;
        let frame = render(document.as_bytes(), 3, 220, 1.0).unwrap();
        assert_eq!(frame.pixels.len(), 3 * 220 * 4);
        assert!(frame.links.iter().all(|link| link.x + link.width <= 3.0));
        assert!(render(document.as_bytes(), 0, 220, 1.0).is_err());
        assert!(render(document.as_bytes(), 3, 220, f64::NAN).is_err());
    }

    /// Warm scroll cost: `cargo test --release --locked scroll_repaint_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scroll_repaint_cost() {
        let text =
            "Gust draws this paragraph with Core Text so the page scrolls through many windows. ";
        let mut body = String::from("<body style='margin:8px;font:16px Helvetica'>");
        for i in 0..3000 {
            body.push_str(&format!(
                "<p>{i}. {}<a href='#x'>link</a></p>",
                text.repeat(2)
            ));
        }
        let document = RenderDocument::new(body.as_bytes(), false).unwrap();
        let first = document.paint_at(1840, 1104, 2.0, 0.0).unwrap();
        println!(
            "first paint: layout {:?} raster {:?}, content {} px",
            first.timings.layout, first.timings.raster, first.content_height
        );
        for round in 0..3 {
            let started = Instant::now();
            let mut raster = Duration::ZERO;
            let steps = 100;
            for step in 0..steps {
                let frame = document
                    .paint_at(1840, 1104, 2.0, f64::from(step) * 40.0 + f64::from(round))
                    .unwrap();
                raster += frame.timings.raster;
            }
            println!(
                "round {round}: {:?} per scroll frame total, raster {:?}",
                started.elapsed() / steps,
                raster / steps
            );
        }
    }

    #[test]
    fn scrolls_to_content_below_the_fold_without_laying_it_out_again() {
        let page = format!(
            "<body style='margin:0'>{}<p><a href='/end'>End</a></p></body>",
            "<p>Paragraph</p>".repeat(30)
        );
        let document = RenderDocument::new(page.as_bytes(), false).unwrap();
        let top = document.paint_at(300, 100, 1.0, 0.0).unwrap();
        assert!(top.links.is_empty());
        assert!(top.content_height > 500.0);
        let bottom = document.paint_at(300, 100, 1.0, f64::MAX).unwrap();
        let [link] = &bottom.links[..] else {
            panic!("end link not visible")
        };
        assert_eq!(link.href, "/end");
        assert_eq!(bottom.scroll_y, top.content_height - 100.0);
        assert!(link.y >= 0.0 && link.y + link.height <= 100.0);
        assert_eq!(bottom.timings.layout, Duration::ZERO);
        assert_eq!(bottom.timings.style, Duration::ZERO);
    }

    #[test]
    fn caps_the_title_without_splitting_unicode() {
        let document = format!("<title>{}</title>", "字".repeat(300));
        let frame = render(document.as_bytes(), 3, 3, 1.0).unwrap();
        assert_eq!(frame.title.unwrap(), "字".repeat(256));
    }

    #[test]
    fn resolves_block_height_percentages_against_definite_parent_content_height() {
        let page = br#"<body style='margin:0;background:white'>
        <div style='height:80px;max-height:60px;padding:10px 0'>
          <div style='height:75%;max-height:50%;background:#333'></div>
          <div style='height:10%;min-height:25%;background:#999'></div>
        </div>
        <div style='min-height:40px'>
          <div style='height:50%;background:#333'></div>
        </div></body>"#;
        let frame = render(page, 100, 130, 1.0).unwrap();
        let pixel = |y: usize| &frame.pixels[(y * 100 + 50) * 4..][..4];
        assert_eq!(pixel(9), &[255, 255, 255, 255]);
        assert_eq!(pixel(10), &[51, 51, 51, 255]);
        assert_eq!(pixel(39), &[51, 51, 51, 255]);
        assert_eq!(pixel(40), &[153, 153, 153, 255]);
        assert_eq!(pixel(54), &[153, 153, 153, 255]);
        assert_eq!(pixel(55), &[255, 255, 255, 255]);
        assert_eq!(pixel(80), &[255, 255, 255, 255]);
    }
}

#[cfg(test)]
mod atom_tests {
    use super::*;

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * 200 + x) * 4;
        frame.pixels[offset..offset + 4].try_into().unwrap()
    }

    fn page(body: &str) -> Frame {
        let html = format!("<body style='margin:0;font:16px/20px Helvetica'>{body}");
        render(html.as_bytes(), 200, 80, 1.0).unwrap()
    }

    #[test]
    fn inline_blocks_share_a_line_and_shrink_to_fit() {
        let frame = page(
            "<span style='display:inline-block;width:30px;height:20px;background:red'></span>\
             <span style='display:inline-block;width:30px;height:20px;background:blue'></span>",
        );
        let row = (0..60).find(|&y| pixel(&frame, 10, y) == RED).unwrap();
        // The second box starts after the first plus one collapsed space.
        let blue = (0..200)
            .find(|&x| pixel(&frame, x, row + 5) == BLUE)
            .unwrap();
        assert!((30..45).contains(&blue), "{blue}");
        assert_eq!(pixel(&frame, 100, row + 5), WHITE);
    }

    #[test]
    fn inline_block_height_grows_the_line_box() {
        let frame = page(
            "<span style='display:inline-block;width:10px;height:50px;background:red'></span>x<div style='width:10px;height:10px;background:blue'></div>",
        );
        let below = (0..80).find(|&y| pixel(&frame, 5, y) == BLUE).unwrap();
        assert!(below >= 50, "{below}");
    }

    #[test]
    fn inline_blocks_wrap_to_the_next_line_when_the_row_is_full() {
        let frame = page(
            "<span style='display:inline-block;width:120px;height:10px;background:red'></span>\
             <span style='display:inline-block;width:120px;height:10px;background:blue'></span>",
        );
        let red = (0..80).find(|&y| pixel(&frame, 5, y) == RED).unwrap();
        let blue = (0..80).find(|&y| pixel(&frame, 5, y) == BLUE).unwrap();
        assert!(blue >= red + 10, "{red} {blue}");
    }

    #[test]
    fn replaced_elements_sit_on_the_text_baseline() {
        let frame =
            page("A<svg width='10' height='10'><rect width='10' height='10' fill='red'/></svg>B");
        let top = (0..80)
            .find(|&y| (10..14).any(|x| pixel(&frame, x, y) == RED))
            .unwrap();
        let bottom = (0..80)
            .rev()
            .find(|&y| (10..14).any(|x| pixel(&frame, x, y) == RED))
            .unwrap();
        assert!((8..=9).contains(&(bottom - top)), "{top} {bottom}");
        // The glyph baseline of a 20px line with a 16px font is about 15px down.
        assert!((10..=18).contains(&(bottom + 1)), "{bottom}");
    }

    #[test]
    fn inputs_and_buttons_flow_inline_with_their_labels() {
        let frame = page(
            "<label>Name <input style='width:50px;height:20px;background:red;border:0'></label>",
        );
        let row = (0..80)
            .find(|&y| (40..100).any(|x| pixel(&frame, x, y) == RED))
            .unwrap();
        assert!(row < 20, "{row}");
        let left = (0..200)
            .find(|&x| pixel(&frame, x, row + 5) == RED)
            .unwrap();
        assert!(left > 30, "{left}");
    }
}

#[cfg(test)]
mod margin_tests {
    use super::*;

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    fn column(body: &str) -> Vec<[u8; 4]> {
        let html = format!("<body style='margin:0'>{body}");
        let frame = render(html.as_bytes(), 40, 200, 1.0).unwrap();
        (0..200)
            .map(|y| frame.pixels[(y * 40 + 5) * 4..][..4].try_into().unwrap())
            .collect()
    }

    fn first(column: &[[u8; 4]], color: [u8; 4]) -> usize {
        column.iter().position(|&c| c == color).unwrap()
    }

    #[test]
    fn sibling_margins_collapse_to_the_larger_one() {
        let c = column(
            "<div style='height:10px;background:red;margin-bottom:20px'></div>\
             <div style='height:10px;background:blue;margin-top:30px'></div>",
        );
        assert_eq!(first(&c, BLUE), 10 + 30);
    }

    #[test]
    fn negative_margins_add_to_the_largest_positive_one() {
        let c = column(
            "<div style='height:10px;background:red;margin-bottom:20px'></div>\
             <div style='height:10px;background:blue;margin-top:-5px'></div>",
        );
        assert_eq!(first(&c, BLUE), 10 + 15);
    }

    #[test]
    fn a_parent_shares_its_first_childs_top_margin() {
        let c = column(
            "<div style='background:red;margin-top:10px'>\
             <div style='margin-top:30px;height:10px;background:blue'></div></div>",
        );
        assert_eq!(first(&c, BLUE), 30);
        assert_eq!(c[0], WHITE);
    }

    #[test]
    fn padding_or_a_new_formatting_context_stops_the_collapse() {
        let c = column(
            "<div style='background:red;padding-top:1px'>\
             <div style='margin-top:30px;height:10px;background:blue'></div></div>",
        );
        assert_eq!(first(&c, RED), 0);
        assert_eq!(first(&c, BLUE), 31);
        let c = column(
            "<div style='background:red;overflow:hidden'>\
             <div style='margin-top:30px;height:10px;background:blue'></div></div>",
        );
        assert_eq!(first(&c, RED), 0);
        assert_eq!(first(&c, BLUE), 30);
    }

    #[test]
    fn a_parent_shares_its_last_childs_bottom_margin() {
        let c = column(
            "<div style='background:red'><div style='height:10px;margin-bottom:30px'></div></div>\
             <div style='height:10px;background:blue;margin-top:5px'></div>",
        );
        assert_eq!(first(&c, RED), 0);
        assert_eq!(first(&c, BLUE), 10 + 30);
    }

    #[test]
    fn empty_blocks_collapse_their_own_margins_through() {
        let c = column(
            "<div style='height:10px;background:red'></div>\
             <div style='margin:30px 0 20px'></div>\
             <div style='height:10px;background:blue;margin-top:5px'></div>",
        );
        assert_eq!(first(&c, BLUE), 10 + 30);
    }

    #[test]
    fn body_margin_collapses_with_the_first_heading_margin() {
        let html = "<style>body{margin:8px} h1{margin:21px 0;font-size:10px;background:blue}</style><h1>x</h1>";
        let frame = render(html.as_bytes(), 40, 100, 1.0).unwrap();
        let row = (0..100)
            .position(|y| frame.pixels[(y * 40 + 20) * 4..][..4] == BLUE)
            .unwrap();
        assert_eq!(row, 21);
    }
}

#[cfg(test)]
mod inline_decoration_tests {
    use super::*;

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];

    fn frame(body: &str) -> Frame {
        let html = format!("<body style='margin:0;font:16px/24px Helvetica'>{body}");
        render(html.as_bytes(), 200, 60, 1.0).unwrap()
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        frame.pixels[(y * 200 + x) * 4..][..4].try_into().unwrap()
    }

    fn extent(frame: &Frame, color: [u8; 4]) -> (usize, usize, usize, usize) {
        let mut found = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..60 {
            for x in 0..200 {
                if pixel(frame, x, y) == color {
                    found = (
                        found.0.min(x),
                        found.1.min(y),
                        found.2.max(x),
                        found.3.max(y),
                    );
                }
            }
        }
        found
    }

    #[test]
    fn inline_backgrounds_cover_the_text_and_its_padding() {
        let plain = frame("<span>ab</span>");
        let padded = frame("<span style='background:red;padding:0 10px'>ab</span>");
        let (left, top, right, bottom) = extent(&padded, RED);
        // Content area of the font, not the 24px line box.
        assert!((16..=20).contains(&(bottom - top + 1)), "{top} {bottom}");
        assert!(top >= 2, "{top}");
        // Ten pixels of padding on each side widen the painted box.
        assert!(left < 2 && right >= 20 + 10, "{left} {right}");
        assert_eq!(extent(&plain, RED).2, 0);
    }

    #[test]
    fn a_block_inside_a_decorated_inline_does_not_leave_a_dangling_decoration() {
        // Found by fuzzing: the block flushed the runs that held the inline's opening spacer.
        let f = frame("<span style='background:red;padding:0 4px'>a<div>b</div>c</span>d");
        assert_eq!(f.pixels.len(), 200 * 60 * 4);
    }

    #[test]
    fn many_decorated_inlines_in_one_paragraph_each_paint() {
        let body = "<span style='background:red;padding:0 2px'>ab</span> ".repeat(200);
        let f = frame(&body);
        assert!(extent(&f, RED).2 > 0);
    }

    #[test]
    fn inline_padding_and_margin_push_neighbouring_text_aside() {
        let a = frame("x<b style='margin:0 7px;padding:0 5px'>y</b>z");
        let b = frame("x<b>y</b>z");
        let text_right = |f: &Frame| {
            (0..200)
                .rev()
                .find(|&x| (0..60).any(|y| pixel(f, x, y) != WHITE))
                .unwrap()
        };
        assert!((text_right(&a) as i32 - text_right(&b) as i32 - 24).abs() <= 1);
    }

    #[test]
    fn inline_borders_and_radius_paint_around_the_text() {
        let f =
            frame("<span style='border:2px solid red;border-radius:6px;padding:1px 4px'>hi</span>");
        let (left, top, right, bottom) = extent(&f, RED);
        assert!(right > left + 10 && bottom > top + 10);
        // The rounded corner leaves the very corner pixel unpainted.
        assert_ne!(pixel(&f, left, top), RED);
    }

    #[test]
    fn inline_boxes_split_across_lines_paint_on_each_line() {
        let f = frame(
            "<span style='background:red'>aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj</span>",
        );
        let (_, top, _, bottom) = extent(&f, RED);
        assert!(bottom - top > 24, "{top} {bottom}");
    }
}

#[cfg(test)]
mod form_style_tests {
    use super::*;

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];

    fn frame(body: &str, dark: bool) -> Frame {
        let html = format!("<body style='margin:0;font:13px Helvetica'>{body}");
        let mut document = RenderDocument::new(html.as_bytes(), false).unwrap();
        document.set_dark(dark);
        document.paint(240, 120, 1.0).unwrap()
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        frame.pixels[(y * 240 + x) * 4..][..4].try_into().unwrap()
    }

    fn differs(frame: &Frame, x0: usize, y0: usize, x1: usize, y1: usize, from: [u8; 4]) -> usize {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(frame, x, y) != from)
            .count()
    }

    #[test]
    fn text_fields_use_the_custom_rounded_style_not_native_controls() {
        let f = frame("<input value='Ada'>", false);
        // A 22px tall box with a one pixel border in a neutral grey.
        let edge = pixel(&f, 60, 0);
        assert!((100..200).contains(&edge[0]) && edge[2] < 200, "{edge:?}");
        assert_ne!(edge, WHITE);
        assert_eq!(pixel(&f, 60, 21)[3], 255);
        assert_eq!(pixel(&f, 60, 23), WHITE);
        // Rounded corners leave the corner pixel lighter than the straight edge.
        assert!(pixel(&f, 0, 0)[0] > edge[0]);
        // The value is painted inside.
        assert!(differs(&f, 7, 4, 30, 18, WHITE) > 10);
    }

    #[test]
    fn author_css_wins_over_the_default_control_style() {
        let f = frame(
            "<input style='background:red;border:2px solid blue;border-radius:0;width:60px;height:20px'>",
            false,
        );
        assert_eq!(pixel(&f, 30, 10), RED);
        assert_eq!(pixel(&f, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&f, 1, 10), [255, 0, 0, 255]);
        assert_eq!(pixel(&f, 62, 10), WHITE);
    }

    #[test]
    fn placeholders_are_lighter_than_values_and_disabled_fields_are_dimmed() {
        let value = frame("<input value='abc'>", false);
        let placeholder = frame("<input placeholder='abc'>", false);
        let darkest = |f: &Frame| {
            (4..18)
                .flat_map(|y| (6..40).map(move |x| (x, y)))
                .map(|(x, y)| pixel(f, x, y)[0])
                .min()
                .unwrap()
        };
        assert!(darkest(&placeholder) > darkest(&value) + 40);
        let disabled = frame("<input value='abc' disabled>", false);
        assert_ne!(pixel(&disabled, 80, 10), WHITE);
    }

    #[test]
    fn checked_checkboxes_and_radios_paint_the_accent_and_a_white_mark() {
        let checkbox = frame("<input type=checkbox checked>", false);
        let blue = pixel(&checkbox, 5, 8);
        assert!(blue[0] > blue[2], "{blue:?}");
        let radio = frame("<input type=radio checked>", false);
        assert_eq!(pixel(&radio, 11, 10), WHITE);
        assert!(pixel(&radio, 6, 5)[0] > pixel(&radio, 6, 5)[2]);
        let unchecked = frame("<input type=checkbox>", false);
        assert_eq!(pixel(&unchecked, 12, 10), WHITE);
    }

    #[test]
    fn autofocus_draws_a_focus_ring_and_a_caret() {
        let plain = frame("<div style='height:3px'></div><input value='x'>", false);
        let focused = frame(
            "<div style='height:3px'></div><input value='x' autofocus>",
            false,
        );
        // The ring sits outside the border box, in the accent colour.
        let ring = pixel(&focused, 60, 2);
        assert!(ring[0] > ring[2], "{ring:?}");
        assert_eq!(pixel(&plain, 60, 2), WHITE);
        assert!(differs(&focused, 6, 6, 16, 20, WHITE) > differs(&plain, 6, 6, 16, 20, WHITE));
    }

    #[test]
    fn controls_follow_the_colour_scheme() {
        let light = frame("<input value='abc'>", false);
        let dark = frame("<input value='abc'>", true);
        assert_eq!(pixel(&light, 100, 10), WHITE);
        let dark_field = pixel(&dark, 100, 10);
        assert!(dark_field[0] < 80, "{dark_field:?}");
        // Dark mode text is light.
        let lightest = (4..18)
            .flat_map(|y| (6..30).map(move |x| (x, y)))
            .map(|(x, y)| pixel(&dark, x, y)[0])
            .max()
            .unwrap();
        assert!(lightest > 150);
    }

    #[test]
    fn selects_show_the_chosen_option_and_buttons_fit_their_labels() {
        let select = frame(
            "<select><option>Short</option><option selected>Much longer label</option></select>",
            false,
        );
        // Label text on the left and the chevron on the right.
        assert!(differs(&select, 6, 4, 100, 18, WHITE) > 30);
        let right_edge = (0..240)
            .rev()
            .find(|&x| differs(&select, x, 0, x + 1, 22, WHITE) > 0)
            .unwrap();
        assert!(right_edge > 110, "{right_edge}");
        let button = frame("<button>Go</button>", false);
        let width = (0..240)
            .rev()
            .find(|&x| differs(&button, x, 0, x + 1, 22, WHITE) > 0)
            .unwrap();
        assert!((30..60).contains(&width), "{width}");
    }

    #[test]
    fn textareas_default_to_two_rows_and_show_their_placeholder() {
        let f = frame("<textarea placeholder='Notes'></textarea>", false);
        let bottom = (0..120)
            .rev()
            .find(|&y| differs(&f, 40, y, 41, y + 1, WHITE) > 0)
            .unwrap();
        assert!((30..50).contains(&bottom), "{bottom}");
        assert!(differs(&f, 6, 4, 60, 20, WHITE) > 10);
    }
}

#[cfg(test)]
mod text_flow_tests {
    use super::*;

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn frame(body: &str) -> Frame {
        let html = format!("<body style='margin:0;font:16px Helvetica'>{body}");
        render(html.as_bytes(), 200, 120, 1.0).unwrap()
    }

    fn rows_with_ink(frame: &Frame) -> Vec<usize> {
        (0..120)
            .filter(|&y| (0..200).any(|x| frame.pixels[(y * 200 + x) * 4..][..4] != WHITE))
            .collect()
    }

    fn bands(rows: &[usize]) -> usize {
        rows.windows(2).filter(|w| w[1] != w[0] + 1).count() + usize::from(!rows.is_empty())
    }

    #[test]
    fn preformatted_text_keeps_newlines_and_indentation() {
        let pre = frame("<div style='white-space:pre'>one\n  two\nthree</div>");
        assert!(bands(&rows_with_ink(&pre)) >= 3);
        let normal = frame("<div>one\n  two\nthree</div>");
        assert_eq!(bands(&rows_with_ink(&normal)), 1);
    }

    #[test]
    fn nowrap_keeps_a_long_sentence_on_one_line() {
        let long = "word ".repeat(30);
        let wrapped = frame(&format!("<div>{long}</div>"));
        let nowrap = frame(&format!("<div style='white-space:nowrap'>{long}</div>"));
        assert!(rows_with_ink(&wrapped).len() > rows_with_ink(&nowrap).len() * 2);
    }

    #[test]
    fn text_transform_changes_the_painted_glyphs() {
        let lower = frame("<div>abc</div>");
        let upper = frame("<div style='text-transform:uppercase'>abc</div>");
        assert_ne!(lower.pixels, upper.pixels);
        let again = frame("<div>ABC</div>");
        assert_eq!(upper.pixels, again.pixels);
    }

    #[test]
    fn line_through_draws_a_strike_across_the_text() {
        let plain = frame("<div>strike</div>");
        let struck = frame("<div style='text-decoration:line-through'>strike</div>");
        let ink = |f: &Frame| f.pixels.iter().filter(|&&b| b != 255).count();
        assert!(
            ink(&struck) > ink(&plain),
            "{} {}",
            ink(&struck),
            ink(&plain)
        );
    }
}
