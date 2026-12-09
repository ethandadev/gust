//! Extension permission model: the permission table, install and request prompt
//! data, optional permissions, per-site access and `activeTab` grants.
//!
//! This module decides; it never shows UI. A UI layer renders [`InstallPrompt`] and
//! [`PermissionPrompt`] and reports the user's answer back through
//! [`PermissionState::complete_request`]. Prompt strings are paraphrases of Chrome's
//! and are not authoritative; see `docs/EXTENSIONS.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::json::{Json, Limits};
use super::manifest::Manifest;
use super::match_patterns::{parse_url, HostSpec, MatchPattern, MatchPatternSet, UrlParts};

// ---------------------------------------------------------------------------
// Permission table
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Both,
    ChromeOnly,
    FirefoxOnly,
}

#[derive(Clone, Copy, Debug)]
pub struct PermissionInfo {
    pub name: &'static str,
    /// Install-time warning, `None` when the permission is not shown to users on its own.
    pub warning: Option<&'static str>,
    /// May appear in `optional_permissions`.
    pub optional_ok: bool,
    pub engine: Engine,
}

const fn p(
    name: &'static str,
    warning: Option<&'static str>,
    optional_ok: bool,
    engine: Engine,
) -> PermissionInfo {
    PermissionInfo {
        name,
        warning,
        optional_ok,
        engine,
    }
}

const HISTORY_READ: &str = "Read your browsing history";
const HISTORY_RW: &str = "Read and change your browsing history";

pub const PERMISSIONS: &[PermissionInfo] = &[
    p("activeTab", None, false, Engine::Both),
    p("alarms", None, true, Engine::Both),
    p("background", None, false, Engine::ChromeOnly),
    p("bookmarks", Some("Read and change your bookmarks"), true, Engine::Both),
    p("browserSettings", Some("Read and modify browser settings"), true, Engine::FirefoxOnly),
    p("browsingData", Some("Clear recent browsing history, cookies and related data"), true, Engine::Both),
    p("captivePortal", None, true, Engine::FirefoxOnly),
    p("clipboardRead", Some("Read data you copy and paste"), true, Engine::Both),
    p("clipboardWrite", Some("Modify data you copy and paste"), true, Engine::Both),
    p("contentSettings", Some("Change your settings that control websites' access to features such as cookies, JavaScript, camera and location"), true, Engine::ChromeOnly),
    p("contextMenus", None, false, Engine::ChromeOnly),
    p("contextualIdentities", Some("Access contextual identities (containers)"), true, Engine::FirefoxOnly),
    p("cookies", None, true, Engine::Both),
    p("debugger", Some("Access the page debugger backend"), true, Engine::ChromeOnly),
    p("declarativeContent", None, false, Engine::ChromeOnly),
    p("declarativeNetRequest", Some("Block content on any page"), true, Engine::Both),
    p("declarativeNetRequestFeedback", Some(HISTORY_READ), true, Engine::Both),
    p("declarativeNetRequestWithHostAccess", None, true, Engine::Both),
    p("desktopCapture", Some("Capture content of your screen"), true, Engine::ChromeOnly),
    p("devtools", None, false, Engine::Both),
    p("dns", Some("Resolve domain names"), true, Engine::FirefoxOnly),
    p("downloads", Some("Manage your downloads"), true, Engine::Both),
    p("downloads.open", Some("Open downloaded files"), true, Engine::Both),
    p("favicon", None, true, Engine::ChromeOnly),
    p("find", None, true, Engine::FirefoxOnly),
    p("fontSettings", None, true, Engine::ChromeOnly),
    p("gcm", None, false, Engine::ChromeOnly),
    p("geolocation", Some("Detect your physical location"), true, Engine::Both),
    p("history", Some(HISTORY_RW), true, Engine::Both),
    p("identity", None, true, Engine::Both),
    p("idle", None, true, Engine::Both),
    p("management", Some("Manage your apps, extensions, and themes"), true, Engine::Both),
    p("menus", None, true, Engine::FirefoxOnly),
    p("menus.overrideContext", None, true, Engine::FirefoxOnly),
    p("nativeMessaging", Some("Communicate with cooperating native applications"), true, Engine::Both),
    p("nativeMessagingFromContent", Some("Communicate with cooperating native applications from content scripts"), true, Engine::FirefoxOnly),
    p("notifications", Some("Display notifications"), true, Engine::Both),
    p("offscreen", None, false, Engine::ChromeOnly),
    p("pageCapture", Some("Read and change all your data on all websites"), true, Engine::ChromeOnly),
    p("pkcs11", Some("Provide cryptographic authentication services"), true, Engine::FirefoxOnly),
    p("power", None, true, Engine::ChromeOnly),
    p("printing", Some("Print"), true, Engine::ChromeOnly),
    p("privacy", Some("Change your privacy-related settings"), true, Engine::Both),
    p("proxy", Some("Read and change all your data on all websites"), true, Engine::Both),
    p("readingList", Some("Read and change entries in the reading list"), true, Engine::ChromeOnly),
    p("scripting", None, true, Engine::Both),
    p("search", None, true, Engine::Both),
    p("sessions", Some(HISTORY_READ), true, Engine::Both),
    p("sidePanel", None, false, Engine::ChromeOnly),
    p("storage", None, false, Engine::Both),
    p("system.cpu", None, true, Engine::ChromeOnly),
    p("system.display", None, true, Engine::ChromeOnly),
    p("system.memory", None, true, Engine::ChromeOnly),
    p("system.storage", None, true, Engine::ChromeOnly),
    p("tabCapture", Some("Capture content of the current tab"), true, Engine::ChromeOnly),
    p("tabGroups", None, true, Engine::ChromeOnly),
    p("tabs", Some(HISTORY_READ), true, Engine::Both),
    p("theme", None, true, Engine::FirefoxOnly),
    p("topSites", Some("Read a list of your most frequently visited websites"), true, Engine::Both),
    p("tts", None, true, Engine::ChromeOnly),
    p("ttsEngine", Some("Read all text spoken using synthesized speech"), true, Engine::ChromeOnly),
    p("unlimitedStorage", None, false, Engine::Both),
    p("userScripts", None, true, Engine::Both),
    p("webNavigation", Some(HISTORY_READ), true, Engine::Both),
    p("webRequest", None, true, Engine::Both),
    p("webRequestAuthProvider", None, false, Engine::Both),
    p("webRequestBlocking", Some("Block content on any page"), false, Engine::Both),
    p("webRequestFilterResponse", None, true, Engine::FirefoxOnly),
    p("webRequestFilterResponse.serviceWorkerScript", None, false, Engine::FirefoxOnly),
];

