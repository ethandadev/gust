//! The `chrome.*` / `browser.*` API surface: which namespaces and members exist,
//! how complete the foundation is for each, a compatibility analysis of a manifest,
//! and the specification of the promise/callback shim the JS layer must install.
//!
//! # What the statuses mean
//!
//! * `Implemented`: the decision logic is written and unit-tested in `src/ext`. It still
//!   has to be bound to JavaScript by the JS agent (see `docs/EXTENSIONS.md`).
//! * `Stub`: the shim answers with a canned value or does nothing; there is no logic behind it.
//! * `Missing`: the member does not exist; calling it must throw `TypeError`-style
//!   "not implemented" errors, and `chrome.x.y` must be `undefined` so feature detection works.
//!
//! No member is reachable from a running page today. [`RUNTIME_STATE`] says so in
//! every generated report.

use std::fmt::Write as _;

use super::manifest::{normalize_ext_path, Manifest};
use super::permissions::{lookup, Engine};

pub const RUNTIME_STATE: &str =
    "No extension API is exposed to scripts yet: the statuses below describe the Rust \
foundation in src/ext, not what a page can call. Binding it needs the hooks in docs/EXTENSIONS.md.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiStatus {
    Implemented,
    Stub,
    Missing,
}

impl ApiStatus {
    pub fn label(self) -> &'static str {
        match self {
            ApiStatus::Implemented => "implemented",
            ApiStatus::Stub => "stub",
            ApiStatus::Missing => "missing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKind {
    Method,
    Event,
    Property,
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub name: &'static str,
    pub kind: MemberKind,
    pub status: ApiStatus,
    pub note: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Both,
    Mv2Only,
    Mv3Only,
}

#[derive(Clone, Copy, Debug)]
pub struct Namespace {
    pub name: &'static str,
    /// Permission that gates the namespace, if any.
    pub permission: Option<&'static str>,
    pub availability: Availability,
    pub engine: Engine,
    /// Status used when `members` is empty; otherwise it is derived (see [`Namespace::rollup`]).
    pub status: ApiStatus,
    pub members: &'static [Member],
    pub note: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rollup {
    Implemented,
    Partial,
    Stub,
    Missing,
}

impl Rollup {
    pub fn label(self) -> &'static str {
        match self {
            Rollup::Implemented => "implemented",
            Rollup::Partial => "partial",
            Rollup::Stub => "stub",
            Rollup::Missing => "missing",
        }
    }
}

impl Namespace {
    pub fn rollup(&self) -> Rollup {
        if self.members.is_empty() {
            return match self.status {
                ApiStatus::Implemented => Rollup::Implemented,
                ApiStatus::Stub => Rollup::Stub,
                ApiStatus::Missing => Rollup::Missing,
            };
        }
        let count = |s: ApiStatus| self.members.iter().filter(|m| m.status == s).count();
        let (i, st, mi) = (
            count(ApiStatus::Implemented),
            count(ApiStatus::Stub),
            count(ApiStatus::Missing),
        );
        match (i, st, mi) {
            (_, 0, 0) => Rollup::Implemented,
            (0, 0, _) => Rollup::Missing,
            (0, _, 0) => Rollup::Stub,
            _ => Rollup::Partial,
        }
    }
}

const fn method(name: &'static str, status: ApiStatus, note: &'static str) -> Member {
    Member {
        name,
        kind: MemberKind::Method,
        status,
        note,
    }
}
const fn event(name: &'static str, status: ApiStatus, note: &'static str) -> Member {
    Member {
        name,
        kind: MemberKind::Event,
        status,
        note,
    }
}
const fn prop(name: &'static str, status: ApiStatus, note: &'static str) -> Member {
    Member {
        name,
        kind: MemberKind::Property,
        status,
        note,
    }
}

use ApiStatus::{Implemented as I, Missing as M, Stub as S};

const fn ns(
    name: &'static str,
    permission: Option<&'static str>,
    availability: Availability,
    engine: Engine,
    status: ApiStatus,
    members: &'static [Member],
    note: &'static str,
) -> Namespace {
    Namespace {
        name,
        permission,
        availability,
        engine,
        status,
        members,
        note,
    }
}

const BOTH: Availability = Availability::Both;
const MV2: Availability = Availability::Mv2Only;
const MV3: Availability = Availability::Mv3Only;
const ANY: Engine = Engine::Both;
const CHROME: Engine = Engine::ChromeOnly;
const FIREFOX: Engine = Engine::FirefoxOnly;

const STORAGE_AREA_MEMBERS: &[Member] = &[
    method("get", I, ""),
    method("set", I, "all-or-nothing; quotas enforced"),
    method("remove", I, ""),
    method("clear", I, ""),
    method(
        "getBytesInUse",
        I,
        "Chrome only; Firefox has no getBytesInUse",
    ),
    event(
        "onChanged",
        I,
        "change records are produced by StorageManager",
    ),
];

const SESSION_MEMBERS: &[Member] = &[
    method("get", I, ""),
    method("set", I, ""),
    method("remove", I, ""),
    method("clear", I, ""),
    method("getBytesInUse", I, ""),
    method(
        "setAccessLevel",
        I,
        "content script access gated by StorageManager::authorize",
    ),
    event("onChanged", I, ""),
];

const MANAGED_MEMBERS: &[Member] = &[
    method(
        "get",
        I,
        "always empty: there is no enterprise policy source",
    ),
    method("getBytesInUse", I, ""),
    event("onChanged", S, "never fires"),
];

const RUNTIME_MEMBERS: &[Member] = &[
    method("sendMessage", I, "messaging::Router"),
    method("connect", I, "messaging::Router"),
    method(
        "getManifest",
        I,
        "Manifest model; needs JSON serialisation of the raw manifest",
    ),
    method("getURL", I, "api::extension_url"),
    method("getPlatformInfo", S, "canned: os=mac"),
    method("setUninstallURL", S, "accepted and ignored"),
    method("requestUpdateCheck", S, "always reports no_update"),
    method("openOptionsPage", M, "needs UI hook"),
    method("reload", M, "needs lifecycle hook"),
    method(
        "getBackgroundPage",
        M,
        "MV2; needs the background page's window object",
    ),
    method("getContexts", M, ""),
    method(
        "sendNativeMessage",
        M,
        "native messaging host launch is not planned",
    ),
    method(
        "connectNative",
        M,
        "native messaging host launch is not planned",
    ),
    prop("id", I, "extension id"),
    prop(
        "lastError",
        I,
        "set by the shim for the duration of a callback",
    ),
    event("onMessage", I, ""),
    event("onConnect", I, ""),
    event("onMessageExternal", I, "externally_connectable policy"),
    event("onConnectExternal", I, "externally_connectable policy"),
    event("onInstalled", M, "needs install/update lifecycle"),
    event("onStartup", M, ""),
    event("onSuspend", M, ""),
    event("onUpdateAvailable", M, ""),
];

const I18N_MEMBERS: &[Member] = &[
    method("getMessage", I, "manifest::I18n"),
    method("getUILanguage", I, ""),
    method("getAcceptLanguages", S, "returns [ui language]"),
    method("detectLanguage", M, ""),
];

const PERMISSIONS_MEMBERS: &[Member] = &[
    method("contains", I, ""),
    method("getAll", I, ""),
    method("request", I, "needs a prompt UI to call complete_request"),
    method("remove", I, ""),
    method("addHostAccessRequest", M, ""),
    event("onAdded", I, ""),
    event("onRemoved", I, ""),
];

const SCRIPTING_MEMBERS: &[Member] = &[
    method(
        "registerContentScripts",
        I,
        "content_scripts::ScriptRegistry",
    ),
    method("unregisterContentScripts", I, ""),
    method("getRegisteredContentScripts", I, ""),
    method("updateContentScripts", I, ""),
    method("executeScript", M, "needs DOM/JS world hook"),
    method("insertCSS", M, "needs style injection hook"),
    method("removeCSS", M, ""),
];

const EXTENSION_MEMBERS: &[Member] = &[
    method("getURL", I, "legacy alias of runtime.getURL"),
    method(
        "isAllowedFileSchemeAccess",
        I,
        "PermissionState::file_access",
    ),
    method(
        "isAllowedIncognitoAccess",
        I,
        "PermissionState::allowed_in_private",
    ),
    method("getBackgroundPage", M, ""),
    method("getViews", M, ""),
    prop("inIncognitoContext", S, "always false"),
];

const TABS_MEMBERS: &[Member] = &[
    method("sendMessage", I, "messaging::Router, Target::Tab"),
    method("connect", I, "messaging::Router, Target::Tab"),
    method("query", M, "needs tab model hook"),
    method("get", M, ""),
    method("getCurrent", M, ""),
    method("create", M, ""),
    method("update", M, ""),
    method("remove", M, ""),
    method("reload", M, ""),
    method("captureVisibleTab", M, ""),
    method("executeScript", M, "MV2; see scripting.executeScript"),
    method("insertCSS", M, "MV2"),
    event("onCreated", M, ""),
    event("onUpdated", M, ""),
    event("onActivated", M, ""),
    event("onRemoved", M, ""),
];

const ACTION_MEMBERS: &[Member] = &[
    method(
        "setTitle",
        M,
        "manifest action is parsed; there is no toolbar UI",
    ),
    method("getTitle", M, ""),
    method("setIcon", M, ""),
    method("setPopup", M, ""),
    method("getPopup", M, ""),
    method("setBadgeText", M, ""),
    method("getBadgeText", M, ""),
    method("setBadgeBackgroundColor", M, ""),
    method("enable", M, ""),
    method("disable", M, ""),
    method("openPopup", M, ""),
    event("onClicked", M, ""),
];

const DNR_MEMBERS: &[Member] = &[
    method(
        "updateDynamicRules",
        M,
        "rule engine not written; needs network hook",
    ),
    method("updateSessionRules", M, ""),
    method("getDynamicRules", M, ""),
    method("getEnabledRulesets", M, ""),
    method("updateEnabledRulesets", M, ""),
    method("isRegexSupported", M, ""),
];

const WEBREQUEST_MEMBERS: &[Member] = &[
    event(
        "onBeforeRequest",
        M,
        "needs network hook; blocking handlers need a synchronous round trip",
    ),
    event("onBeforeSendHeaders", M, ""),
    event("onHeadersReceived", M, ""),
    event("onCompleted", M, ""),
    event("onErrorOccurred", M, ""),
];

/// Every namespace Gust knows about. The list is ordered: implemented work first, then the
/// namespaces a typical extension asks for, then the long tail.
pub const NAMESPACES: &[Namespace] = &[
    ns(
        "runtime",
        None,
        BOTH,
        ANY,
        I,
        RUNTIME_MEMBERS,
        "messaging, ids and URLs only",
    ),
    ns(
        "storage.local",
        Some("storage"),
        BOTH,
        ANY,
        I,
        STORAGE_AREA_MEMBERS,
        "10 MiB quota unless unlimitedStorage",
    ),
    ns(
        "storage.sync",
        Some("storage"),
        BOTH,
        ANY,
        I,
        STORAGE_AREA_MEMBERS,
        "sync quotas, but data never leaves the device",
    ),
    ns(
        "storage.session",
        Some("storage"),
        BOTH,
        CHROME,
        I,
        SESSION_MEMBERS,
        "memory only; cleared at session end",
    ),
    ns(
        "storage.managed",
        Some("storage"),
        BOTH,
        ANY,
        I,
        MANAGED_MEMBERS,
        "read-only and empty",
    ),
    ns("i18n", None, BOTH, ANY, I, I18N_MEMBERS, ""),
    ns("permissions", None, BOTH, ANY, I, PERMISSIONS_MEMBERS, ""),
    ns(
        "scripting",
        Some("scripting"),
        MV3,
        ANY,
        I,
        SCRIPTING_MEMBERS,
        "registry done; programmatic injection missing",
    ),
    ns(
        "extension",
        None,
        BOTH,
        ANY,
        I,
        EXTENSION_MEMBERS,
        "mostly deprecated",
    ),
    ns(
        "tabs",
        Some("tabs"),
        BOTH,
        ANY,
        I,
        TABS_MEMBERS,
        "messaging only; no tab model",
    ),
    ns(
        "action",
        None,
        MV3,
        ANY,
        M,
        ACTION_MEMBERS,
        "manifest parsed, no UI",
    ),
    ns(
        "browserAction",
        None,
        MV2,
        ANY,
        M,
        ACTION_MEMBERS,
        "manifest parsed, no UI",
    ),
    ns("pageAction", None, MV2, ANY, M, &[], ""),
    ns(
        "declarativeNetRequest",
        Some("declarativeNetRequest"),
        BOTH,
        ANY,
        M,
        DNR_MEMBERS,
        "blocks content blockers",
    ),
    ns(
        "webRequest",
        Some("webRequest"),
        BOTH,
        ANY,
        M,
        WEBREQUEST_MEMBERS,
        "blocks content blockers",
    ),
    ns(
        "alarms",
        Some("alarms"),
        BOTH,
        ANY,
        M,
        &[],
        "pure scheduling logic; not written yet",
    ),
    ns(
        "commands",
        None,
        BOTH,
        ANY,
        M,
        &[],
        "shortcuts are parsed and validated only",
    ),
    ns(
        "contextMenus",
        Some("contextMenus"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns("menus", Some("menus"), BOTH, FIREFOX, M, &[], ""),
    ns("windows", None, BOTH, ANY, M, &[], ""),
    ns(
        "webNavigation",
        Some("webNavigation"),
        BOTH,
        ANY,
        M,
        &[],
        "",
    ),
    ns("cookies", Some("cookies"), BOTH, ANY, M, &[], ""),
    ns(
        "notifications",
        Some("notifications"),
        BOTH,
        ANY,
        M,
        &[],
        "",
    ),
    ns("history", Some("history"), BOTH, ANY, M, &[], ""),
    ns("bookmarks", Some("bookmarks"), BOTH, ANY, M, &[], ""),
    ns("downloads", Some("downloads"), BOTH, ANY, M, &[], ""),
    ns("identity", Some("identity"), BOTH, ANY, M, &[], ""),
    ns("management", Some("management"), BOTH, ANY, M, &[], ""),
    ns("idle", Some("idle"), BOTH, ANY, M, &[], ""),
    ns("offscreen", Some("offscreen"), MV3, CHROME, M, &[], ""),
    ns("sidePanel", Some("sidePanel"), MV3, CHROME, M, &[], ""),
    ns("sidebarAction", None, BOTH, FIREFOX, M, &[], ""),
    ns("omnibox", None, BOTH, ANY, M, &[], ""),
    ns(
        "devtools",
        None,
        BOTH,
        ANY,
        M,
        &[],
        "devtools.panels, inspectedWindow and network",
    ),
    ns("proxy", Some("proxy"), BOTH, ANY, M, &[], ""),
    ns("topSites", Some("topSites"), BOTH, ANY, M, &[], ""),
    ns("search", Some("search"), BOTH, ANY, M, &[], ""),
    ns("sessions", Some("sessions"), BOTH, ANY, M, &[], ""),
    ns("browsingData", Some("browsingData"), BOTH, ANY, M, &[], ""),
    ns("tts", Some("tts"), BOTH, CHROME, M, &[], ""),
    ns("ttsEngine", Some("ttsEngine"), BOTH, CHROME, M, &[], ""),
    ns("theme", Some("theme"), BOTH, ANY, M, &[], ""),
    ns("privacy", Some("privacy"), BOTH, ANY, M, &[], ""),
    ns(
        "contentSettings",
        Some("contentSettings"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns(
        "declarativeContent",
        Some("declarativeContent"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns("pageCapture", Some("pageCapture"), BOTH, CHROME, M, &[], ""),
    ns("tabCapture", Some("tabCapture"), BOTH, CHROME, M, &[], ""),
    ns(
        "desktopCapture",
        Some("desktopCapture"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns("debugger", Some("debugger"), BOTH, CHROME, M, &[], ""),
    ns("printing", Some("printing"), BOTH, CHROME, M, &[], ""),
    ns("readingList", Some("readingList"), BOTH, CHROME, M, &[], ""),
    ns(
        "fontSettings",
        Some("fontSettings"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns("gcm", Some("gcm"), BOTH, CHROME, M, &[], ""),
    ns("power", Some("power"), BOTH, CHROME, M, &[], ""),
    ns("tabGroups", Some("tabGroups"), MV3, CHROME, M, &[], ""),
    ns("system.cpu", Some("system.cpu"), BOTH, CHROME, M, &[], ""),
    ns(
        "system.memory",
        Some("system.memory"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns(
        "system.display",
        Some("system.display"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns(
        "system.storage",
        Some("system.storage"),
        BOTH,
        CHROME,
        M,
        &[],
        "",
    ),
    ns("userScripts", Some("userScripts"), BOTH, ANY, M, &[], ""),
    ns("dns", Some("dns"), BOTH, FIREFOX, M, &[], ""),
    ns("find", Some("find"), BOTH, FIREFOX, M, &[], ""),
    ns(
        "contextualIdentities",
        Some("contextualIdentities"),
        BOTH,
        FIREFOX,
        M,
        &[],
        "",
    ),
    ns(
        "browserSettings",
        Some("browserSettings"),
        BOTH,
        FIREFOX,
        M,
        &[],
        "",
    ),
    ns(
        "extensionTypes",
        None,
        BOTH,
        ANY,
        S,
        &[],
        "type definitions only; nothing to call",
    ),
    ns(
        "events",
        None,
        BOTH,
        ANY,
        S,
        &[],
        "Event/Rule helper classes; the shim supplies addListener et al.",
    ),
];

pub fn find_namespace(name: &str) -> Option<&'static Namespace> {
    NAMESPACES.iter().find(|n| n.name == name)
}

/// Permission name to the namespaces it unlocks, for the analysis below.
fn namespaces_for_permission(permission: &str) -> Vec<&'static Namespace> {
    let direct: Vec<&Namespace> = NAMESPACES
        .iter()
        .filter(|n| n.permission == Some(permission))
        .collect();
    if !direct.is_empty() {
        return direct;
    }
    let alias = match permission {
        "webRequestBlocking" | "webRequestAuthProvider" | "webRequestFilterResponse" => {
            "webRequest"
        }
        "declarativeNetRequestWithHostAccess" | "declarativeNetRequestFeedback" => {
            "declarativeNetRequest"
        }
        "downloads.open" => "downloads",
        "unlimitedStorage" | "activeTab" | "background" => return vec![],
        _ => return vec![],
    };
    find_namespace(alias).into_iter().collect()
}

// ---------------------------------------------------------------------------
// Compat report
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportRow {
    pub namespace: &'static str,
    pub rollup: Rollup,
    pub implemented: usize,
    pub stub: usize,
    pub missing: usize,
    pub permission: Option<&'static str>,
    pub note: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatReport {
    pub rows: Vec<ReportRow>,
}

pub fn generate_report() -> CompatReport {
    let rows = NAMESPACES
        .iter()
        .map(|n| {
            let count = |s: ApiStatus| n.members.iter().filter(|m| m.status == s).count();
            ReportRow {
                namespace: n.name,
                rollup: n.rollup(),
                implemented: count(I),
                stub: count(S),
                missing: count(M),
                permission: n.permission,
                note: n.note,
            }
        })
        .collect();
    CompatReport { rows }
}

impl CompatReport {
    pub fn count(&self, rollup: Rollup) -> usize {
        self.rows.iter().filter(|r| r.rollup == rollup).count()
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "> {RUNTIME_STATE}\n");
        let _ = writeln!(
            out,
            "{} namespaces: {} implemented, {} partial, {} stub, {} missing.\n",
            self.rows.len(),
            self.count(Rollup::Implemented),
            self.count(Rollup::Partial),
            self.count(Rollup::Stub),
            self.count(Rollup::Missing)
        );
        let _ = writeln!(
            out,
            "| Namespace | Status | Members (impl/stub/missing) | Permission | Notes |"
        );
        let _ = writeln!(out, "|---|---|---|---|---|");
        for r in &self.rows {
            let members = if r.implemented + r.stub + r.missing == 0 {
                "-".to_string()
            } else {
                format!("{}/{}/{}", r.implemented, r.stub, r.missing)
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} | {} |",
                r.namespace,
                r.rollup.label(),
                members,
                r.permission.map_or("-".to_string(), |p| format!("`{p}`")),
                if r.note.is_empty() { "-" } else { r.note }
            );
        }
        out
    }

    pub fn to_text(&self) -> String {
        let mut out = format!("{RUNTIME_STATE}\n\n");
        for r in &self.rows {
            let _ = writeln!(
                out,
                "{:<24} {:<12} {}/{}/{}  {}",
                r.namespace,
                r.rollup.label(),
                r.implemented,
                r.stub,
                r.missing,
                r.note
            );
        }
        out
    }

    /// Per-member listing for one namespace, used by docs and by `gust ext compat`.
    pub fn members_markdown(namespace: &str) -> Option<String> {
        let n = find_namespace(namespace)?;
        let mut out = format!(
            "### `{}`\n\n| Member | Kind | Status | Notes |\n|---|---|---|---|\n",
            n.name
        );
        for m in n.members {
            let kind = match m.kind {
                MemberKind::Method => "method",
                MemberKind::Event => "event",
                MemberKind::Property => "property",
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} |",
                m.name,
                kind,
                m.status.label(),
                if m.note.is_empty() { "-" } else { m.note }
            );
        }
        Some(out)
    }
}

// ---------------------------------------------------------------------------
// Manifest analysis
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing the manifest asks for is known to be missing.
    LikelyWorks,
    /// Loads, but features backed by missing APIs will fail.
    Partial,
    /// Its core purpose depends on something that does not exist.
    WillNotWork,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCompat {
    pub verdict: Verdict,
    pub blockers: Vec<String>,
    pub degraded: Vec<String>,
    pub notes: Vec<String>,
}

/// Permissions whose absence makes the extension pointless rather than merely degraded.
const CORE_PERMISSIONS: &[(&str, &str)] = &[
    (
        "webRequestBlocking",
        "blocking webRequest handlers (needed by request blockers such as uBlock Origin on MV2)",
    ),
    (
        "declarativeNetRequest",
        "declarativeNetRequest rules (needed by MV3 content blockers)",
    ),
    (
        "declarativeNetRequestWithHostAccess",
        "declarativeNetRequest rules",
    ),
    (
        "proxy",
        "proxy configuration (needed by VPN and proxy extensions)",
    ),
    (
        "nativeMessaging",
        "native messaging (password managers, desktop integrations)",
    ),
    ("debugger", "the debugger protocol"),
];

pub fn analyze_manifest(manifest: &Manifest) -> ExtensionCompat {
    let mut blockers: Vec<String> = Vec::new();
    let mut degraded: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    let mut check = |permission: &str, optional: bool| {
        if let Some((_, what)) = CORE_PERMISSIONS.iter().find(|(p, _)| *p == permission) {
            if !optional {
                blockers.push(format!("requires {what}, which Gust does not implement"));
            } else {
                degraded.push(format!(
                    "optional permission \"{permission}\" ({what}) is not implemented"
                ));
            }
            return;
        }
        if lookup(permission).is_none() {
            return;
        }
        for n in namespaces_for_permission(permission) {
            match n.rollup() {
                Rollup::Missing => {
                    let msg = format!(
                        "chrome.{} is not implemented (permission \"{permission}\")",
                        n.name
                    );
                    if optional {
                        notes.push(format!("optional: {msg}"))
                    } else {
                        degraded.push(msg)
                    }
                }
                Rollup::Partial => {
                    let missing: Vec<&str> = n
                        .members
                        .iter()
                        .filter(|m| m.status == M)
                        .map(|m| m.name)
                        .collect();
                    if missing.is_empty() {
                        continue; // stubs only: calls succeed with canned answers
                    }
                    let msg = format!(
                        "chrome.{} is partial; missing: {}",
                        n.name,
                        missing.join(", ")
                    );
                    if optional {
                        notes.push(format!("optional: {msg}"))
                    } else {
                        degraded.push(msg)
                    }
                }
                _ => {}
            }
        }
    };
    for p in &manifest.permissions {
        check(p, false);
    }
    for p in &manifest.optional_permissions {
        check(p, true);
    }

    if let Some(bg) = &manifest.background {
        if bg.service_worker.is_some() && bg.scripts.is_empty() && bg.page.is_none() {
            notes.push("background is a service worker only; the host must run it as an event page (service workers are not available)".into());
        }
        if bg.persistent && manifest.manifest_version < 3 {
            notes.push("persistent background page: the host must keep it alive".into());
        }
    }
    if manifest
        .content_scripts
        .iter()
        .any(|c| c.world == super::manifest::World::Main)
    {
        notes.push(
            "a content script runs in the MAIN world; needs the main-world injection hook".into(),
        );
    }
    if let Some(action) = &manifest.action {
        if action.default_popup.is_some() {
            notes.push("toolbar popup needs the extension UI hook".into());
        }
    }
    if !manifest.declarative_net_request_rulesets.is_empty()
        && !blockers.iter().any(|b| b.contains("declarativeNetRequest"))
    {
        degraded.push(
            "declarative_net_request rulesets are declared but the rule engine does not exist"
                .into(),
        );
    }
    for key in &manifest.unsupported_keys {
        degraded.push(format!("manifest key \"{key}\" is ignored"));
    }

    let verdict = if !blockers.is_empty() {
        Verdict::WillNotWork
    } else if !degraded.is_empty() {
        Verdict::Partial
    } else {
        Verdict::LikelyWorks
    };
    ExtensionCompat {
        verdict,
        blockers,
        degraded,
        notes,
    }
}

// ---------------------------------------------------------------------------
// Extension URLs
// ---------------------------------------------------------------------------

/// Scheme for extension resources. Chrome's name is used because extensions and libraries
/// pattern-match on it; Firefox's `moz-extension://` is not produced.
pub const EXTENSION_SCHEME: &str = "chrome-extension";

/// `runtime.getURL(path)`.
pub fn extension_url(ext_id: &str, path: &str) -> Result<String, String> {
    if ext_id.is_empty()
        || !ext_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '{' | '}'))
    {
        return Err(format!("invalid extension id \"{ext_id}\""));
    }
    if path.is_empty() || path == "/" {
        return Ok(format!("{EXTENSION_SCHEME}://{ext_id}/"));
    }
    let normalized = normalize_ext_path(path)?;
    Ok(format!("{EXTENSION_SCHEME}://{ext_id}/{normalized}"))
}

/// Split an extension URL into its id and a safe relative path. Query and fragment are dropped.
/// An empty path yields `""`.
pub fn resolve_extension_url(url: &str) -> Result<(String, String), String> {
    let rest = url
        .strip_prefix(EXTENSION_SCHEME)
        .and_then(|r| r.strip_prefix("://"))
        .ok_or_else(|| format!("not a {EXTENSION_SCHEME}:// URL"))?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (id, path) = rest.split_once('/').unwrap_or((rest, ""));
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '{' | '}'))
    {
        return Err("invalid extension id in URL".into());
    }
    if path.is_empty() {
        return Ok((id.to_string(), String::new()));
    }
    if path.starts_with('/') {
        return Err("URL path contains an empty segment".into());
    }
    let normalized = normalize_ext_path(path)?;
    Ok((id.to_string(), normalized))
}

// ---------------------------------------------------------------------------
// Shim specification
// ---------------------------------------------------------------------------
//
// The JS layer installs two global objects, `chrome` and `browser`, over one set of native
// bindings. The rules below are the whole contract; they are pure so they can be tested here
// and re-implemented in the shim's JavaScript by transcription.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiObject {
    Chrome,
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallStyle {
    /// Result delivered to the trailing callback; the call returns `undefined`.
    Callback,
    /// The call returns a Promise.
    Promise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgKind {
    Undefined,
    Null,
    Bool,
    Number,
    String,
    Object,
    Array,
    Function,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgType {
    Any,
    String,
    Number,
    Bool,
    Object,
    Array,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: &'static str,
    pub ty: ArgType,
    pub optional: bool,
}

const fn req(name: &'static str, ty: ArgType) -> Param {
    Param {
        name,
        ty,
        optional: false,
    }
}
const fn opt(name: &'static str, ty: ArgType) -> Param {
    Param {
        name,
        ty,
        optional: true,
    }
}

/// Signature of a method, callback excluded.
#[derive(Clone, Copy, Debug)]
pub struct MethodSig {
    pub path: &'static str,
    pub params: &'static [Param],
}

pub const METHOD_SIGS: &[MethodSig] = &[
    MethodSig {
        path: "runtime.sendMessage",
        params: &[
            opt("extensionId", ArgType::String),
            req("message", ArgType::Any),
            opt("options", ArgType::Object),
        ],
    },
    MethodSig {
        path: "runtime.connect",
        params: &[
            opt("extensionId", ArgType::String),
            opt("connectInfo", ArgType::Object),
        ],
    },
    MethodSig {
        path: "runtime.getURL",
        params: &[req("path", ArgType::String)],
    },
    MethodSig {
        path: "runtime.getManifest",
        params: &[],
    },
    MethodSig {
        path: "tabs.sendMessage",
        params: &[
            req("tabId", ArgType::Number),
            req("message", ArgType::Any),
            opt("options", ArgType::Object),
        ],
    },
    MethodSig {
        path: "tabs.connect",
        params: &[
            req("tabId", ArgType::Number),
            opt("connectInfo", ArgType::Object),
        ],
    },
    MethodSig {
        path: "storage.get",
        params: &[opt("keys", ArgType::Any)],
    },
    MethodSig {
        path: "storage.set",
        params: &[req("items", ArgType::Object)],
    },
    MethodSig {
        path: "storage.remove",
        params: &[req("keys", ArgType::Any)],
    },
    MethodSig {
        path: "storage.clear",
        params: &[],
    },
    MethodSig {
        path: "storage.getBytesInUse",
        params: &[opt("keys", ArgType::Any)],
    },
    MethodSig {
        path: "i18n.getMessage",
        params: &[
            req("messageName", ArgType::String),
            opt("substitutions", ArgType::Any),
            opt("options", ArgType::Object),
        ],
    },
    MethodSig {
        path: "permissions.contains",
        params: &[req("permissions", ArgType::Object)],
    },
    MethodSig {
        path: "permissions.getAll",
        params: &[],
    },
    MethodSig {
        path: "permissions.request",
        params: &[req("permissions", ArgType::Object)],
    },
    MethodSig {
        path: "permissions.remove",
        params: &[req("permissions", ArgType::Object)],
    },
    MethodSig {
        path: "scripting.registerContentScripts",
        params: &[req("scripts", ArgType::Array)],
    },
    MethodSig {
        path: "scripting.unregisterContentScripts",
        params: &[opt("filter", ArgType::Object)],
    },
    MethodSig {
        path: "scripting.getRegisteredContentScripts",
        params: &[opt("filter", ArgType::Object)],
    },
    MethodSig {
        path: "scripting.updateContentScripts",
        params: &[req("scripts", ArgType::Array)],
    },
];

pub fn method_sig(path: &str) -> Option<&'static MethodSig> {
    // storage.local.get, storage.sync.get and storage.session.get share one signature.
    let key = match path.strip_prefix("storage.") {
        Some(rest) => match rest.split_once('.') {
            Some((_, method)) => format!("storage.{method}"),
            None => path.to_string(),
        },
        None => path.to_string(),
    };
    METHOD_SIGS.iter().find(|s| s.path == key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShimError {
    /// `browser.*` methods do not take callbacks.
    CallbackNotSupported,
    MissingArgument(&'static str),
    TypeMismatch {
        param: &'static str,
        expected: ArgType,
        found: ArgKind,
    },
    TooManyArguments,
}

impl std::fmt::Display for ShimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShimError::CallbackNotSupported => {
                f.write_str("browser.* methods return promises and do not accept a callback")
            }
            ShimError::MissingArgument(p) => write!(
                f,
                "No matching signature: missing required argument \"{p}\""
            ),
            ShimError::TypeMismatch {
                param,
                expected,
                found,
            } => {
                write!(f, "Error in invocation: argument \"{param}\" expected {expected:?}, got {found:?}")
            }
            ShimError::TooManyArguments => f.write_str("No matching signature: too many arguments"),
        }
    }
}

impl std::error::Error for ShimError {}

/// Decide how a call is answered and which argument (if any) is the callback.
///
/// * `browser.*`: always a Promise; a trailing function is an error.
/// * `chrome.*` (either manifest version): a trailing function is the callback, otherwise a
///   Promise. Chrome MV2 would return `undefined` without a callback; Gust returns a Promise
///   there too, which is a harmless superset.
pub fn decide_style(
    object: ApiObject,
    args: &[ArgKind],
) -> Result<(CallStyle, Option<usize>), ShimError> {
    let last_is_fn = args.last() == Some(&ArgKind::Function);
    match (object, last_is_fn) {
        (ApiObject::Browser, true) => Err(ShimError::CallbackNotSupported),
        (ApiObject::Browser, false) => Ok((CallStyle::Promise, None)),
        (ApiObject::Chrome, true) => Ok((CallStyle::Callback, Some(args.len() - 1))),
        (ApiObject::Chrome, false) => Ok((CallStyle::Promise, None)),
    }
}

fn kind_matches(ty: ArgType, kind: ArgKind) -> bool {
    match ty {
        ArgType::Any => kind != ArgKind::Function,
        ArgType::String => kind == ArgKind::String,
        ArgType::Number => kind == ArgKind::Number,
        ArgType::Bool => kind == ArgKind::Bool,
        ArgType::Object => kind == ArgKind::Object,
        ArgType::Array => kind == ArgKind::Array,
    }
}

/// Map call arguments (callback already removed) to parameters, the way the browsers' schema
/// layer does: optional parameters are skipped when the next argument does not fit them or when
/// the remaining arguments are needed by later required parameters. `undefined`/`null` passed
/// for an optional parameter count as "omitted". Returns, per parameter, the index of the
/// argument bound to it.
pub fn resolve_args(params: &[Param], args: &[ArgKind]) -> Result<Vec<Option<usize>>, ShimError> {
    let mut bound = Vec::with_capacity(params.len());
    let mut next = 0usize;
    for (i, param) in params.iter().enumerate() {
        let required_after = params[i + 1..].iter().filter(|p| !p.optional).count();
        let remaining = args.len() - next.min(args.len());
        if remaining == 0 {
            if param.optional {
                bound.push(None);
                continue;
            }
            return Err(ShimError::MissingArgument(param.name));
        }
        let kind = args[next];
        let spare = remaining > required_after;
        if param.optional {
            if spare && matches!(kind, ArgKind::Undefined | ArgKind::Null) {
                next += 1;
                bound.push(None);
            } else if spare && kind_matches(param.ty, kind) {
                bound.push(Some(next));
                next += 1;
            } else {
                bound.push(None);
            }
        } else if kind_matches(param.ty, kind)
            || (param.ty == ArgType::Any && kind != ArgKind::Function)
        {
            bound.push(Some(next));
            next += 1;
        } else if kind == ArgKind::Undefined && param.ty == ArgType::Any {
            bound.push(Some(next));
            next += 1;
        } else {
            return Err(ShimError::TypeMismatch {
                param: param.name,
                expected: param.ty,
                found: kind,
            });
        }
    }
    if next < args.len() {
        return Err(ShimError::TooManyArguments);
    }
    Ok(bound)
}

/// What an `onMessage` listener returned, as seen by the shim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerReturn {
    Undefined,
    False,
    True,
    /// A thenable. Chrome ignores it; Firefox (and Gust, on both objects) treats its value as the response.
    Promise,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerAction {
    /// Call `Router::decline` now.
    DeclineNow,
    /// Keep the channel open; the response arrives via `sendResponse` (call `respond`) or the context goes away.
    AwaitSendResponse,
    /// Keep the channel open; the promise's fulfilment value is the response, a rejection declines.
    AwaitPromise,
}

pub fn classify_listener_return(
    ret: ListenerReturn,
    sent_response_synchronously: bool,
) -> ListenerAction {
    if sent_response_synchronously {
        return ListenerAction::DeclineNow; // already answered; nothing left to wait for
    }
    match ret {
        ListenerReturn::True => ListenerAction::AwaitSendResponse,
        ListenerReturn::Promise => ListenerAction::AwaitPromise,
        ListenerReturn::Undefined | ListenerReturn::False | ListenerReturn::Other => {
            ListenerAction::DeclineNow
        }
    }
}

/// How a settled call reaches script.
#[derive(Clone, Debug, PartialEq)]
pub enum JsResult<T> {
    /// Promise resolves, or callback receives it.
    Value(T),
    /// Promise resolves with `undefined`, or callback is invoked with no arguments.
    Undefined,
    /// Promise rejects with `Error(message)`; for callbacks `lastError.message` is set while it runs.
    Error(String),
}

/// Translate the outcome of `runtime.sendMessage` for the calling object.
pub fn message_reply_to_js(
    object: ApiObject,
    outcome: &super::messaging::ReplyOutcome,
) -> JsResult<super::json::Json> {
    use super::messaging::{MessagingError, ReplyOutcome};
    match outcome {
        ReplyOutcome::Response(v) => JsResult::Value(v.clone()),
        ReplyOutcome::NoResponse => match object {
            ApiObject::Chrome => JsResult::Error(MessagingError::PortClosed.to_string()),
            ApiObject::Browser => JsResult::Undefined,
        },
    }
}

/// `chrome.runtime.lastError` handling for callback-style calls.
pub const UNCHECKED_LAST_ERROR_PREFIX: &str = "Unchecked runtime.lastError: ";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::json::Json;
    use crate::ext::messaging::ReplyOutcome;
    use std::collections::BTreeSet;

    // ---- table ------------------------------------------------------------------------------

    #[test]
    fn table_has_no_duplicates_and_known_permissions() {
        let mut seen = BTreeSet::new();
        for n in NAMESPACES {
            assert!(seen.insert(n.name), "duplicate namespace {}", n.name);
            if let Some(p) = n.permission {
                assert!(
                    lookup(p).is_some(),
                    "{}: permission {p} is not in the permission table",
                    n.name
                );
            }
            let mut members = BTreeSet::new();
            for m in n.members {
                assert!(
                    members.insert(m.name),
                    "duplicate member {}.{}",
                    n.name,
                    m.name
                );
            }
        }
        assert!(NAMESPACES.len() > 50);
    }

    #[test]
    fn rollups() {
        assert_eq!(
            find_namespace("storage.local").unwrap().rollup(),
            Rollup::Implemented
        );
        assert_eq!(find_namespace("runtime").unwrap().rollup(), Rollup::Partial);
        assert_eq!(
            find_namespace("scripting").unwrap().rollup(),
            Rollup::Partial
        );
        assert_eq!(
            find_namespace("webRequest").unwrap().rollup(),
            Rollup::Missing
        );
        assert_eq!(find_namespace("cookies").unwrap().rollup(), Rollup::Missing);
        assert_eq!(
            find_namespace("extensionTypes").unwrap().rollup(),
            Rollup::Stub
        );
        assert!(find_namespace("nope").is_none());
    }

    #[test]
    fn report_counts_add_up() {
        let report = generate_report();
        assert_eq!(report.rows.len(), NAMESPACES.len());
        let total: usize = [
            Rollup::Implemented,
            Rollup::Partial,
            Rollup::Stub,
            Rollup::Missing,
        ]
        .iter()
        .map(|r| report.count(*r))
        .sum();
        assert_eq!(total, report.rows.len());
        assert!(report.count(Rollup::Implemented) >= 3);
        assert!(report.count(Rollup::Missing) >= 30);
    }

    #[test]
    fn report_renders() {
        let report = generate_report();
        let md = report.to_markdown();
        assert!(md.contains("No extension API is exposed to scripts yet"));
        assert!(md.contains("| `storage.local` | implemented |"));
        assert!(md.contains("| `webRequest` | missing |"));
        assert!(md.lines().filter(|l| l.starts_with("| `")).count() == NAMESPACES.len());
        let text = report.to_text();
        assert!(text.contains("declarativeNetRequest"));
        let members = CompatReport::members_markdown("runtime").unwrap();
        assert!(members.contains("| `sendMessage` | method | implemented |"));
        assert!(CompatReport::members_markdown("zzz").is_none());
    }

    // ---- analysis --------------------------------------------------------------------------------

    fn analyze(extra: &str, mv: u8) -> ExtensionCompat {
        let text = format!(r#"{{"manifest_version":{mv},"name":"x","version":"1",{extra}}}"#);
        analyze_manifest(&Manifest::parse_str(&text).unwrap())
    }

    #[test]
    fn simple_extension_is_likely_fine() {
        let c = analyze(
            r#""permissions":["storage","activeTab","scripting"],"background":{"service_worker":"sw.js"},"content_scripts":[{"matches":["<all_urls>"],"js":["c.js"]}]"#,
            3,
        );
        assert_eq!(c.verdict, Verdict::Partial); // scripting is partial (executeScript missing)
        assert!(c.degraded.iter().any(|d| d.contains("scripting")));
        assert!(c.notes.iter().any(|n| n.contains("service worker")));
        let c = analyze(r#""permissions":["storage","alarms"]"#, 3);
        assert_eq!(c.verdict, Verdict::Partial);
        let c = analyze(
            r#""permissions":["storage","unlimitedStorage","activeTab"],"content_scripts":[{"matches":["<all_urls>"],"js":["c.js"]}]"#,
            3,
        );
        assert_eq!(c.verdict, Verdict::LikelyWorks);
        assert!(c.blockers.is_empty() && c.degraded.is_empty());
    }

    #[test]
    fn ublock_origin_shapes_will_not_work() {
        // uBlock Origin (MV2 build): blocking webRequest on all URLs.
        let ubo = analyze(
            r#""permissions":["contextMenus","privacy","storage","tabs","unlimitedStorage","webNavigation","webRequest","webRequestBlocking","<all_urls>"],
            "background":{"page":"background.html"}"#,
            2,
        );
        assert_eq!(ubo.verdict, Verdict::WillNotWork);
        assert!(ubo
            .blockers
            .iter()
            .any(|b| b.contains("blocking webRequest")));
        assert!(ubo.degraded.iter().any(|d| d.contains("webNavigation")));
        assert!(ubo.degraded.iter().any(|d| d.contains("contextMenus")));
        // uBlock Origin Lite (MV3): declarativeNetRequest.
        let lite = analyze(
            r#""permissions":["activeTab","declarativeNetRequest","scripting","storage"],"host_permissions":["<all_urls>"],
            "declarative_net_request":{"rule_resources":[{"id":"default","enabled":true,"path":"rules/default.json"}]}"#,
            3,
        );
        assert_eq!(lite.verdict, Verdict::WillNotWork);
        assert!(lite
            .blockers
            .iter()
            .any(|b| b.contains("declarativeNetRequest")));
    }

    #[test]
    fn optional_core_permission_only_degrades() {
        let c = analyze(
            r#""permissions":["storage"],"optional_permissions":["nativeMessaging","history"]"#,
            3,
        );
        assert_eq!(c.verdict, Verdict::Partial);
        assert!(c.degraded.iter().any(|d| d.contains("nativeMessaging")));
        assert!(c
            .notes
            .iter()
            .any(|n| n.starts_with("optional:") && n.contains("history")));
    }

    #[test]
    fn unsupported_keys_and_main_world_noted() {
        let c = analyze(
            r#""devtools_page":"d.html","action":{"default_popup":"p.html"},"content_scripts":[{"matches":["<all_urls>"],"js":["c.js"],"world":"MAIN"}]"#,
            3,
        );
        assert!(c.degraded.iter().any(|d| d.contains("devtools_page")));
        assert!(c.notes.iter().any(|n| n.contains("MAIN world")));
        assert!(c.notes.iter().any(|n| n.contains("popup")));
    }

    #[test]
    fn permission_to_namespace_mapping() {
        let names = |p: &str| {
            namespaces_for_permission(p)
                .iter()
                .map(|n| n.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("tabs"), ["tabs"]);
        assert_eq!(
            names("storage"),
            [
                "storage.local",
                "storage.sync",
                "storage.session",
                "storage.managed"
            ]
        );
        assert_eq!(names("webRequestBlocking"), ["webRequest"]);
        assert_eq!(
            names("declarativeNetRequestFeedback"),
            ["declarativeNetRequest"]
        );
        assert!(names("activeTab").is_empty());
        assert!(names("nonsense").is_empty());
    }

    // ---- URLs ------------------------------------------------------------------------------------

    #[test]
    fn extension_urls() {
        assert_eq!(
            extension_url("abc", "icons/a.png").unwrap(),
            "chrome-extension://abc/icons/a.png"
        );
        assert_eq!(
            extension_url("abc", "/icons/a.png").unwrap(),
            "chrome-extension://abc/icons/a.png"
        );
        assert_eq!(extension_url("abc", "").unwrap(), "chrome-extension://abc/");
        assert!(extension_url("abc", "../x").is_err());
        assert!(extension_url("", "x").is_err());
        assert!(extension_url("a/b", "x").is_err());
    }

    #[test]
    fn resolving_extension_urls_is_traversal_safe() {
        assert_eq!(
            resolve_extension_url("chrome-extension://abc/popup/p.html?x=1#y").unwrap(),
            ("abc".into(), "popup/p.html".into())
        );
        assert_eq!(
            resolve_extension_url("chrome-extension://abc").unwrap(),
            ("abc".into(), String::new())
        );
        assert_eq!(
            resolve_extension_url("chrome-extension://abc/").unwrap(),
            ("abc".into(), String::new())
        );
        for bad in [
            "chrome-extension://abc/../etc/passwd",
            "chrome-extension://abc/a/../../b",
            "chrome-extension://abc/%2e%2e/x",
            "chrome-extension://abc//etc/passwd",
            "chrome-extension://abc/a\\b",
            "chrome-extension:///x",
            "https://abc/x",
            "chrome-extension://a%2Fb/x",
            "chrome-extension://abc/a%2fb",
            "chrome-extension://abc/C:/x",
        ] {
            assert!(resolve_extension_url(bad).is_err(), "{bad}");
        }
    }

    // ---- shim ---------------------------------------------------------------------------------------

    use ArgKind::String as Str;
    use ArgKind::{Array, Bool, Function, Null, Number, Object, Undefined};

    #[test]
    fn call_style_selection() {
        assert_eq!(
            decide_style(ApiObject::Chrome, &[Str, Function]).unwrap(),
            (CallStyle::Callback, Some(1))
        );
        assert_eq!(
            decide_style(ApiObject::Chrome, &[Str]).unwrap(),
            (CallStyle::Promise, None)
        );
        assert_eq!(
            decide_style(ApiObject::Chrome, &[]).unwrap(),
            (CallStyle::Promise, None)
        );
        assert_eq!(
            decide_style(ApiObject::Chrome, &[Function]).unwrap(),
            (CallStyle::Callback, Some(0))
        );
        assert_eq!(
            decide_style(ApiObject::Browser, &[Str]).unwrap(),
            (CallStyle::Promise, None)
        );
        assert_eq!(
            decide_style(ApiObject::Browser, &[Str, Function]),
            Err(ShimError::CallbackNotSupported)
        );
        // A function that is not last is not a callback; schema resolution will reject it.
        assert_eq!(
            decide_style(ApiObject::Chrome, &[Function, Str]).unwrap(),
            (CallStyle::Promise, None)
        );
    }

    fn bind(path: &str, args: &[ArgKind]) -> Result<Vec<Option<usize>>, ShimError> {
        resolve_args(method_sig(path).unwrap().params, args)
    }

    #[test]
    fn send_message_optional_argument_shifting() {
        assert_eq!(
            bind("runtime.sendMessage", &[Str]).unwrap(),
            [None, Some(0), None]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Object]).unwrap(),
            [None, Some(0), None]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Str, Object]).unwrap(),
            [Some(0), Some(1), None]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Str, Object, Object]).unwrap(),
            [Some(0), Some(1), Some(2)]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Object, Object]).unwrap(),
            [None, Some(0), Some(1)]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Undefined, Object]).unwrap(),
            [None, Some(1), None]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Null, Str]).unwrap(),
            [None, Some(1), None]
        );
        assert_eq!(
            bind("runtime.sendMessage", &[Number]).unwrap(),
            [None, Some(0), None]
        );
        assert!(matches!(
            bind("runtime.sendMessage", &[]),
            Err(ShimError::MissingArgument("message"))
        ));
        assert_eq!(
            bind("runtime.sendMessage", &[Str, Object, Object, Object]),
            Err(ShimError::TooManyArguments)
        );
    }

    #[test]
    fn storage_get_variants() {
        assert_eq!(bind("storage.local.get", &[]).unwrap(), [None]);
        assert_eq!(bind("storage.sync.get", &[Str]).unwrap(), [Some(0)]);
        assert_eq!(bind("storage.session.get", &[Array]).unwrap(), [Some(0)]);
        assert_eq!(bind("storage.local.get", &[Object]).unwrap(), [Some(0)]);
        assert_eq!(bind("storage.local.get", &[Null]).unwrap(), [None]);
        assert_eq!(bind("storage.local.set", &[Object]).unwrap(), [Some(0)]);
        assert!(matches!(
            bind("storage.local.set", &[Str]),
            Err(ShimError::TypeMismatch { param: "items", .. })
        ));
        assert!(matches!(
            bind("storage.local.set", &[]),
            Err(ShimError::MissingArgument("items"))
        ));
        assert_eq!(
            bind("storage.local.clear", &[]).unwrap(),
            Vec::<Option<usize>>::new()
        );
        assert_eq!(
            bind("storage.local.clear", &[Object]),
            Err(ShimError::TooManyArguments)
        );
    }

    #[test]
    fn required_type_checks() {
        assert!(matches!(
            bind("tabs.sendMessage", &[Str, Object]),
            Err(ShimError::TypeMismatch { param: "tabId", .. })
        ));
        assert_eq!(
            bind("tabs.sendMessage", &[Number, Object]).unwrap(),
            [Some(0), Some(1), None]
        );
        assert_eq!(
            bind("tabs.sendMessage", &[Number, Str, Object]).unwrap(),
            [Some(0), Some(1), Some(2)]
        );
        assert!(matches!(
            bind("runtime.getURL", &[Number]),
            Err(ShimError::TypeMismatch { .. })
        ));
        // message: any accepts undefined when it is the only candidate.
        assert_eq!(
            bind("runtime.sendMessage", &[Str, Undefined]).unwrap(),
            [Some(0), Some(1), None]
        );
        assert_eq!(
            bind("i18n.getMessage", &[Str, Array]).unwrap(),
            [Some(0), Some(1), None]
        );
        assert_eq!(
            bind("i18n.getMessage", &[Str, Str]).unwrap(),
            [Some(0), Some(1), None]
        );
    }

    #[test]
    fn method_sig_lookup() {
        assert!(method_sig("runtime.sendMessage").is_some());
        assert!(method_sig("storage.local.get").is_some());
        assert!(method_sig("storage.managed.get").is_some());
        assert!(method_sig("nope.nothing").is_none());
        // Every signature must be satisfiable and keep optionals reachable.
        for sig in METHOD_SIGS {
            let required = sig.params.iter().filter(|p| !p.optional).count();
            let args: Vec<ArgKind> = sig
                .params
                .iter()
                .filter(|p| !p.optional)
                .map(|p| match p.ty {
                    ArgType::Number => Number,
                    ArgType::String | ArgType::Any => Str,
                    ArgType::Object => Object,
                    ArgType::Array => Array,
                    ArgType::Bool => Bool,
                })
                .collect();
            let bound =
                resolve_args(sig.params, &args).unwrap_or_else(|e| panic!("{}: {e}", sig.path));
            assert_eq!(bound.iter().flatten().count(), required, "{}", sig.path);
        }
    }

    #[test]
    fn listener_return_semantics() {
        use ListenerAction::*;
        use ListenerReturn as R;
        assert_eq!(classify_listener_return(R::True, false), AwaitSendResponse);
        assert_eq!(classify_listener_return(R::Promise, false), AwaitPromise);
        assert_eq!(classify_listener_return(R::Undefined, false), DeclineNow);
        assert_eq!(classify_listener_return(R::False, false), DeclineNow);
        assert_eq!(classify_listener_return(R::Other, false), DeclineNow);
        assert_eq!(classify_listener_return(R::True, true), DeclineNow);
    }

    #[test]
    fn reply_translation() {
        let value = ReplyOutcome::Response(Json::str("ok"));
        assert_eq!(
            message_reply_to_js(ApiObject::Chrome, &value),
            JsResult::Value(Json::str("ok"))
        );
        assert_eq!(
            message_reply_to_js(ApiObject::Browser, &value),
            JsResult::Value(Json::str("ok"))
        );
        assert_eq!(
            message_reply_to_js(ApiObject::Chrome, &ReplyOutcome::NoResponse),
            JsResult::Error("The message port closed before a response was received.".into())
        );
        assert_eq!(
            message_reply_to_js(ApiObject::Browser, &ReplyOutcome::NoResponse),
            JsResult::Undefined
        );
    }
}