pub fn lookup(name: &str) -> Option<&'static PermissionInfo> {
    PERMISSIONS.iter().find(|info| info.name == name)
}

/// Problems worth telling an extension author about that do not stop loading.
pub fn audit_manifest(manifest: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    for name in &manifest.permissions {
        match lookup(name) {
            None => out.push(format!("permission \"{name}\" is unknown and is ignored")),
            Some(info) => {
                if info.name == "webRequestBlocking" && manifest.manifest_version >= 3 {
                    out.push("\"webRequestBlocking\" is only available in manifest_version 2; use declarativeNetRequest".into());
                }
            }
        }
    }
    for name in &manifest.optional_permissions {
        match lookup(name) {
            None => out.push(format!(
                "optional permission \"{name}\" is unknown and is ignored"
            )),
            Some(info) if !info.optional_ok => {
                out.push(format!(
                    "permission \"{name}\" cannot be listed in optional_permissions"
                ));
            }
            Some(_) => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Permission sets
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PermissionSet {
    pub api: BTreeSet<String>,
    pub hosts: MatchPatternSet,
}

impl PermissionSet {
    pub fn is_empty(&self) -> bool {
        self.api.is_empty() && self.hosts.is_empty()
    }

    /// Parse the `{permissions: [...], origins: [...]}` argument of `permissions.*`.
    pub fn from_json(value: &Json) -> Result<PermissionSet, String> {
        let obj = value
            .as_object()
            .ok_or("expected an object with \"permissions\" and/or \"origins\"")?;
        for key in obj.keys() {
            if key != "permissions" && key != "origins" {
                return Err(format!("unexpected property \"{key}\""));
            }
        }
        let list = |key: &str| -> Result<Vec<String>, String> {
            match obj.get(key) {
                None => Ok(vec![]),
                Some(Json::Arr(items)) if items.len() <= 512 => items
                    .iter()
                    .map(|i| match i {
                        Json::Str(s) if s.len() <= 2048 => Ok(s.clone()),
                        _ => Err(format!("\"{key}\" must contain strings")),
                    })
                    .collect(),
                Some(_) => Err(format!("\"{key}\" must be an array of at most 512 strings")),
            }
        };
        let mut set = PermissionSet::default();
        for name in list("permissions")? {
            if name.contains("://") || name == "<all_urls>" {
                return Err(format!(
                    "\"{name}\" is a host pattern; put it in \"origins\""
                ));
            }
            set.api.insert(name);
        }
        for origin in list("origins")? {
            let pattern = MatchPattern::parse(&origin)
                .map_err(|e| format!("invalid origin \"{origin}\": {e}"))?;
            set.hosts.push(pattern);
        }
        Ok(set)
    }

    pub fn to_json(&self) -> Json {
        Json::obj([
            (
                "permissions",
                Json::Arr(self.api.iter().map(|s| Json::str(s)).collect()),
            ),
            (
                "origins",
                Json::Arr(self.hosts.sources().iter().map(|s| Json::str(s)).collect()),
            ),
        ])
    }

    pub fn union(&self, other: &PermissionSet) -> PermissionSet {
        PermissionSet {
            api: self.api.union(&other.api).cloned().collect(),
            hosts: self.hosts.union(&other.hosts),
        }
    }

    /// Remove `other`'s API names and exactly-equal host patterns.
    pub fn without(&self, other: &PermissionSet) -> PermissionSet {
        let drop: BTreeSet<String> = other.hosts.sources().into_iter().collect();
        PermissionSet {
            api: self.api.difference(&other.api).cloned().collect(),
            hosts: MatchPatternSet::new(
                self.hosts
                    .patterns()
                    .iter()
                    .filter(|p| !drop.contains(p.as_str()))
                    .cloned()
                    .collect(),
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Prompt data
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarningKind {
    Api,
    Host,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptWarning {
    pub kind: WarningKind,
    pub text: String,
    /// Expandable list (the individual sites when the text summarises many).
    pub details: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPrompt {
    pub ext_name: String,
    pub ext_version: String,
    pub warnings: Vec<PromptWarning>,
    /// Number of optional permissions the extension may ask for later (not listed individually).
    pub optional_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionPrompt {
    pub ext_id: String,
    pub ext_name: String,
    pub warnings: Vec<PromptWarning>,
    /// Exactly what is granted if the user accepts.
    pub requested: PermissionSet,
}

fn display_host(pattern: &MatchPattern) -> Option<String> {
    match &pattern.host {
        HostSpec::Any => None,
        HostSpec::Exact(h) | HostSpec::Subdomains(h) => Some(h.clone()),
    }
}

/// Prompt lines for a set of host patterns.
pub fn host_warnings(hosts: &MatchPatternSet) -> Vec<PromptWarning> {
    if hosts.is_empty() {
        return vec![];
    }
    let warn = |text: String, details: Vec<String>| PromptWarning {
        kind: WarningKind::Host,
        text,
        details,
    };
    if hosts.has_all_hosts()
        || hosts
            .patterns()
            .iter()
            .any(|p| p.host == HostSpec::Any && !p.as_str().starts_with("file:"))
    {
        return vec![warn(
            "Read and change all your data on all websites".into(),
            vec![],
        )];
    }
    let mut sites: Vec<String> = Vec::new();
    let mut files = false;
    for pattern in hosts.patterns() {
        match display_host(pattern) {
            Some(host) => {
                if !sites.contains(&host) {
                    sites.push(host);
                }
            }
            None => files = true,
        }
    }
    let mut out = Vec::new();
    match sites.len() {
        0 => {}
        1 => out.push(warn(
            format!("Read and change your data on {}", sites[0]),
            vec![],
        )),
        2 => out.push(warn(
            format!("Read and change your data on {} and {}", sites[0], sites[1]),
            vec![],
        )),
        n => out.push(warn(
            format!("Read and change your data on {n} websites"),
            sites,
        )),
    }
    if files {
        out.push(warn(
            "Read and change your data on local files".into(),
            vec![],
        ));
    }
    out
}

/// Prompt lines for a set of API permissions, in first-appearance order, deduplicated.
pub fn api_warnings<'a, I: IntoIterator<Item = &'a String>>(names: I) -> Vec<PromptWarning> {
    let mut texts: Vec<&'static str> = Vec::new();
    for name in names {
        if let Some(text) = lookup(name).and_then(|i| i.warning) {
            if !texts.contains(&text) {
                texts.push(text);
            }
        }
    }
    if texts.contains(&HISTORY_RW) {
        texts.retain(|t| *t != HISTORY_READ);
    }
    texts
        .into_iter()
        .map(|t| PromptWarning {
            kind: WarningKind::Api,
            text: t.to_string(),
            details: vec![],
        })
        .collect()
}

/// What the manifest asks for at install time. Content script match patterns count as
/// host access, exactly as in Chrome.
pub fn required_permissions(manifest: &Manifest) -> PermissionSet {
    let mut hosts = MatchPatternSet::new(manifest.host_permissions.clone());
    for script in &manifest.content_scripts {
        for pattern in &script.matches {
            hosts.push(pattern.clone());
        }
    }
    PermissionSet {
        api: manifest.permissions.iter().cloned().collect(),
        hosts,
    }
}

pub fn optional_permissions(manifest: &Manifest) -> PermissionSet {
    PermissionSet {
        api: manifest.optional_permissions.iter().cloned().collect(),
        hosts: MatchPatternSet::new(manifest.optional_host_permissions.clone()),
    }
}

pub fn install_prompt(manifest: &Manifest) -> InstallPrompt {
    let required = required_permissions(manifest);
    let mut warnings = api_warnings(manifest.permissions.iter());
    warnings.extend(host_warnings(&required.hosts));
    let optional = optional_permissions(manifest);
    InstallPrompt {
        ext_name: manifest.name.clone(),
        ext_version: manifest.version.clone(),
        warnings,
        optional_count: optional.api.len() + optional.hosts.len(),
    }
}

// ---------------------------------------------------------------------------
// Per-extension state
// ---------------------------------------------------------------------------

/// The user-facing "Site access" control for host permissions.
#[derive(Clone, Debug, PartialEq)]
pub enum SiteAccess {
    OnClick,
    OnSpecificSites(MatchPatternSet),
    OnAllSites,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionError {
    Empty,
    NotDeclared(String),
    CannotBeOptional(String),
    NeedsUserGesture,
    RemoveRequired(String),
    NoActiveTab,
    InvalidState(String),
}

impl fmt::Display for PermissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PermissionError::Empty => f.write_str("Permissions request is empty."),
            PermissionError::NotDeclared(p) => {
                write!(f, "Only permissions or origins listed in the manifest's optional or required permissions may be requested (\"{p}\").")
            }
            PermissionError::CannotBeOptional(p) => {
                write!(f, "The permission \"{p}\" cannot be requested at runtime.")
            }
            PermissionError::NeedsUserGesture => {
                f.write_str("This function must be called during a user gesture")
            }
            PermissionError::RemoveRequired(p) => {
                write!(f, "You cannot remove required permissions (\"{p}\").")
            }
            PermissionError::NoActiveTab => {
                f.write_str("The extension has not been granted the \"activeTab\" permission.")
            }
            PermissionError::InvalidState(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for PermissionError {}

#[derive(Clone, Debug, PartialEq)]
pub enum RequestOutcome {
    /// Everything asked for is already effective.
    AlreadyGranted,
    /// Show this prompt; call `complete_request` with the answer.
    NeedsPrompt(PermissionPrompt),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveTabGrant {
    origin: String,
}

#[derive(Clone, Debug)]
pub struct PermissionState {
    pub ext_id: String,
    required: PermissionSet,
    optional: PermissionSet,
    granted: PermissionSet,
    site_access: SiteAccess,
    active_tab: BTreeMap<u32, ActiveTabGrant>,
    file_access: bool,
    allowed_in_private: bool,
}

impl PermissionState {
    /// `hosts_granted_on_install`: Chrome grants declared hosts at install (the user may withhold
    /// them later); pass `false` to model hosts as ungranted until the user allows them.
    pub fn new(
        ext_id: &str,
        manifest: &Manifest,
        hosts_granted_on_install: bool,
    ) -> PermissionState {
        PermissionState {
            ext_id: ext_id.to_string(),
            required: required_permissions(manifest),
            optional: optional_permissions(manifest),
            granted: PermissionSet::default(),
            site_access: if hosts_granted_on_install {
                SiteAccess::OnAllSites
            } else {
                SiteAccess::OnClick
            },
            active_tab: BTreeMap::new(),
            file_access: false,
            allowed_in_private: false,
        }
    }

    pub fn required(&self) -> &PermissionSet {
        &self.required
    }
    pub fn optional(&self) -> &PermissionSet {
        &self.optional
    }
    pub fn site_access(&self) -> &SiteAccess {
        &self.site_access
    }
    pub fn file_access(&self) -> bool {
        self.file_access
    }
    pub fn allowed_in_private(&self) -> bool {
        self.allowed_in_private
    }
    pub fn set_file_access(&mut self, allowed: bool) {
        self.file_access = allowed;
    }
    pub fn set_allowed_in_private(&mut self, allowed: bool) {
        self.allowed_in_private = allowed;
    }

    /// Change the site-access mode. Specific sites must lie within the declared required hosts.
    pub fn set_site_access(&mut self, mode: SiteAccess) -> Result<(), PermissionError> {
        if let SiteAccess::OnSpecificSites(sites) = &mode {
            if let Some(bad) = sites
                .patterns()
                .iter()
                .find(|s| !self.required.hosts.patterns().iter().any(|r| r.subsumes(s)))
            {
                return Err(PermissionError::NotDeclared(bad.as_str().to_string()));
            }
        }
        self.site_access = mode;
        Ok(())
    }

    /// Host patterns the extension may use right now (excluding `activeTab`).
    pub fn effective_hosts(&self) -> MatchPatternSet {
        let base = match &self.site_access {
            SiteAccess::OnAllSites => self.required.hosts.clone(),
            SiteAccess::OnSpecificSites(s) => s.clone(),
            SiteAccess::OnClick => MatchPatternSet::default(),
        };
        base.union(&self.granted.hosts)
    }

    pub fn has_api(&self, name: &str) -> bool {
        self.required.api.contains(name) || self.granted.api.contains(name)
    }

    /// May the extension read or change the page at `url` (in `tab`, if any)?
    pub fn can_access_url(&self, url: &UrlParts, tab: Option<u32>) -> bool {
        if !url.is_hierarchical() || (url.scheme == "file" && !self.file_access) {
            return false;
        }
        if self.effective_hosts().matches(url) {
            return true;
        }
        tab.and_then(|t| self.active_tab.get(&t))
            .is_some_and(|g| g.origin == url.origin())
    }

    pub fn can_access_str(&self, url: &str, tab: Option<u32>) -> bool {
        parse_url(url).is_some_and(|u| self.can_access_url(&u, tab))
    }

    /// `permissions.getAll()`.
    pub fn get_all(&self) -> PermissionSet {
        PermissionSet {
            api: self
                .required
                .api
                .union(&self.granted.api)
                .cloned()
                .collect(),
            hosts: self.effective_hosts(),
        }
    }

    /// `permissions.contains(set)`.
    pub fn contains(&self, set: &PermissionSet) -> bool {
        set.api.iter().all(|a| self.has_api(a)) && self.effective_hosts().subsumes_set(&set.hosts)
    }

    /// First half of `permissions.request`: validate, then say whether a prompt is needed.
    pub fn begin_request(
        &self,
        ext_name: &str,
        wanted: &PermissionSet,
        user_gesture: bool,
    ) -> Result<RequestOutcome, PermissionError> {
        if wanted.is_empty() {
            return Err(PermissionError::Empty);
        }
        let mut needed = PermissionSet::default();
        for name in &wanted.api {
            if self.has_api(name) {
                continue;
            }
            if !self.optional.api.contains(name) {
                return Err(PermissionError::NotDeclared(name.clone()));
            }
            if lookup(name).is_none_or(|i| !i.optional_ok) {
                return Err(PermissionError::CannotBeOptional(name.clone()));
            }
            needed.api.insert(name.clone());
        }
        let effective = self.effective_hosts();
        for pattern in wanted.hosts.patterns() {
            if effective.patterns().iter().any(|e| e.subsumes(pattern)) {
                continue;
            }
            let declared = self
                .optional
                .hosts
                .patterns()
                .iter()
                .chain(self.required.hosts.patterns())
                .any(|d| d.subsumes(pattern));
            if !declared {
                return Err(PermissionError::NotDeclared(pattern.as_str().to_string()));
            }
            needed.hosts.push(pattern.clone());
        }
        if needed.is_empty() {
            return Ok(RequestOutcome::AlreadyGranted);
        }
        if !user_gesture {
            return Err(PermissionError::NeedsUserGesture);
        }
        let mut warnings = api_warnings(needed.api.iter());
        warnings.extend(host_warnings(&needed.hosts));
        Ok(RequestOutcome::NeedsPrompt(PermissionPrompt {
            ext_id: self.ext_id.clone(),
            ext_name: ext_name.to_string(),
            warnings,
            requested: needed,
        }))
    }

    /// Second half: apply the user's answer. Returns what was newly granted (for `onAdded`).
    pub fn complete_request(
        &mut self,
        prompt: &PermissionPrompt,
        accepted: bool,
    ) -> Option<PermissionSet> {
        if !accepted || prompt.ext_id != self.ext_id {
            return None;
        }
        self.granted = self.granted.union(&prompt.requested);
        Some(prompt.requested.clone())
    }

    /// `permissions.remove(set)`. Returns what was actually removed (for `onRemoved`).
    pub fn remove(&mut self, set: &PermissionSet) -> Result<PermissionSet, PermissionError> {
        if let Some(name) = set.api.iter().find(|a| self.required.api.contains(*a)) {
            return Err(PermissionError::RemoveRequired(name.clone()));
        }
        let required_hosts: BTreeSet<String> = self.required.hosts.sources().into_iter().collect();
        if let Some(h) = set
            .hosts
            .patterns()
            .iter()
            .find(|h| required_hosts.contains(h.as_str()))
        {
            return Err(PermissionError::RemoveRequired(h.as_str().to_string()));
        }
        let before = self.granted.clone();
        self.granted = self.granted.without(set);
        Ok(before.without(&self.granted))
    }

    // ---- activeTab ------------------------------------------------------------------

    /// The user invoked the extension on `tab` (toolbar click, shortcut, context menu).
    pub fn grant_active_tab(&mut self, tab: u32, url: &str) -> Result<(), PermissionError> {
        if !self.required.api.contains("activeTab") {
            return Err(PermissionError::NoActiveTab);
        }
        let parts = parse_url(url)
            .filter(|u| u.is_hierarchical())
            .ok_or(PermissionError::NoActiveTab)?;
        self.active_tab.insert(
            tab,
            ActiveTabGrant {
                origin: parts.origin(),
            },
        );
        Ok(())
    }

    /// Navigation committed in `tab`: the grant survives only same-origin navigations.
    pub fn on_navigation(&mut self, tab: u32, new_url: &str) {
        let same = parse_url(new_url).is_some_and(|u| {
            self.active_tab
                .get(&tab)
                .is_some_and(|g| g.origin == u.origin())
        });
        if !same {
            self.active_tab.remove(&tab);
        }
    }

    pub fn on_tab_closed(&mut self, tab: u32) {
        self.active_tab.remove(&tab);
    }

    pub fn has_active_tab_grant(&self, tab: u32) -> bool {
        self.active_tab.contains_key(&tab)
    }

    // ---- persistence ------------------------------------------------------------------

    /// State worth keeping across sessions. `activeTab` grants are deliberately not saved.
    pub fn to_json(&self) -> Json {
        let (mode, sites) = match &self.site_access {
            SiteAccess::OnClick => ("on_click", MatchPatternSet::default()),
            SiteAccess::OnAllSites => ("all_sites", MatchPatternSet::default()),
            SiteAccess::OnSpecificSites(s) => ("specific_sites", s.clone()),
        };
        Json::obj([
            ("granted", self.granted.to_json()),
            ("site_access", Json::str(mode)),
            (
                "sites",
                Json::Arr(sites.sources().iter().map(|s| Json::str(s)).collect()),
            ),
            ("file_access", Json::Bool(self.file_access)),
            ("allowed_in_private", Json::Bool(self.allowed_in_private)),
        ])
    }

    /// Restore saved state, clamping it to what the manifest declares so that a tampered file
    /// cannot grant more than the extension asked for. Fails without changing anything.
    pub fn restore(&mut self, saved: &str) -> Result<(), PermissionError> {
        let bad = |m: &str| PermissionError::InvalidState(m.to_string());
        let root = super::json::parse(saved, Limits::DEFAULT).map_err(|e| bad(&e.to_string()))?;
        let granted = PermissionSet::from_json(
            root.get("granted")
                .ok_or_else(|| bad("missing \"granted\""))?,
        )
        .map_err(|e| PermissionError::InvalidState(e))?;
        for name in &granted.api {
            if !self.optional.api.contains(name) || lookup(name).is_none_or(|i| !i.optional_ok) {
                return Err(PermissionError::NotDeclared(name.clone()));
            }
        }
        for pattern in granted.hosts.patterns() {
            let declared = self
                .optional
                .hosts
                .patterns()
                .iter()
                .chain(self.required.hosts.patterns())
                .any(|d| d.subsumes(pattern));
            if !declared {
                return Err(PermissionError::NotDeclared(pattern.as_str().to_string()));
            }
        }
        let mode = root
            .get("site_access")
            .and_then(Json::as_str)
            .ok_or_else(|| bad("missing \"site_access\""))?;
        let site_access = match mode {
            "on_click" => SiteAccess::OnClick,
            "all_sites" => SiteAccess::OnAllSites,
            "specific_sites" => {
                let list = root
                    .get("sites")
                    .and_then(Json::as_array)
                    .ok_or_else(|| bad("missing \"sites\""))?;
                let strings: Vec<&str> = list.iter().filter_map(Json::as_str).collect();
                if strings.len() != list.len() {
                    return Err(bad("\"sites\" must contain strings"));
                }
                let set = MatchPatternSet::parse_all(&strings)
                    .map_err(|(i, e)| PermissionError::InvalidState(format!("sites[{i}]: {e}")))?;
                SiteAccess::OnSpecificSites(set)
            }
            other => {
                return Err(PermissionError::InvalidState(format!(
                    "unknown site_access \"{other}\""
                )))
            }
        };
        let file_access = root
            .get("file_access")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let allowed_in_private = root
            .get("allowed_in_private")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let previous = (self.granted.clone(), self.site_access.clone());
        self.granted = granted;
        if let Err(e) = self.set_site_access(site_access) {
            self.granted = previous.0;
            self.site_access = previous.1;
            return Err(e);
        }
        self.file_access = file_access;
        self.allowed_in_private = allowed_in_private;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> Manifest {
        Manifest::parse_str(&format!(
            r#"{{"manifest_version":3,"name":"Test Ext","version":"1.2",{extra}}}"#
        ))
        .unwrap()
    }

    fn set(perms: &[&str], origins: &[&str]) -> PermissionSet {
        PermissionSet {
            api: perms.iter().map(|s| s.to_string()).collect(),
            hosts: MatchPatternSet::parse_all(origins).unwrap(),
        }
    }

    fn state(extra: &str) -> PermissionState {
        PermissionState::new("ext", &manifest(extra), true)
    }

    // ---- table --------------------------------------------------------------------------

    #[test]
    fn table_is_consistent() {
        let mut names = BTreeSet::new();
        for info in PERMISSIONS {
            assert!(names.insert(info.name), "duplicate {}", info.name);
            assert!(!info.name.contains("://"));
        }
        assert!(lookup("tabs").is_some());
        assert!(lookup("nonsense").is_none());
        assert!(!lookup("activeTab").unwrap().optional_ok);
        assert!(lookup("bookmarks").unwrap().optional_ok);
    }

    #[test]
    fn audit_reports_unknown_and_misplaced_permissions() {
        let m = manifest(
            r#""permissions":["storage","bogus","webRequestBlocking"],"optional_permissions":["activeTab","tabs","nope"]"#,
        );
        let notes = audit_manifest(&m);
        assert!(notes.iter().any(|n| n.contains("\"bogus\"")));
        assert!(notes
            .iter()
            .any(|n| n.contains("webRequestBlocking") && n.contains("manifest_version 2")));
        assert!(notes
            .iter()
            .any(|n| n.contains("activeTab") && n.contains("optional")));
        assert!(notes.iter().any(|n| n.contains("\"nope\"")));
        assert_eq!(notes.len(), 4);
        assert!(audit_manifest(&manifest(r#""permissions":["storage","tabs"]"#)).is_empty());
    }

    // ---- prompts ---------------------------------------------------------------------------

    fn texts(prompt: &InstallPrompt) -> Vec<&str> {
        prompt.warnings.iter().map(|w| w.text.as_str()).collect()
    }

    #[test]
    fn install_prompt_api_warnings_dedupe_and_order() {
        let m = manifest(
            r#""permissions":["storage","tabs","bookmarks","webNavigation","sessions","alarms"]"#,
        );
        let prompt = install_prompt(&m);
        assert_eq!(
            texts(&prompt),
            vec![
                "Read your browsing history",
                "Read and change your bookmarks"
            ]
        );
        assert_eq!(prompt.ext_name, "Test Ext");
        assert_eq!(prompt.ext_version, "1.2");
    }

    #[test]
    fn history_supersedes_read_only_history() {
        let m = manifest(r#""permissions":["tabs","history"]"#);
        assert_eq!(
            texts(&install_prompt(&m)),
            vec!["Read and change your browsing history"]
        );
    }

    #[test]
    fn host_warning_shapes() {
        let all = manifest(r#""host_permissions":["<all_urls>"]"#);
        assert_eq!(
            texts(&install_prompt(&all)),
            vec!["Read and change all your data on all websites"]
        );
        let star = manifest(r#""host_permissions":["*://*/*","https://a.com/*"]"#);
        assert_eq!(
            texts(&install_prompt(&star)),
            vec!["Read and change all your data on all websites"]
        );
        let one =
            manifest(r#""host_permissions":["https://*.example.com/*","http://example.com/x"]"#);
        assert_eq!(
            texts(&install_prompt(&one)),
            vec!["Read and change your data on example.com"]
        );
        let two = manifest(r#""host_permissions":["https://a.com/*","https://b.com/*"]"#);
        assert_eq!(
            texts(&install_prompt(&two)),
            vec!["Read and change your data on a.com and b.com"]
        );
        let many = manifest(
            r#""host_permissions":["https://a.com/*","https://b.com/*","https://c.com/*"]"#,
        );
        let prompt = install_prompt(&many);
        assert_eq!(
            texts(&prompt),
            vec!["Read and change your data on 3 websites"]
        );
        assert_eq!(prompt.warnings[0].details, vec!["a.com", "b.com", "c.com"]);
        let file = manifest(r#""host_permissions":["file:///*"]"#);
        assert_eq!(
            texts(&install_prompt(&file)),
            vec!["Read and change your data on local files"]
        );
    }

    #[test]
    fn content_script_matches_count_as_host_access() {
        let m =
            manifest(r#""content_scripts":[{"matches":["https://news.example/*"],"js":["a.js"]}]"#);
        assert_eq!(
            texts(&install_prompt(&m)),
            vec!["Read and change your data on news.example"]
        );
        let st = PermissionState::new("e", &m, true);
        assert!(st.can_access_str("https://news.example/story", None));
    }

    #[test]
    fn optional_permissions_are_counted_not_listed() {
        let m = manifest(
            r#""optional_permissions":["bookmarks"],"optional_host_permissions":["https://*/*"]"#,
        );
        let prompt = install_prompt(&m);
        assert!(prompt.warnings.is_empty());
        assert_eq!(prompt.optional_count, 2);
    }

    // ---- sets --------------------------------------------------------------------------------

    #[test]
    fn permission_set_json() {
        let v = crate::ext::json::parse(
            r#"{"permissions":["bookmarks"],"origins":["https://a.com/*"]}"#,
            Limits::DEFAULT,
        )
        .unwrap();
        let s = PermissionSet::from_json(&v).unwrap();
        assert!(s.api.contains("bookmarks"));
        assert_eq!(s.hosts.sources(), vec!["https://a.com/*"]);
        assert_eq!(PermissionSet::from_json(&s.to_json()).unwrap(), s);
        for bad in [
            r#"[]"#,
            r#"{"permissions":"x"}"#,
            r#"{"origins":["bad"]}"#,
            r#"{"permissions":["https://a.com/*"]}"#,
            r#"{"permissions":[1]}"#,
            r#"{"extra":1}"#,
        ] {
            let v = crate::ext::json::parse(bad, Limits::DEFAULT).unwrap();
            assert!(PermissionSet::from_json(&v).is_err(), "{bad}");
        }
        assert!(PermissionSet::from_json(&Json::obj([])).unwrap().is_empty());
    }

    // ---- optional permission requests ----------------------------------------------------------

    #[test]
    fn request_flow_for_api_permission() {
        let mut st =
            state(r#""permissions":["storage"],"optional_permissions":["bookmarks","history"]"#);
        let want = set(&["bookmarks"], &[]);
        assert!(!st.contains(&want));
        assert_eq!(
            st.begin_request("Test Ext", &want, false),
            Err(PermissionError::NeedsUserGesture)
        );
        let prompt = match st.begin_request("Test Ext", &want, true).unwrap() {
            RequestOutcome::NeedsPrompt(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(prompt.warnings[0].text, "Read and change your bookmarks");
        assert_eq!(prompt.requested, want);
        // Declined: nothing changes.
        assert!(st.complete_request(&prompt, false).is_none());
        assert!(!st.has_api("bookmarks"));
        // Accepted.
        let added = st.complete_request(&prompt, true).unwrap();
        assert_eq!(added, want);
        assert!(st.has_api("bookmarks") && st.contains(&want));
        assert_eq!(
            st.begin_request("Test Ext", &want, false).unwrap(),
            RequestOutcome::AlreadyGranted
        );
        assert!(st.get_all().api.contains("bookmarks") && st.get_all().api.contains("storage"));
        // Removal
        let removed = st.remove(&want).unwrap();
        assert_eq!(removed, want);
        assert!(!st.has_api("bookmarks"));
        assert!(st.remove(&want).unwrap().is_empty());
    }

    #[test]
    fn request_validation() {
        let st = state(
            r#""permissions":["storage"],"optional_permissions":["bookmarks","activeTab"],"optional_host_permissions":["https://*.a.com/*"]"#,
        );
        assert_eq!(
            st.begin_request("x", &PermissionSet::default(), true),
            Err(PermissionError::Empty)
        );
        assert_eq!(
            st.begin_request("x", &set(&["history"], &[]), true),
            Err(PermissionError::NotDeclared("history".into()))
        );
        assert_eq!(
            st.begin_request("x", &set(&["activeTab"], &[]), true),
            Err(PermissionError::CannotBeOptional("activeTab".into()))
        );
        assert!(matches!(
            st.begin_request("x", &set(&[], &["https://evil.com/*"]), true),
            Err(PermissionError::NotDeclared(_))
        ));
        assert!(matches!(
            st.begin_request("x", &set(&[], &["https://*/*"]), true),
            Err(PermissionError::NotDeclared(_))
        ));
        // A pattern inside the declared optional host is fine; a wider-than-declared one is not.
        assert!(matches!(
            st.begin_request("x", &set(&[], &["https://b.a.com/x*"]), true),
            Ok(RequestOutcome::NeedsPrompt(_))
        ));
        assert!(matches!(
            st.begin_request("x", &set(&[], &["http://b.a.com/*"]), true),
            Err(PermissionError::NotDeclared(_))
        ));
        // Requesting something already effective needs no gesture.
        assert_eq!(
            st.begin_request("x", &set(&["storage"], &[]), false)
                .unwrap(),
            RequestOutcome::AlreadyGranted
        );
    }

    #[test]
    fn optional_host_request_and_effect() {
        let mut st = state(r#""optional_host_permissions":["https://*.a.com/*"]"#);
        assert!(!st.can_access_str("https://www.a.com/", None));
        let want = set(&[], &["https://www.a.com/*"]);
        let prompt = match st.begin_request("Test Ext", &want, true).unwrap() {
            RequestOutcome::NeedsPrompt(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            prompt.warnings[0].text,
            "Read and change your data on www.a.com"
        );
        st.complete_request(&prompt, true);
        assert!(st.can_access_str("https://www.a.com/page", None));
        assert!(!st.can_access_str("https://other.a.com/page", None));
        assert!(st.contains(&want));
        assert_eq!(st.get_all().hosts.sources(), vec!["https://www.a.com/*"]);
        let removed = st.remove(&want).unwrap();
        assert_eq!(removed.hosts.len(), 1);
        assert!(!st.can_access_str("https://www.a.com/page", None));
    }

    #[test]
    fn cannot_remove_required_permissions() {
        let mut st = state(r#""permissions":["storage"],"host_permissions":["https://a.com/*"]"#);
        assert_eq!(
            st.remove(&set(&["storage"], &[])),
            Err(PermissionError::RemoveRequired("storage".into()))
        );
        assert!(matches!(
            st.remove(&set(&[], &["https://a.com/*"])),
            Err(PermissionError::RemoveRequired(_))
        ));
        assert!(st.has_api("storage"));
    }

    #[test]
    fn prompt_for_another_extension_is_ignored() {
        let mut a = state(r#""optional_permissions":["bookmarks"]"#);
        let b = PermissionState::new(
            "other",
            &manifest(r#""optional_permissions":["bookmarks"]"#),
            true,
        );
        let prompt = match b
            .begin_request("B", &set(&["bookmarks"], &[]), true)
            .unwrap()
        {
            RequestOutcome::NeedsPrompt(p) => p,
            other => panic!("{other:?}"),
        };
        assert!(a.complete_request(&prompt, true).is_none());
        assert!(!a.has_api("bookmarks"));
    }

    // ---- site access -----------------------------------------------------------------------------

    #[test]
    fn site_access_modes() {
        let mut st = state(r#""host_permissions":["https://*.a.com/*","https://b.com/*"]"#);
        assert!(st.can_access_str("https://x.a.com/", None));
        assert!(st.can_access_str("https://b.com/", None));
        assert!(!st.can_access_str("https://c.com/", None));

        st.set_site_access(SiteAccess::OnClick).unwrap();
        assert!(!st.can_access_str("https://x.a.com/", None));
        assert!(st.get_all().hosts.is_empty());

        let only = MatchPatternSet::parse_all(&["https://x.a.com/*"]).unwrap();
        st.set_site_access(SiteAccess::OnSpecificSites(only))
            .unwrap();
        assert!(st.can_access_str("https://x.a.com/p", None));
        assert!(!st.can_access_str("https://y.a.com/p", None));
        assert!(!st.can_access_str("https://b.com/", None));

        // Sites outside the declared hosts are refused.
        let wide = MatchPatternSet::parse_all(&["https://evil.com/*"]).unwrap();
        assert!(st
            .set_site_access(SiteAccess::OnSpecificSites(wide))
            .is_err());
        assert!(st.can_access_str("https://x.a.com/p", None)); // unchanged

        st.set_site_access(SiteAccess::OnAllSites).unwrap();
        assert!(st.can_access_str("https://b.com/", None));
    }

    #[test]
    fn withheld_hosts_can_be_regranted_through_request() {
        let mut st = state(r#""host_permissions":["https://a.com/*"]"#);
        st.set_site_access(SiteAccess::OnClick).unwrap();
        let want = set(&[], &["https://a.com/*"]);
        let prompt = match st.begin_request("Test Ext", &want, true).unwrap() {
            RequestOutcome::NeedsPrompt(p) => p,
            other => panic!("{other:?}"),
        };
        st.complete_request(&prompt, true);
        assert!(st.can_access_str("https://a.com/", None));
    }

    #[test]
    fn hosts_not_granted_on_install_model() {
        let st = PermissionState::new(
            "e",
            &manifest(r#""host_permissions":["https://a.com/*"]"#),
            false,
        );
        assert!(!st.can_access_str("https://a.com/", None));
        assert_eq!(*st.site_access(), SiteAccess::OnClick);
    }

    #[test]
    fn non_web_and_file_urls() {
        let mut st = state(r#""host_permissions":["<all_urls>"]"#);
        assert!(st.can_access_str("https://a.com/", None));
        assert!(!st.can_access_str("about:blank", None));
        assert!(!st.can_access_str("chrome://settings/", None));
        assert!(!st.can_access_str("garbage", None));
        assert!(!st.can_access_str("file:///a.html", None));
        st.set_file_access(true);
        assert!(st.can_access_str("file:///a.html", None));
    }

    // ---- activeTab ------------------------------------------------------------------------------------

    #[test]
    fn active_tab_grants() {
        let mut st = state(r#""permissions":["activeTab"]"#);
        assert!(!st.can_access_str("https://a.com/", Some(5)));
        st.grant_active_tab(5, "https://a.com/page").unwrap();
        assert!(st.can_access_str("https://a.com/other", Some(5)));
        assert!(!st.can_access_str("https://a.com/other", Some(6)));
        assert!(!st.can_access_str("https://a.com/other", None));
        assert!(!st.can_access_str("https://b.com/", Some(5)));
        // Same-origin navigation keeps it; cross-origin drops it.
        st.on_navigation(5, "https://a.com/next");
        assert!(st.has_active_tab_grant(5));
        st.on_navigation(5, "https://b.com/");
        assert!(!st.has_active_tab_grant(5));
        assert!(!st.can_access_str("https://a.com/", Some(5)));
        st.grant_active_tab(7, "https://a.com/").unwrap();
        st.on_tab_closed(7);
        assert!(!st.has_active_tab_grant(7));
        // Different scheme is a different origin.
        st.grant_active_tab(8, "https://a.com/").unwrap();
        st.on_navigation(8, "http://a.com/");
        assert!(!st.has_active_tab_grant(8));
    }

    #[test]
    fn active_tab_requires_the_permission_and_a_web_url() {
        let mut none = state(r#""permissions":["storage"]"#);
        assert_eq!(
            none.grant_active_tab(1, "https://a.com/"),
            Err(PermissionError::NoActiveTab)
        );
        let mut st = state(r#""permissions":["activeTab"]"#);
        assert!(st.grant_active_tab(1, "about:blank").is_err());
        assert!(st.grant_active_tab(1, "nonsense").is_err());
    }

    // ---- persistence -------------------------------------------------------------------------------------

    #[test]
    fn save_and_restore() {
        let extra = r#""host_permissions":["https://*.a.com/*"],"optional_permissions":["bookmarks"],"optional_host_permissions":["https://b.com/*"]"#;
        let mut st = state(extra);
        let want = set(&["bookmarks"], &["https://b.com/*"]);
        if let RequestOutcome::NeedsPrompt(p) = st.begin_request("x", &want, true).unwrap() {
            st.complete_request(&p, true);
        }
        st.set_site_access(SiteAccess::OnSpecificSites(
            MatchPatternSet::parse_all(&["https://x.a.com/*"]).unwrap(),
        ))
        .unwrap();
        st.set_file_access(true);
        st.set_allowed_in_private(true);
        let saved = st.to_json().to_json_string();

        let mut fresh = state(extra);
        fresh.restore(&saved).unwrap();
        assert!(fresh.has_api("bookmarks"));
        assert!(fresh.can_access_str("https://b.com/", None));
        assert!(fresh.can_access_str("https://x.a.com/", None));
        assert!(!fresh.can_access_str("https://y.a.com/", None));
        assert!(fresh.file_access() && fresh.allowed_in_private());
    }

    #[test]
    fn restore_rejects_tampered_state_and_changes_nothing() {
        let extra =
            r#""host_permissions":["https://a.com/*"],"optional_permissions":["bookmarks"]"#;
        let mut st = state(extra);
        for bad in [
            r#"{"granted":{"permissions":["history"],"origins":[]},"site_access":"all_sites"}"#,
            r#"{"granted":{"permissions":[],"origins":["https://evil.com/*"]},"site_access":"all_sites"}"#,
            r#"{"granted":{"permissions":["activeTab"],"origins":[]},"site_access":"all_sites"}"#,
            r#"{"granted":{"permissions":[],"origins":[]},"site_access":"specific_sites","sites":["https://evil.com/*"]}"#,
            r#"{"granted":{"permissions":[],"origins":[]},"site_access":"always"}"#,
            r#"{"granted":{"permissions":[],"origins":[]}}"#,
            r#"{"site_access":"all_sites"}"#,
            r#"not json"#,
            r#"{"granted":{"permissions":[],"origins":[]},"site_access":"specific_sites","sites":[1]}"#,
        ] {
            assert!(st.restore(bad).is_err(), "{bad}");
        }
        assert_eq!(*st.site_access(), SiteAccess::OnAllSites);
        assert!(!st.has_api("bookmarks"));
        assert!(!st.file_access());
    }

    #[test]
    fn active_tab_grants_are_not_persisted() {
        let mut st = state(r#""permissions":["activeTab"]"#);
        st.grant_active_tab(1, "https://a.com/").unwrap();
        let saved = st.to_json().to_json_string();
        let mut fresh = state(r#""permissions":["activeTab"]"#);
        fresh.restore(&saved).unwrap();
        assert!(!fresh.has_active_tab_grant(1));
    }
}
