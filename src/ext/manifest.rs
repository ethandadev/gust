//! `manifest.json` parsing and validation for Chrome MV3 and Firefox MV2/MV3,
//! plus `_locales` message catalogs (`__MSG_name__` and `i18n.getMessage`).
//!
//! The parser is strict about structure and bounded in size: unknown shapes
//! produce an error that names the offending field (`content_scripts[2].matches[0]`),
//! while merely unsupported or unknown keys become warnings so that real-world
//! manifests still load.

use std::collections::BTreeMap;
use std::fmt;

use super::json::{self, Json, Limits};
use super::match_patterns::{parse_url, Glob, MatchPattern, MatchPatternSet, UrlParts};

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

pub const MAX_NAME_CHARS: usize = 200;
/// Chrome Web Store limit; longer names only produce a warning.
pub const SOFT_NAME_CHARS: usize = 75;
pub const MAX_DESCRIPTION_CHARS: usize = 1024;
pub const SOFT_DESCRIPTION_CHARS: usize = 132;
pub const MAX_PERMISSIONS: usize = 512;
pub const MAX_PERMISSION_CHARS: usize = 2048;
pub const MAX_CONTENT_SCRIPTS: usize = 256;
pub const MAX_PATTERNS_PER_LIST: usize = 512;
pub const MAX_FILES_PER_SCRIPT: usize = 128;
pub const MAX_GLOBS_PER_LIST: usize = 128;
pub const MAX_COMMANDS: usize = 128;
pub const MAX_WAR_ENTRIES: usize = 512;
pub const MAX_RESOURCES_PER_WAR: usize = 1024;
pub const MAX_ICONS: usize = 16;
pub const MAX_PATH_CHARS: usize = 512;
pub const MAX_RULE_RESOURCES: usize = 100;
pub const MAX_WARNINGS: usize = 64;
pub const MAX_LOCALES: usize = 256;
pub const MAX_MESSAGES_PER_LOCALE: usize = 20_000;
pub const MAX_MESSAGE_CHARS: usize = 64 * 1024;
pub const MAX_SUBSTITUTIONS: usize = 9;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError {
    /// JSON path of the offending field, empty for whole-document errors.
    pub field: String,
    pub message: String,
}

impl ManifestError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        ManifestError {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "manifest.json: {}", self.message)
        } else {
            write!(f, "manifest.json: {}: {}", self.field, self.message)
        }
    }
}

impl std::error::Error for ManifestError {}

type Result<T> = std::result::Result<T, ManifestError>;

fn fail<T>(field: impl Into<String>, message: impl Into<String>) -> Result<T> {
    Err(ManifestError::new(field, message))
}

// ---------------------------------------------------------------------------
// Manifest model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Chrome,
    Firefox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RunAt {
    DocumentStart,
    DocumentEnd,
    #[default]
    DocumentIdle,
}

impl RunAt {
    pub fn parse(text: &str) -> Option<RunAt> {
        match text {
            "document_start" => Some(RunAt::DocumentStart),
            "document_end" => Some(RunAt::DocumentEnd),
            "document_idle" => Some(RunAt::DocumentIdle),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            RunAt::DocumentStart => "document_start",
            RunAt::DocumentEnd => "document_end",
            RunAt::DocumentIdle => "document_idle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum World {
    #[default]
    Isolated,
    Main,
}

impl World {
    pub fn parse(text: &str) -> Option<World> {
        match text {
            "ISOLATED" => Some(World::Isolated),
            "MAIN" => Some(World::Main),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentScript {
    pub matches: Vec<MatchPattern>,
    pub exclude_matches: Vec<MatchPattern>,
    pub include_globs: Vec<String>,
    pub exclude_globs: Vec<String>,
    pub js: Vec<String>,
    pub css: Vec<String>,
    pub run_at: RunAt,
    pub all_frames: bool,
    pub match_about_blank: bool,
    pub match_origin_as_fallback: bool,
    pub world: World,
    /// Set for scripts registered through `scripting.registerContentScripts`.
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    /// MV3 Chrome service worker entry.
    pub service_worker: Option<String>,
    /// MV2 background scripts and Firefox MV3 event-page scripts.
    pub scripts: Vec<String>,
    /// MV2 background page.
    pub page: Option<String>,
    pub module: bool,
    pub persistent: bool,
}

impl Background {
    /// What a runtime without service workers should run: scripts, then page, then the worker file.
    pub fn preferred_entry(&self) -> BackgroundEntry<'_> {
        if !self.scripts.is_empty() {
            BackgroundEntry::Scripts(&self.scripts)
        } else if let Some(page) = &self.page {
            BackgroundEntry::Page(page)
        } else if let Some(worker) = &self.service_worker {
            BackgroundEntry::ServiceWorker(worker)
        } else {
            BackgroundEntry::Scripts(&[])
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundEntry<'a> {
    Scripts(&'a [String]),
    Page(&'a str),
    ServiceWorker(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Action,
    BrowserAction,
    PageAction,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub kind: ActionKind,
    pub default_title: Option<String>,
    pub default_popup: Option<String>,
    /// Size to path; a single unsized icon is stored under key 0.
    pub default_icon: BTreeMap<u32, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: Option<String>,
    /// Platform (`default`, `mac`, `windows`, `linux`, `chromeos`, `android`, `ios`) to shortcut.
    pub suggested_key: BTreeMap<String, String>,
    pub global: bool,
}

impl Command {
    pub fn is_action_command(&self) -> bool {
        matches!(
            self.name.as_str(),
            "_execute_action"
                | "_execute_browser_action"
                | "_execute_page_action"
                | "_execute_sidebar_action"
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebAccessibleResource {
    /// Normalised extension-relative globs (`*` only).
    pub resources: Vec<String>,
    pub matches: Vec<MatchPattern>,
    /// Extension ids allowed to load the resources; `*` allows any.
    pub extension_ids: Vec<String>,
    pub use_dynamic_url: bool,
    /// MV2: every web page may load the resources.
    pub any_page: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requester {
    Page(UrlParts),
    Extension(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserSpecificSettings {
    pub gecko_id: Option<String>,
    pub strict_min_version: Option<String>,
    pub strict_max_version: Option<String>,
    pub update_url: Option<String>,
    /// Came from the legacy `applications` key.
    pub legacy_key: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OptionsUi {
    pub page: String,
    pub open_in_tab: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentSecurityPolicy {
    pub extension_pages: Option<String>,
    pub sandbox: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleResource {
    pub id: String,
    pub enabled: bool,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternallyConnectable {
    /// Allowed extension ids; `*` allows every extension.
    pub ids: Vec<String>,
    pub matches: MatchPatternSet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IncognitoMode {
    #[default]
    Spanning,
    Split,
    NotAllowed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub manifest_version: u8,
    pub flavor: Flavor,
    pub name: String,
    pub short_name: Option<String>,
    pub version: String,
    pub version_name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub homepage_url: Option<String>,
    pub default_locale: Option<String>,
    /// API permissions only; host patterns are split into `host_permissions`.
    pub permissions: Vec<String>,
    pub optional_permissions: Vec<String>,
    pub host_permissions: Vec<MatchPattern>,
    pub optional_host_permissions: Vec<MatchPattern>,
    pub content_scripts: Vec<ContentScript>,
    pub background: Option<Background>,
    /// `action` (MV3) or `browser_action` (MV2).
    pub action: Option<Action>,
    pub page_action: Option<Action>,
    pub commands: Vec<Command>,
    pub web_accessible_resources: Vec<WebAccessibleResource>,
    pub browser_specific_settings: Option<BrowserSpecificSettings>,
    pub icons: BTreeMap<u32, String>,
    pub options_ui: Option<OptionsUi>,
    pub content_security_policy: ContentSecurityPolicy,
    pub declarative_net_request_rulesets: Vec<RuleResource>,
    pub externally_connectable: Option<ExternallyConnectable>,
    pub incognito: IncognitoMode,
    pub minimum_browser_version: Option<String>,
    pub key: Option<String>,
    /// Top-level keys that are valid in some browser but that Gust does not implement.
    pub unsupported_keys: Vec<String>,
    /// Top-level keys that no supported browser documents.
    pub unknown_keys: Vec<String>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Validate an extension-relative path and return its canonical form
/// (no leading slash, no `.` segments). Rejects traversal, absolute and URL forms.
pub fn normalize_ext_path(path: &str) -> std::result::Result<String, String> {
    if path.is_empty() {
        return Err("path is empty".into());
    }
    if path.len() > MAX_PATH_CHARS {
        return Err(format!("path is longer than {MAX_PATH_CHARS} bytes"));
    }
    if path
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == ':')
    {
        return Err("path contains a control character, backslash or colon".into());
    }
    let trimmed = match path.strip_prefix('/') {
        Some(rest) if rest.starts_with('/') => {
            return Err("path must not start with \"//\"".into());
        }
        Some(rest) => rest,
        None => path,
    };
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        match part {
            "" => return Err("path contains an empty segment".into()),
            "." => continue,
            ".." => return Err("path escapes the extension directory (\"..\")".into()),
            p => {
                let lower = p.to_ascii_lowercase();
                if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
                    return Err("path contains an encoded dot or separator".into());
                }
                parts.push(p);
            }
        }
    }
    if parts.is_empty() {
        return Err("path is empty".into());
    }
    Ok(parts.join("/"))
}

// ---------------------------------------------------------------------------
// Version strings
// ---------------------------------------------------------------------------

/// Chrome: one to four dot-separated integers in 0..=65535 without leading zeros.
pub fn is_chrome_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (1..=4).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 5
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
                && p.parse::<u32>().is_ok_and(|n| n <= 65535)
        })
}

/// Firefox accepts the looser "toolkit" format (`1.0beta2`, `2.0pre`).
pub fn is_toolkit_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 100
        && version
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_' | '*'))
}

fn is_gecko_id(id: &str) -> bool {
    if id.len() > 255 || id.is_empty() {
        return false;
    }
    if let Some(inner) = id.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let groups: Vec<&str> = inner.split('-').collect();
        return groups.len() == 5
            && groups
                .iter()
                .zip([8usize, 4, 4, 4, 12])
                .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    match id.split_once('@') {
        Some((local, domain)) => {
            let ok = |s: &str| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            };
            ok(local) && !domain.is_empty() && ok(domain)
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// Keyboard shortcuts
// ---------------------------------------------------------------------------

const SHORTCUT_PLATFORMS: [&str; 7] = [
    "default", "mac", "windows", "linux", "chromeos", "android", "ios",
];
const MEDIA_KEYS: [&str; 4] = [
    "MediaNextTrack",
    "MediaPlayPause",
    "MediaPrevTrack",
    "MediaStop",
];
const NAMED_KEYS: [&str; 14] = [
    "Comma", "Period", "Home", "End", "PageUp", "PageDown", "Space", "Insert", "Delete", "Up",
    "Down", "Left", "Right", "Esc",
];

/// Validate a `suggested_key` string such as `Ctrl+Shift+Y`.
pub fn validate_shortcut(shortcut: &str) -> std::result::Result<(), String> {
    let mut modifiers: Vec<&str> = Vec::new();
    let mut key: Option<&str> = None;
    for token in shortcut.split('+') {
        let token = token.trim();
        match token {
            "Ctrl" | "Alt" | "Shift" | "Command" | "MacCtrl" | "Search" => {
                if modifiers.contains(&token) {
                    return Err(format!("duplicate modifier \"{token}\""));
                }
                modifiers.push(token);
            }
            "" => return Err("empty key in shortcut".into()),
            other => {
                let valid = (other.len() == 1
                    && other
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
                    || is_function_key(other)
                    || NAMED_KEYS.contains(&other)
                    || MEDIA_KEYS.contains(&other);
                if !valid {
                    return Err(format!("unknown key \"{other}\""));
                }
                if key.replace(other).is_some() {
                    return Err("more than one non-modifier key".into());
                }
            }
        }
    }
    let Some(key) = key else {
        return Err("shortcut has no key".into());
    };
    let primary = modifiers
        .iter()
        .any(|m| matches!(*m, "Ctrl" | "Alt" | "Command" | "MacCtrl"));
    if !primary && !MEDIA_KEYS.contains(&key) && !is_function_key(key) {
        return Err("shortcut needs Ctrl, Alt or Command (or be a function or media key)".into());
    }
    Ok(())
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=12).contains(&n))
        && !key.contains('+')
        && key.len() <= 3
}

// ---------------------------------------------------------------------------
// i18n
// ---------------------------------------------------------------------------

/// Supplies `_locales/<locale>/messages.json` text to the parser. The caller owns
/// all file access; this module never touches the filesystem.
pub trait LocaleProvider {
    fn locales(&self) -> Vec<String>;
    fn read_messages(&self, locale: &str) -> Option<String>;
}

pub struct NoLocales;

impl LocaleProvider for NoLocales {
    fn locales(&self) -> Vec<String> {
        Vec::new()
    }
    fn read_messages(&self, _: &str) -> Option<String> {
        None
    }
}

/// In-memory provider keyed by locale directory name; used by tests and by unpackers.
#[derive(Default)]
pub struct MemoryLocales(pub BTreeMap<String, String>);

impl LocaleProvider for MemoryLocales {
    fn locales(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read_messages(&self, locale: &str) -> Option<String> {
        self.0.get(locale).cloned()
    }
}

pub fn is_valid_locale_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn locale_key(name: &str) -> String {
    name.replace('-', "_").to_ascii_lowercase()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    /// Lower-cased placeholder name to content.
    pub placeholders: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageCatalog {
    messages: BTreeMap<String, Message>,
}

fn is_message_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'@')
}

impl MessageCatalog {
    pub fn parse(text: &str) -> std::result::Result<MessageCatalog, String> {
        let root = json::parse(text, Limits::LOCALE).map_err(|e| format!("invalid JSON: {e}"))?;
        let object = root.as_object().ok_or("messages.json must be an object")?;
        if object.len() > MAX_MESSAGES_PER_LOCALE {
            return Err(format!("more than {MAX_MESSAGES_PER_LOCALE} messages"));
        }
        let mut messages = BTreeMap::new();
        for (key, entry) in object {
            if !is_message_key(key) {
                return Err(format!(
                    "invalid message name \"{key}\" (use letters, digits, _ and @)"
                ));
            }
            let entry_obj = entry
                .as_object()
                .ok_or_else(|| format!("{key}: must be an object"))?;
            let text = entry_obj
                .get("message")
                .and_then(Json::as_str)
                .ok_or_else(|| format!("{key}: missing string \"message\""))?;
            if text.chars().count() > MAX_MESSAGE_CHARS {
                return Err(format!("{key}: message is too long"));
            }
            let mut placeholders = BTreeMap::new();
            if let Some(ph) = entry_obj.get("placeholders") {
                let ph = ph
                    .as_object()
                    .ok_or_else(|| format!("{key}: placeholders must be an object"))?;
                for (name, def) in ph {
                    let content = def.get("content").and_then(Json::as_str).ok_or_else(|| {
                        format!("{key}: placeholder \"{name}\" needs a string \"content\"")
                    })?;
                    placeholders.insert(name.to_ascii_lowercase(), content.to_string());
                }
            }
            messages.insert(
                key.to_ascii_lowercase(),
                Message {
                    text: text.to_string(),
                    placeholders,
                },
            );
        }
        Ok(MessageCatalog { messages })
    }

    pub fn get(&self, name: &str) -> Option<&Message> {
        self.messages.get(&name.to_ascii_lowercase())
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }
}

/// A locale fallback chain: most specific first, default locale last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct I18n {
    chain: Vec<MessageCatalog>,
    pub ui_locale: String,
    pub extension_id: String,
}

impl I18n {
    pub fn new(chain: Vec<MessageCatalog>, ui_locale: &str, extension_id: &str) -> I18n {
        I18n {
            chain,
            ui_locale: ui_locale.to_string(),
            extension_id: extension_id.to_string(),
        }
    }

    /// Build the chain `ui_locale`, its base language, then `default_locale`.
    pub fn load(
        provider: &dyn LocaleProvider,
        default_locale: &str,
        ui_locale: &str,
        extension_id: &str,
    ) -> std::result::Result<I18n, String> {
        let available = provider.locales();
        if available.len() > MAX_LOCALES {
            return Err(format!("more than {MAX_LOCALES} locales"));
        }
        for name in &available {
            if !is_valid_locale_name(name) {
                return Err(format!("invalid locale directory name \"{name}\""));
            }
        }
        let find = |wanted: &str| {
            available
                .iter()
                .find(|a| locale_key(a) == locale_key(wanted))
                .cloned()
        };
        let mut order = Vec::new();
        let ui = locale_key(ui_locale);
        if let Some(found) = find(&ui) {
            order.push(found);
        }
        if let Some((language, _)) = ui.split_once('_') {
            if let Some(found) = find(language) {
                if !order.contains(&found) {
                    order.push(found);
                }
            }
        }
        let default = find(default_locale)
            .ok_or_else(|| format!("default_locale \"{default_locale}\" has no _locales/{default_locale}/messages.json"))?;
        if !order.contains(&default) {
            order.push(default);
        }
        let mut chain = Vec::new();
        for locale in order {
            let text = provider
                .read_messages(&locale)
                .ok_or_else(|| format!("_locales/{locale}/messages.json is missing"))?;
            chain.push(
                MessageCatalog::parse(&text)
                    .map_err(|e| format!("_locales/{locale}/messages.json: {e}"))?,
            );
        }
        Ok(I18n {
            chain,
            ui_locale: ui_locale.to_string(),
            extension_id: extension_id.to_string(),
        })
    }

    fn lookup(&self, name: &str) -> Option<&Message> {
        self.chain.iter().find_map(|catalog| catalog.get(name))
    }

    fn is_rtl(&self) -> bool {
        let language = locale_key(&self.ui_locale);
        let language = language.split('_').next().unwrap_or("");
        matches!(
            language,
            "ar" | "he" | "fa" | "ur" | "iw" | "ps" | "sd" | "yi" | "dv"
        )
    }

    /// `chrome.i18n.getMessage`. Returns an empty string for unknown names, as browsers do.
    pub fn get_message(&self, name: &str, substitutions: &[String]) -> String {
        if substitutions.len() > MAX_SUBSTITUTIONS {
            return String::new();
        }
        let rtl = self.is_rtl();
        match name.to_ascii_lowercase().as_str() {
            "@@extension_id" => return self.extension_id.clone(),
            "@@ui_locale" => return self.ui_locale.clone(),
            "@@bidi_dir" => return if rtl { "rtl" } else { "ltr" }.into(),
            "@@bidi_reversed_dir" => return if rtl { "ltr" } else { "rtl" }.into(),
            "@@bidi_start_edge" => return if rtl { "right" } else { "left" }.into(),
            "@@bidi_end_edge" => return if rtl { "left" } else { "right" }.into(),
            _ => {}
        }
        let Some(message) = self.lookup(name) else {
            return String::new();
        };
        expand_message(message, substitutions)
    }

    /// Replace every `__MSG_name__` in a manifest string. Unknown names are errors.
    pub fn resolve_manifest_string(&self, text: &str) -> std::result::Result<String, String> {
        replace_msg_tokens(text, |key| {
            self.lookup(key)
                .map(|m| expand_message(m, &[]))
                .ok_or_else(|| format!("__MSG_{key}__ is not defined in messages.json"))
        })
    }
}

fn expand_message(message: &Message, substitutions: &[String]) -> String {
    // 1. `$name$` placeholders become their content (which may mention `$1`).
    let mut stage = String::new();
    let mut rest = message.text.as_str();
    while let Some(start) = rest.find('$') {
        stage.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            stage.push_str("$$");
            rest = stripped;
            continue;
        }
        match after.find('$') {
            Some(end)
                if end > 0
                    && after[..end]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'@')
                    && !after[..end].bytes().all(|b| b.is_ascii_digit()) =>
            {
                if let Some(content) = message.placeholders.get(&after[..end].to_ascii_lowercase())
                {
                    stage.push_str(content);
                }
                rest = &after[end + 1..];
            }
            _ => {
                stage.push('$');
                rest = after;
            }
        }
    }
    stage.push_str(rest);

    // 2. `$1`..`$9` take substitutions, `$$` is a literal dollar.
    let mut out = String::new();
    let mut chars = stage.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some(d @ '1'..='9') => {
                chars.next();
                let idx = d as usize - '1' as usize;
                if let Some(sub) = substitutions.get(idx) {
                    out.push_str(sub);
                }
            }
            _ => out.push('$'),
        }
    }
    out
}

fn replace_msg_tokens(
    text: &str,
    mut resolve: impl FnMut(&str) -> std::result::Result<String, String>,
) -> std::result::Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("__MSG_") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let run_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let run = &after[..run_len];
        match run.rfind("__") {
            Some(idx) if idx >= 1 => {
                out.push_str(&resolve(&run[..idx])?);
                rest = &after[idx + 2..];
            }
            _ => {
                out.push_str("__MSG_");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

type Obj = BTreeMap<String, Json>;

fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_string()
    } else {
        format!("{parent}.{key}")
    }
}

fn expect_object<'a>(value: &'a Json, path: &str) -> Result<&'a Obj> {
    value.as_object().ok_or_else(|| {
        ManifestError::new(
            path,
            format!("expected an object, found {}", value.type_name()),
        )
    })
}

fn expect_array<'a>(value: &'a Json, path: &str, max: usize) -> Result<&'a Vec<Json>> {
    let array = value.as_array().ok_or_else(|| {
        ManifestError::new(
            path,
            format!("expected an array, found {}", value.type_name()),
        )
    })?;
    if array.len() > max {
        return fail(path, format!("has {} entries, limit is {max}", array.len()));
    }
    Ok(array)
}

fn expect_str<'a>(value: &'a Json, path: &str, max_chars: usize) -> Result<&'a str> {
    let text = value.as_str().ok_or_else(|| {
        ManifestError::new(
            path,
            format!("expected a string, found {}", value.type_name()),
        )
    })?;
    if text.chars().count() > max_chars {
        return fail(path, format!("longer than {max_chars} characters"));
    }
    Ok(text)
}

fn opt_str<'a>(obj: &'a Obj, key: &str, parent: &str, max_chars: usize) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => expect_str(v, &join(parent, key), max_chars).map(Some),
    }
}

fn opt_bool(obj: &Obj, key: &str, parent: &str) -> Result<Option<bool>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(v) => fail(
            join(parent, key),
            format!("expected a boolean, found {}", v.type_name()),
        ),
    }
}

fn string_list(
    value: &Json,
    path: &str,
    max_items: usize,
    max_chars: usize,
) -> Result<Vec<String>> {
    let array = expect_array(value, path, max_items)?;
    let mut out = Vec::with_capacity(array.len());
    for (i, item) in array.iter().enumerate() {
        out.push(expect_str(item, &format!("{path}[{i}]"), max_chars)?.to_string());
    }
    Ok(out)
}

fn path_field(value: &Json, path: &str) -> Result<String> {
    let text = expect_str(value, path, MAX_PATH_CHARS)?;
    normalize_ext_path(text).map_err(|m| ManifestError::new(path, m))
}

fn pattern_list(value: &Json, path: &str) -> Result<Vec<MatchPattern>> {
    let strings = string_list(value, path, MAX_PATTERNS_PER_LIST, 2048)?;
    strings
        .iter()
        .enumerate()
        .map(|(i, s)| {
            MatchPattern::parse(s)
                .map_err(|e| ManifestError::new(format!("{path}[{i}]"), format!("\"{s}\": {e}")))
        })
        .collect()
}

fn is_host_permission(entry: &str) -> bool {
    entry == "<all_urls>" || entry.contains("://")
}

struct Parser<'a> {
    mv: u8,
    flavor: Flavor,
    i18n: Option<I18n>,
    warnings: Vec<String>,
    root: &'a Obj,
}

impl<'a> Parser<'a> {
    fn warn(&mut self, message: impl Into<String>) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(message.into());
        } else if self.warnings.len() == MAX_WARNINGS {
            self.warnings.push("further warnings omitted".into());
        }
    }

    /// Resolve `__MSG_x__` in a manifest string.
    fn localize(&self, path: &str, text: &str) -> Result<String> {
        if !text.contains("__MSG_") {
            return Ok(text.to_string());
        }
        match &self.i18n {
            Some(i18n) => i18n
                .resolve_manifest_string(text)
                .map_err(|m| ManifestError::new(path, m)),
            None => fail(
                path,
                "uses __MSG_ but the extension has no default_locale and _locales",
            ),
        }
    }

    fn localized(&self, obj: &Obj, key: &str, parent: &str, max: usize) -> Result<Option<String>> {
        let path = join(parent, key);
        match opt_str(obj, key, parent, MAX_MESSAGE_CHARS)? {
            None => Ok(None),
            Some(raw) => {
                let text = self.localize(&path, raw)?;
                if text.chars().count() > max {
                    return fail(path, format!("longer than {max} characters"));
                }
                Ok(Some(text))
            }
        }
    }

    fn permission_lists(&mut self) -> Result<PermissionLists> {
        let mut lists = PermissionLists::default();
        for (key, optional) in [("permissions", false), ("optional_permissions", true)] {
            let Some(value) = self.root.get(key) else {
                continue;
            };
            let entries = string_list(value, key, MAX_PERMISSIONS, MAX_PERMISSION_CHARS)?;
            for (i, entry) in entries.into_iter().enumerate() {
                if entry.is_empty() {
                    return fail(format!("{key}[{i}]"), "empty permission");
                }
                if is_host_permission(&entry) {
                    let pattern = MatchPattern::parse(&entry).map_err(|e| {
                        ManifestError::new(format!("{key}[{i}]"), format!("\"{entry}\": {e}"))
                    })?;
                    if self.mv >= 3 && self.flavor == Flavor::Chrome {
                        self.warn(format!("{key}[{i}]: host pattern \"{entry}\" belongs in host_permissions in MV3"));
                    }
                    if optional {
                        lists.optional_hosts.push(pattern);
                    } else {
                        lists.hosts.push(pattern);
                    }
                } else if optional {
                    push_unique(&mut lists.optional_api, entry);
                } else {
                    push_unique(&mut lists.api, entry);
                }
            }
        }
        for (key, optional) in [
            ("host_permissions", false),
            ("optional_host_permissions", true),
        ] {
            let Some(value) = self.root.get(key) else {
                continue;
            };
            if self.mv < 3 && self.flavor == Flavor::Chrome {
                self.warn(format!("{key} is only valid in manifest_version 3"));
            }
            let target = if optional {
                &mut lists.optional_hosts
            } else {
                &mut lists.hosts
            };
            for pattern in pattern_list(value, key)? {
                if !target.contains(&pattern) {
                    target.push(pattern);
                }
            }
        }
        Ok(lists)
    }

    fn content_scripts(&mut self) -> Result<Vec<ContentScript>> {
        let Some(value) = self.root.get("content_scripts") else {
            return Ok(vec![]);
        };
        let array = expect_array(value, "content_scripts", MAX_CONTENT_SCRIPTS)?;
        let mut out = Vec::new();
        for (i, entry) in array.iter().enumerate() {
            let path = format!("content_scripts[{i}]");
            let obj = expect_object(entry, &path)?;
            out.push(parse_content_script(obj, &path, self.flavor)?);
        }
        Ok(out)
    }

    fn background(&mut self) -> Result<Option<Background>> {
        let Some(value) = self.root.get("background") else {
            return Ok(None);
        };
        let obj = expect_object(value, "background")?;
        let service_worker = match obj.get("service_worker") {
            Some(v) => Some(path_field(v, "background.service_worker")?),
            None => None,
        };
        let scripts =
            match obj.get("scripts") {
                Some(v) => {
                    let list = string_list(
                        v,
                        "background.scripts",
                        MAX_FILES_PER_SCRIPT,
                        MAX_PATH_CHARS,
                    )?;
                    let mut normalized = Vec::new();
                    for (i, s) in list.iter().enumerate() {
                        normalized.push(normalize_ext_path(s).map_err(|m| {
                            ManifestError::new(format!("background.scripts[{i}]"), m)
                        })?);
                    }
                    normalized
                }
                None => vec![],
            };
        let page = match obj.get("page") {
            Some(v) => Some(path_field(v, "background.page")?),
            None => None,
        };
        if obj.contains_key("scripts") && scripts.is_empty() {
            return fail("background.scripts", "must not be empty");
        }
        if service_worker.is_none() && scripts.is_empty() && page.is_none() {
            return fail(
                "background",
                "must specify \"service_worker\", \"scripts\" or \"page\"",
            );
        }
        if !scripts.is_empty() && page.is_some() {
            return fail("background", "\"scripts\" and \"page\" cannot both be set");
        }
        if self.mv >= 3 && page.is_some() {
            return fail(
                "background.page",
                "background pages are not available in manifest_version 3",
            );
        }
        if self.mv < 3 && service_worker.is_some() {
            if scripts.is_empty() && page.is_none() {
                return fail(
                    "background.service_worker",
                    "service workers require manifest_version 3",
                );
            }
            self.warn("background.service_worker is ignored in manifest_version 2");
        }
        let module = match opt_str(obj, "type", "background", 32)? {
            None | Some("classic") => false,
            Some("module") => true,
            Some(other) => {
                return fail(
                    "background.type",
                    format!("expected \"classic\" or \"module\", found \"{other}\""),
                )
            }
        };
        let persistent = opt_bool(obj, "persistent", "background")?;
        if self.mv >= 3 && persistent == Some(true) {
            if self.flavor == Flavor::Chrome {
                return fail(
                    "background.persistent",
                    "persistent background pages are not allowed in manifest_version 3",
                );
            }
            self.warn("background.persistent is ignored in manifest_version 3");
        }
        Ok(Some(Background {
            service_worker,
            scripts,
            page,
            module,
            persistent: if self.mv >= 3 {
                false
            } else {
                persistent.unwrap_or(true)
            },
        }))
    }

    fn action(&mut self, key: &str, kind: ActionKind) -> Result<Option<Action>> {
        let Some(value) = self.root.get(key) else {
            return Ok(None);
        };
        let allowed = match kind {
            ActionKind::Action => self.mv >= 3,
            ActionKind::BrowserAction => self.mv < 3 || self.flavor == Flavor::Firefox,
            ActionKind::PageAction => self.mv < 3 || self.flavor == Flavor::Firefox,
        };
        if !allowed {
            self.warn(format!(
                "{key} is not valid in manifest_version {} and is ignored",
                self.mv
            ));
            return Ok(None);
        }
        let obj = expect_object(value, key)?;
        let default_title = self.localized(obj, "default_title", key, MAX_NAME_CHARS)?;
        let default_popup = match obj.get("default_popup") {
            Some(Json::Null) | None => None,
            Some(Json::Str(s)) if s.is_empty() => None, // empty string means "no popup"
            Some(v) => Some(path_field(v, &join(key, "default_popup"))?),
        };
        let mut default_icon = BTreeMap::new();
        match obj.get("default_icon") {
            None | Some(Json::Null) => {}
            Some(Json::Str(_)) => {
                default_icon.insert(
                    0,
                    path_field(&obj["default_icon"], &join(key, "default_icon"))?,
                );
            }
            Some(v) => default_icon = parse_icon_map(v, &join(key, "default_icon"))?,
        }
        Ok(Some(Action {
            kind,
            default_title,
            default_popup,
            default_icon,
        }))
    }

    fn commands(&mut self) -> Result<Vec<Command>> {
        let Some(value) = self.root.get("commands") else {
            return Ok(vec![]);
        };
        let obj = expect_object(value, "commands")?;
        if obj.len() > MAX_COMMANDS {
            return fail(
                "commands",
                format!("has {} entries, limit is {MAX_COMMANDS}", obj.len()),
            );
        }
        let mut out = Vec::new();
        let mut suggested = 0;
        for (name, entry) in obj {
            let path = format!("commands.{name}");
            if name.is_empty() || name.len() > 128 {
                return fail("commands", "command names must be 1 to 128 characters");
            }
            let entry = expect_object(entry, &path)?;
            let description = self.localized(entry, "description", &path, 1024)?;
            let global = opt_bool(entry, "global", &path)?.unwrap_or(false);
            let mut suggested_key = BTreeMap::new();
            match entry.get("suggested_key") {
                None | Some(Json::Null) => {}
                Some(Json::Str(s)) => {
                    validate_shortcut(s)
                        .map_err(|m| ManifestError::new(join(&path, "suggested_key"), m))?;
                    suggested_key.insert("default".to_string(), s.clone());
                }
                Some(Json::Obj(map)) => {
                    for (platform, shortcut) in map {
                        let p = format!("{path}.suggested_key.{platform}");
                        if !SHORTCUT_PLATFORMS.contains(&platform.as_str()) {
                            return fail(p, "unknown platform (expected default, mac, windows, linux, chromeos, android or ios)");
                        }
                        let s = expect_str(shortcut, &p, 64)?;
                        validate_shortcut(s).map_err(|m| ManifestError::new(p.clone(), m))?;
                        suggested_key.insert(platform.clone(), s.to_string());
                    }
                }
                Some(v) => {
                    return fail(
                        join(&path, "suggested_key"),
                        format!("expected a string or an object, found {}", v.type_name()),
                    )
                }
            }
            let command = Command {
                name: name.clone(),
                description,
                suggested_key,
                global,
            };
            if !command.suggested_key.is_empty() && !command.is_action_command() {
                suggested += 1;
            }
            out.push(command);
        }
        if suggested > 4 && self.flavor == Flavor::Chrome {
            self.warn("Chrome honours at most four suggested command shortcuts");
        }
        Ok(out)
    }

    fn web_accessible_resources(&mut self) -> Result<Vec<WebAccessibleResource>> {
        let Some(value) = self.root.get("web_accessible_resources") else {
            return Ok(vec![]);
        };
        let array = expect_array(value, "web_accessible_resources", MAX_WAR_ENTRIES)?;
        let mut out = Vec::new();
        if self.mv < 3 {
            let mut resources = Vec::new();
            for (i, item) in array.iter().enumerate() {
                let path = format!("web_accessible_resources[{i}]");
                match item {
                    Json::Str(_) => resources.push(path_field(item, &path)?),
                    other => {
                        return fail(
                            path,
                            format!(
                                "manifest_version 2 expects strings, found {}",
                                other.type_name()
                            ),
                        )
                    }
                }
            }
            if !resources.is_empty() {
                out.push(WebAccessibleResource {
                    resources,
                    matches: vec![],
                    extension_ids: vec![],
                    use_dynamic_url: false,
                    any_page: true,
                });
            }
            return Ok(out);
        }
        for (i, item) in array.iter().enumerate() {
            let path = format!("web_accessible_resources[{i}]");
            let obj = match item {
                Json::Obj(o) => o,
                Json::Str(_) => {
                    return fail(path, "manifest_version 3 expects objects with \"resources\" and \"matches\" or \"extension_ids\"")
                }
                other => return fail(path, format!("expected an object, found {}", other.type_name())),
            };
            let resources_value = obj
                .get("resources")
                .ok_or_else(|| ManifestError::new(path.clone(), "missing \"resources\""))?;
            let raw = string_list(
                resources_value,
                &join(&path, "resources"),
                MAX_RESOURCES_PER_WAR,
                MAX_PATH_CHARS,
            )?;
            if raw.is_empty() {
                return fail(join(&path, "resources"), "must not be empty");
            }
            let mut resources = Vec::new();
            for (j, r) in raw.iter().enumerate() {
                resources.push(
                    normalize_ext_path(r)
                        .map_err(|m| ManifestError::new(format!("{path}.resources[{j}]"), m))?,
                );
            }
            let matches = match obj.get("matches") {
                Some(v) => pattern_list(v, &join(&path, "matches"))?,
                None => vec![],
            };
            let extension_ids = match obj.get("extension_ids") {
                Some(v) => string_list(v, &join(&path, "extension_ids"), 256, 256)?,
                None => vec![],
            };
            if matches.is_empty() && extension_ids.is_empty() {
                return fail(path, "needs a non-empty \"matches\" or \"extension_ids\"");
            }
            let use_dynamic_url = opt_bool(obj, "use_dynamic_url", &path)?.unwrap_or(false);
            out.push(WebAccessibleResource {
                resources,
                matches,
                extension_ids,
                use_dynamic_url,
                any_page: false,
            });
        }
        Ok(out)
    }

    fn browser_specific_settings(&mut self) -> Result<Option<BrowserSpecificSettings>> {
        let (key, legacy) = if self.root.contains_key("browser_specific_settings") {
            ("browser_specific_settings", false)
        } else if self.root.contains_key("applications") {
            ("applications", true)
        } else {
            return Ok(None);
        };
        let obj = expect_object(&self.root[key], key)?;
        let mut out = BrowserSpecificSettings {
            legacy_key: legacy,
            ..Default::default()
        };
        if let Some(gecko) = obj.get("gecko") {
            let path = join(key, "gecko");
            let gecko = expect_object(gecko, &path)?;
            if let Some(id) = opt_str(gecko, "id", &path, 256)? {
                if !is_gecko_id(id) {
                    return fail(
                        join(&path, "id"),
                        "must look like \"name@domain\" or \"{uuid}\"",
                    );
                }
                out.gecko_id = Some(id.to_string());
            }
            out.strict_min_version =
                opt_str(gecko, "strict_min_version", &path, 64)?.map(str::to_string);
            out.strict_max_version =
                opt_str(gecko, "strict_max_version", &path, 64)?.map(str::to_string);
            out.update_url = opt_str(gecko, "update_url", &path, 2048)?.map(str::to_string);
        }
        if legacy {
            self.warn("\"applications\" is deprecated; use \"browser_specific_settings\"");
        }
        Ok(Some(out))
    }

    fn content_security_policy(&mut self) -> Result<ContentSecurityPolicy> {
        let Some(value) = self.root.get("content_security_policy") else {
            return Ok(Default::default());
        };
        match value {
            Json::Str(_) if self.mv < 3 => Ok(ContentSecurityPolicy {
                extension_pages: Some(expect_str(value, "content_security_policy", 8192)?.to_string()),
                sandbox: None,
            }),
            Json::Str(_) => fail(
                "content_security_policy",
                "manifest_version 3 expects an object with \"extension_pages\" and optionally \"sandbox\"",
            ),
            Json::Obj(obj) => Ok(ContentSecurityPolicy {
                extension_pages: opt_str(obj, "extension_pages", "content_security_policy", 8192)?.map(str::to_string),
                sandbox: opt_str(obj, "sandbox", "content_security_policy", 8192)?.map(str::to_string),
            }),
            other => fail("content_security_policy", format!("expected a string or an object, found {}", other.type_name())),
        }
    }

    fn rule_resources(&mut self) -> Result<Vec<RuleResource>> {
        let Some(value) = self.root.get("declarative_net_request") else {
            return Ok(vec![]);
        };
        let obj = expect_object(value, "declarative_net_request")?;
        let Some(resources) = obj.get("rule_resources") else {
            return Ok(vec![]);
        };
        let path = "declarative_net_request.rule_resources";
        let array = expect_array(resources, path, MAX_RULE_RESOURCES)?;
        let mut out: Vec<RuleResource> = Vec::new();
        for (i, item) in array.iter().enumerate() {
            let p = format!("{path}[{i}]");
            let entry = expect_object(item, &p)?;
            let id = opt_str(entry, "id", &p, 128)?
                .filter(|s| !s.is_empty() && !s.starts_with('_'))
                .ok_or_else(|| {
                    ManifestError::new(
                        join(&p, "id"),
                        "must be a non-empty string not starting with \"_\"",
                    )
                })?
                .to_string();
            if out.iter().any(|r| r.id == id) {
                return fail(join(&p, "id"), format!("duplicate ruleset id \"{id}\""));
            }
            let path_value = entry
                .get("path")
                .ok_or_else(|| ManifestError::new(p.clone(), "missing \"path\""))?;
            let rule_path = path_field(path_value, &join(&p, "path"))?;
            let enabled = opt_bool(entry, "enabled", &p)?.unwrap_or(false);
            out.push(RuleResource {
                id,
                enabled,
                path: rule_path,
            });
        }
        Ok(out)
    }

    fn externally_connectable(&mut self) -> Result<Option<ExternallyConnectable>> {
        let Some(value) = self.root.get("externally_connectable") else {
            return Ok(None);
        };
        let obj = expect_object(value, "externally_connectable")?;
        let ids = match obj.get("ids") {
            Some(v) => string_list(v, "externally_connectable.ids", 256, 64)?,
            None => vec![],
        };
        let matches = match obj.get("matches") {
            Some(v) => MatchPatternSet::new(pattern_list(v, "externally_connectable.matches")?),
            None => MatchPatternSet::default(),
        };
        Ok(Some(ExternallyConnectable { ids, matches }))
    }
}

#[derive(Default)]
struct PermissionLists {
    api: Vec<String>,
    optional_api: Vec<String>,
    hosts: Vec<MatchPattern>,
    optional_hosts: Vec<MatchPattern>,
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn parse_icon_map(value: &Json, path: &str) -> Result<BTreeMap<u32, String>> {
    let obj = expect_object(value, path)?;
    if obj.len() > MAX_ICONS {
        return fail(
            path,
            format!("has {} icons, limit is {MAX_ICONS}", obj.len()),
        );
    }
    let mut out = BTreeMap::new();
    for (size, file) in obj {
        let p = join(path, size);
        let size: u32 = size
            .parse()
            .ok()
            .filter(|n| (1..=4096).contains(n))
            .ok_or_else(|| {
                ManifestError::new(p.clone(), "icon size must be an integer from 1 to 4096")
            })?;
        out.insert(size, path_field(file, &p)?);
    }
    Ok(out)
}

fn parse_glob_list(obj: &Obj, key: &str, path: &str) -> Result<Vec<String>> {
    match obj.get(key) {
        None => Ok(vec![]),
        Some(v) => string_list(v, &join(path, key), MAX_GLOBS_PER_LIST, 2048),
    }
}

pub(crate) fn parse_content_script(obj: &Obj, path: &str, flavor: Flavor) -> Result<ContentScript> {
    let _ = flavor;
    let matches = match obj.get("matches") {
        Some(v) => pattern_list(v, &join(path, "matches"))?,
        None => return fail(path, "missing \"matches\""),
    };
    if matches.is_empty() {
        return fail(join(path, "matches"), "must contain at least one pattern");
    }
    let exclude_matches = match obj.get("exclude_matches") {
        Some(v) => pattern_list(v, &join(path, "exclude_matches"))?,
        None => vec![],
    };
    let include_globs = parse_glob_list(obj, "include_globs", path)?;
    let exclude_globs = parse_glob_list(obj, "exclude_globs", path)?;
    let files = |key: &str| -> Result<Vec<String>> {
        let Some(v) = obj.get(key) else {
            return Ok(vec![]);
        };
        let p = join(path, key);
        let list = string_list(v, &p, MAX_FILES_PER_SCRIPT, MAX_PATH_CHARS)?;
        list.iter()
            .enumerate()
            .map(|(i, s)| {
                normalize_ext_path(s).map_err(|m| ManifestError::new(format!("{p}[{i}]"), m))
            })
            .collect()
    };
    let js = files("js")?;
    let css = files("css")?;
    if js.is_empty() && css.is_empty() {
        return fail(path, "must specify at least one file in \"js\" or \"css\"");
    }
    let run_at = match opt_str(obj, "run_at", path, 32)? {
        None => RunAt::default(),
        Some(s) => RunAt::parse(s).ok_or_else(|| {
            ManifestError::new(
                join(path, "run_at"),
                format!("expected document_start, document_end or document_idle, found \"{s}\""),
            )
        })?,
    };
    let world = match opt_str(obj, "world", path, 32)? {
        None => World::default(),
        Some(s) => World::parse(s).ok_or_else(|| {
            ManifestError::new(
                join(path, "world"),
                format!("expected ISOLATED or MAIN, found \"{s}\""),
            )
        })?,
    };
    Ok(ContentScript {
        matches,
        exclude_matches,
        include_globs,
        exclude_globs,
        js,
        css,
        run_at,
        all_frames: opt_bool(obj, "all_frames", path)?.unwrap_or(false),
        match_about_blank: opt_bool(obj, "match_about_blank", path)?.unwrap_or(false),
        match_origin_as_fallback: opt_bool(obj, "match_origin_as_fallback", path)?.unwrap_or(false),
        world,
        id: None,
    })
}

const KNOWN_KEYS: &[&str] = &[
    "manifest_version",
    "name",
    "short_name",
    "version",
    "version_name",
    "description",
    "author",
    "homepage_url",
    "default_locale",
    "permissions",
    "optional_permissions",
    "host_permissions",
    "optional_host_permissions",
    "content_scripts",
    "background",
    "action",
    "browser_action",
    "page_action",
    "commands",
    "web_accessible_resources",
    "browser_specific_settings",
    "applications",
    "icons",
    "options_ui",
    "options_page",
    "content_security_policy",
    "declarative_net_request",
    "externally_connectable",
    "incognito",
    "minimum_chrome_version",
    "key",
    "update_url",
    "short_description",
    "$schema",
];

/// Manifest keys real browsers accept that Gust parses past but does not implement.
pub const UNSUPPORTED_KEYS: &[&str] = &[
    "devtools_page",
    "chrome_url_overrides",
    "omnibox",
    "side_panel",
    "sidebar_action",
    "theme",
    "theme_experiment",
    "chrome_settings_overrides",
    "search_provider",
    "protocol_handlers",
    "user_scripts",
    "storage",
    "tts_engine",
    "input_components",
    "file_browser_handlers",
    "file_system_provider_capabilities",
    "oauth2",
    "nacl_modules",
    "sandbox",
    "import",
    "export",
    "requirements",
    "offline_enabled",
    "system_indicator",
    "chrome_ui_overrides",
    "cross_origin_embedder_policy",
    "cross_origin_opener_policy",
    "differential_fingerprint",
    "event_rules",
    "export_to_ice",
    "automation",
    "ime",
    "l10n_resources",
    "dictionaries",
    "hidden",
    "browser_action_unused",
    "content_capabilities",
    "platforms",
    "spellcheck",
    "current_locale",
    "minimum_opera_version",
    "permissions_unused",
];

impl Manifest {
    /// Parse a manifest with no `_locales`. `__MSG_` tokens are rejected.
    pub fn parse_str(text: &str) -> Result<Manifest> {
        Manifest::parse(text, &NoLocales, "en")
    }

    pub fn parse(text: &str, locales: &dyn LocaleProvider, ui_locale: &str) -> Result<Manifest> {
        let root = json::parse(text, Limits::MANIFEST)
            .map_err(|e| ManifestError::new("", format!("invalid JSON: {e}")))?;
        let root = root
            .as_object()
            .ok_or_else(|| ManifestError::new("", "the top level must be an object"))?;

        let mv = match root.get("manifest_version") {
            None => return fail("manifest_version", "is required (use 2 or 3)"),
            Some(Json::Num(n)) if *n == 2.0 || *n == 3.0 => *n as u8,
            Some(Json::Num(n)) => {
                return fail("manifest_version", format!("must be 2 or 3, found {n}"))
            }
            Some(v) => {
                return fail(
                    "manifest_version",
                    format!("expected a number, found {}", v.type_name()),
                )
            }
        };

        let has_gecko = ["browser_specific_settings", "applications"]
            .iter()
            .any(|k| root.get(*k).and_then(|v| v.get("gecko")).is_some());
        let background_scripts_only = root
            .get("background")
            .is_some_and(|b| b.get("scripts").is_some() && b.get("service_worker").is_none());
        let flavor = if has_gecko || (mv >= 3 && background_scripts_only) {
            Flavor::Firefox
        } else {
            Flavor::Chrome
        };

        let mut parser = Parser {
            mv,
            flavor,
            i18n: None,
            warnings: Vec::new(),
            root,
        };

        // Locales first: every localizable field below depends on them.
        let default_locale = parser_default_locale(root)?;
        let available = locales.locales();
        match (&default_locale, available.is_empty()) {
            (Some(default), false) => {
                parser.i18n = Some(
                    I18n::load(locales, default, ui_locale, "")
                        .map_err(|m| ManifestError::new("default_locale", m))?,
                );
            }
            (None, false) => {
                return fail(
                    "default_locale",
                    "is required when the extension has a _locales directory",
                );
            }
            (Some(_), true) => {
                return fail(
                    "default_locale",
                    "is set but the extension has no _locales directory",
                );
            }
            (None, true) => {}
        }

        let name = match parser.localized(root, "name", "", MAX_NAME_CHARS)? {
            Some(n) if !n.trim().is_empty() => n,
            _ => return fail("name", "is required and must not be empty"),
        };
        if name.chars().count() > SOFT_NAME_CHARS {
            parser.warn(format!(
                "name is longer than {SOFT_NAME_CHARS} characters; stores truncate or reject it"
            ));
        }
        let version = match opt_str(root, "version", "", 100)? {
            Some(v) => v.to_string(),
            None => return fail("version", "is required"),
        };
        let valid_version = if flavor == Flavor::Firefox {
            is_toolkit_version(&version)
        } else {
            is_chrome_version(&version)
        };
        if !valid_version {
            return fail(
                "version",
                if flavor == Flavor::Firefox {
                    format!(
                        "\"{version}\" is not a valid version (letters, digits and . - + _ only)"
                    )
                } else {
                    format!("\"{version}\" must be one to four dot-separated integers from 0 to 65535 (for example 1.2.3)")
                },
            );
        }
        let short_name = parser.localized(root, "short_name", "", MAX_NAME_CHARS)?;
        let version_name = opt_str(root, "version_name", "", 100)?.map(str::to_string);
        let description = parser.localized(root, "description", "", MAX_DESCRIPTION_CHARS)?;
        if description
            .as_ref()
            .is_some_and(|d| d.chars().count() > SOFT_DESCRIPTION_CHARS)
        {
            parser.warn(format!("description is longer than {SOFT_DESCRIPTION_CHARS} characters; Chrome rejects it in the store"));
        }
        let author = match root.get("author") {
            Some(Json::Str(s)) => Some(parser.localize("author", s)?),
            Some(Json::Obj(o)) => opt_str(o, "email", "author", 256)?.map(str::to_string),
            _ => None,
        };
        let homepage_url = opt_str(root, "homepage_url", "", 2048)?.map(str::to_string);

        let perms = parser.permission_lists()?;
        let content_scripts = parser.content_scripts()?;
        let background = parser.background()?;
        let action = if mv >= 3 {
            parser.action("action", ActionKind::Action)?
        } else {
            parser.action("browser_action", ActionKind::BrowserAction)?
        };
        if mv >= 3 && root.contains_key("browser_action") && flavor == Flavor::Chrome {
            parser.warn("browser_action is not valid in manifest_version 3 and is ignored");
        }
        let page_action = parser.action("page_action", ActionKind::PageAction)?;
        let commands = parser.commands()?;
        let web_accessible_resources = parser.web_accessible_resources()?;
        let browser_specific_settings = parser.browser_specific_settings()?;
        let icons = match root.get("icons") {
            Some(v) => parse_icon_map(v, "icons")?,
            None => BTreeMap::new(),
        };
        let options_ui = match (root.get("options_ui"), root.get("options_page")) {
            (Some(v), _) => {
                let o = expect_object(v, "options_ui")?;
                let page = o
                    .get("page")
                    .ok_or_else(|| ManifestError::new("options_ui", "missing \"page\""))?;
                Some(OptionsUi {
                    page: path_field(page, "options_ui.page")?,
                    open_in_tab: opt_bool(o, "open_in_tab", "options_ui")?.unwrap_or(false),
                })
            }
            (None, Some(v)) => Some(OptionsUi {
                page: path_field(v, "options_page")?,
                open_in_tab: true,
            }),
            (None, None) => None,
        };
        let content_security_policy = parser.content_security_policy()?;
        let declarative_net_request_rulesets = parser.rule_resources()?;
        let externally_connectable = parser.externally_connectable()?;
        let incognito = match opt_str(root, "incognito", "", 32)? {
            None | Some("spanning") => IncognitoMode::Spanning,
            Some("split") => IncognitoMode::Split,
            Some("not_allowed") => IncognitoMode::NotAllowed,
            Some(other) => {
                return fail(
                    "incognito",
                    format!("expected spanning, split or not_allowed, found \"{other}\""),
                )
            }
        };
        let minimum_browser_version =
            opt_str(root, "minimum_chrome_version", "", 64)?.map(str::to_string);
        let key = opt_str(root, "key", "", 8192)?.map(str::to_string);

        let mut unsupported_keys = Vec::new();
        let mut unknown_keys = Vec::new();
        for k in root.keys() {
            if KNOWN_KEYS.contains(&k.as_str()) {
                continue;
            }
            if UNSUPPORTED_KEYS.contains(&k.as_str()) {
                unsupported_keys.push(k.clone());
                parser.warn(format!("\"{k}\" is not implemented by Gust and is ignored"));
            } else {
                unknown_keys.push(k.clone());
                parser.warn(format!("unrecognized manifest key \"{k}\""));
            }
        }

        let extension_id_for_i18n = browser_specific_settings
            .as_ref()
            .and_then(|b| b.gecko_id.clone())
            .unwrap_or_default();
        if let Some(i18n) = parser.i18n.as_mut() {
            i18n.extension_id = extension_id_for_i18n;
        }

        Ok(Manifest {
            manifest_version: mv,
            flavor,
            name,
            short_name,
            version,
            version_name,
            description,
            author,
            homepage_url,
            default_locale,
            permissions: perms.api,
            optional_permissions: perms.optional_api,
            host_permissions: perms.hosts,
            optional_host_permissions: perms.optional_hosts,
            content_scripts,
            background,
            action,
            page_action,
            commands,
            web_accessible_resources,
            browser_specific_settings,
            icons,
            options_ui,
            content_security_policy,
            declarative_net_request_rulesets,
            externally_connectable,
            incognito,
            minimum_browser_version,
            key,
            unsupported_keys,
            unknown_keys,
            warnings: parser.warnings,
        })
    }

    /// The Firefox add-on id, when the manifest declares one.
    pub fn gecko_id(&self) -> Option<&str> {
        self.browser_specific_settings
            .as_ref()
            .and_then(|b| b.gecko_id.as_deref())
    }

    /// Every host pattern the extension declares: required, optional and content-script matches.
    pub fn all_declared_hosts(&self) -> MatchPatternSet {
        let mut set = MatchPatternSet::new(self.host_permissions.clone());
        for p in &self.optional_host_permissions {
            set.push(p.clone());
        }
        for cs in &self.content_scripts {
            for p in &cs.matches {
                set.push(p.clone());
            }
        }
        set
    }

    /// May `requester` load `path` (extension-relative) from a web page or another extension?
    pub fn is_web_accessible(&self, path: &str, requester: &Requester) -> bool {
        let Ok(path) = normalize_ext_path(path) else {
            return false;
        };
        self.web_accessible_resources.iter().any(|entry| {
            let covered = entry
                .resources
                .iter()
                .any(|g| Glob::new(g, false).matches(&path));
            if !covered {
                return false;
            }
            if entry.any_page {
                return matches!(requester, Requester::Page(_));
            }
            match requester {
                Requester::Page(url) => {
                    // Only the origin of a pattern matters: test against the origin's root.
                    parse_url(&format!("{}/", url.origin())).is_some_and(|root| {
                        entry.matches.iter().any(|m| {
                            m.matches(&UrlParts {
                                path_and_query: "/".into(),
                                ..root.clone()
                            })
                        })
                    })
                }
                Requester::Extension(id) => entry
                    .extension_ids
                    .iter()
                    .any(|allowed| allowed == "*" || allowed == id),
            }
        })
    }
}

fn parser_default_locale(root: &Obj) -> Result<Option<String>> {
    match opt_str(root, "default_locale", "", 16)? {
        None => Ok(None),
        Some(l) if is_valid_locale_name(l) => Ok(Some(l.to_string())),
        Some(l) => fail(
            "default_locale",
            format!("\"{l}\" is not a valid locale name"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Manifest> {
        Manifest::parse_str(text)
    }

    fn ok(text: &str) -> Manifest {
        parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    fn err(text: &str) -> ManifestError {
        parse(text).expect_err(text)
    }

    const MIN3: &str = r#"{"manifest_version":3,"name":"Min","version":"1.0"}"#;

    fn with(extra: &str) -> String {
        format!(r#"{{"manifest_version":3,"name":"Min","version":"1.0",{extra}}}"#)
    }

    fn with2(extra: &str) -> String {
        format!(r#"{{"manifest_version":2,"name":"Min","version":"1.0",{extra}}}"#)
    }

    // ---- Required fields ---------------------------------------------------

    #[test]
    fn minimal_manifest() {
        let m = ok(MIN3);
        assert_eq!(m.manifest_version, 3);
        assert_eq!(m.name, "Min");
        assert_eq!(m.flavor, Flavor::Chrome);
        assert!(m.warnings.is_empty());
        assert!(m.background.is_none() && m.action.is_none());
    }

    #[test]
    fn required_fields_and_clear_errors() {
        let e = err(r#"{"name":"x","version":"1"}"#);
        assert_eq!(e.field, "manifest_version");
        assert_eq!(
            e.to_string(),
            "manifest.json: manifest_version: is required (use 2 or 3)"
        );
        assert_eq!(
            err(r#"{"manifest_version":1,"name":"x","version":"1"}"#).field,
            "manifest_version"
        );
        assert!(err(r#"{"manifest_version":"3","name":"x","version":"1"}"#)
            .message
            .contains("expected a number"));
        assert_eq!(err(r#"{"manifest_version":3,"version":"1"}"#).field, "name");
        assert_eq!(
            err(r#"{"manifest_version":3,"name":"  ","version":"1"}"#).field,
            "name"
        );
        assert_eq!(err(r#"{"manifest_version":3,"name":"x"}"#).field, "version");
        assert_eq!(err("[]").field, "");
        assert!(err("{").message.contains("invalid JSON"));
        assert!(err("").message.contains("invalid JSON"));
    }

    #[test]
    fn json_errors_carry_position() {
        let e = err("{\n \"manifest_version\": 3,\n \"name\": ?\n}");
        assert!(e.message.contains("line 3"), "{e}");
    }

    #[test]
    fn comments_and_bom_are_accepted() {
        let m = ok("\u{feff}// header\n{\"manifest_version\":3, /* inline */ \"name\":\"C\",\"version\":\"2\"}");
        assert_eq!(m.name, "C");
    }

    #[test]
    fn manifest_size_is_bounded() {
        let big = format!(
            r#"{{"manifest_version":3,"name":"x","version":"1","description":"{}"}}"#,
            "a".repeat(2 * 1024 * 1024)
        );
        assert!(err(&big).message.contains("limit"));
        let deep = format!(
            r#"{{"manifest_version":3,"name":"x","version":"1","x":{}{}}}"#,
            "[".repeat(100),
            "]".repeat(100)
        );
        assert!(err(&deep).message.contains("deep"));
    }

    #[test]
    fn name_and_description_limits() {
        let long = "n".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(
            err(&format!(
                r#"{{"manifest_version":3,"name":"{long}","version":"1"}}"#
            ))
            .field,
            "name"
        );
        let m = ok(&format!(
            r#"{{"manifest_version":3,"name":"{}","version":"1"}}"#,
            "n".repeat(100)
        ));
        assert!(m.warnings.iter().any(|w| w.contains("name is longer")));
        let m = ok(&with(&format!(r#""description":"{}""#, "d".repeat(200))));
        assert!(m.warnings.iter().any(|w| w.contains("description")));
        let too_long = "d".repeat(MAX_DESCRIPTION_CHARS + 1);
        assert_eq!(
            err(&with(&format!(r#""description":"{too_long}""#))).field,
            "description"
        );
    }

    #[test]
    fn version_formats() {
        for good in ["1", "1.0", "1.2.3", "1.2.3.4", "0.0.1", "65535.0"] {
            assert!(is_chrome_version(good), "{good}");
        }
        for bad in [
            "",
            "1.2.3.4.5",
            "01.0",
            "1.a",
            "65536",
            "1..2",
            "-1",
            "1.0-beta",
            " 1",
        ] {
            assert!(!is_chrome_version(bad), "{bad:?}");
        }
        assert_eq!(
            err(r#"{"manifest_version":3,"name":"x","version":"1.0-beta"}"#).field,
            "version"
        );
        // Firefox flavour accepts toolkit versions.
        let m = ok(
            r#"{"manifest_version":2,"name":"x","version":"1.0beta2","browser_specific_settings":{"gecko":{"id":"a@b.c"}}}"#,
        );
        assert_eq!(m.version, "1.0beta2");
        assert!(!is_toolkit_version("") && !is_toolkit_version("-x") && !is_toolkit_version("a b"));
    }

    // ---- Flavour detection ---------------------------------------------------

    #[test]
    fn flavour_detection() {
        assert_eq!(ok(MIN3).flavor, Flavor::Chrome);
        let ff = ok(
            r#"{"manifest_version":2,"name":"x","version":"1","applications":{"gecko":{"id":"x@y.z"}}}"#,
        );
        assert_eq!(ff.flavor, Flavor::Firefox);
        assert!(ff.warnings.iter().any(|w| w.contains("applications")));
        assert_eq!(ff.gecko_id(), Some("x@y.z"));
        let ev = ok(&with(r#""background":{"scripts":["bg.js"]}"#));
        assert_eq!(ev.flavor, Flavor::Firefox);
        let sw = ok(&with(r#""background":{"service_worker":"sw.js"}"#));
        assert_eq!(sw.flavor, Flavor::Chrome);
    }

    #[test]
    fn gecko_id_validation() {
        for good in [
            "a@b.c",
            "my-addon@example.org",
            "{12345678-1234-1234-1234-123456789abc}",
        ] {
            assert!(is_gecko_id(good), "{good}");
        }
        for bad in [
            "",
            "plain",
            "a@",
            "a b@c",
            "{1234}",
            "{12345678-1234-1234-1234-123456789abg}",
        ] {
            assert!(!is_gecko_id(bad), "{bad}");
        }
        let e = err(&with(
            r#""browser_specific_settings":{"gecko":{"id":"nope"}}"#,
        ));
        assert_eq!(e.field, "browser_specific_settings.gecko.id");
        let m = ok(&with(
            r#""browser_specific_settings":{"gecko":{"id":"a@b.c","strict_min_version":"109.0"},"safari":{}}"#,
        ));
        let b = m.browser_specific_settings.unwrap();
        assert_eq!(b.strict_min_version.as_deref(), Some("109.0"));
        assert!(!b.legacy_key);
    }

    // ---- Permissions -----------------------------------------------------------

    #[test]
    fn permissions_split_into_api_and_hosts() {
        let m = ok(&with2(
            r#""permissions":["storage","tabs","<all_urls>","https://*.example.com/*","storage"],"optional_permissions":["bookmarks","http://a.com/*"]"#,
        ));
        assert_eq!(m.permissions, vec!["storage", "tabs"]);
        assert_eq!(m.host_permissions.len(), 2);
        assert_eq!(m.optional_permissions, vec!["bookmarks"]);
        assert_eq!(m.optional_host_permissions.len(), 1);
    }

    #[test]
    fn mv3_host_permissions() {
        let m = ok(&with(
            r#""permissions":["scripting"],"host_permissions":["https://example.com/*"],"optional_host_permissions":["*://*/*"]"#,
        ));
        assert_eq!(m.host_permissions[0].as_str(), "https://example.com/*");
        assert!(m.optional_host_permissions[0].is_all_hosts());
        let m = ok(&with(r#""permissions":["https://a.com/*"]"#));
        assert!(m.warnings.iter().any(|w| w.contains("host_permissions")));
    }

    #[test]
    fn bad_permissions() {
        assert_eq!(
            err(&with(r#""permissions":"storage""#)).field,
            "permissions"
        );
        assert_eq!(
            err(&with(r#""permissions":["storage",1]"#)).field,
            "permissions[1]"
        );
        assert_eq!(err(&with(r#""permissions":[""]"#)).field, "permissions[0]");
        let e = err(&with(r#""host_permissions":["https://a.com"]"#));
        assert_eq!(e.field, "host_permissions[0]");
        assert!(e.message.contains("missing path"), "{e}");
        assert_eq!(
            err(&with(r#""permissions":["foo://*/"]"#)).field,
            "permissions[0]"
        );
        let many: Vec<String> = (0..MAX_PERMISSIONS + 1)
            .map(|i| format!("\"p{i}\""))
            .collect();
        assert!(
            err(&with(&format!(r#""permissions":[{}]"#, many.join(","))))
                .message
                .contains("limit")
        );
    }

    // ---- Content scripts -----------------------------------------------------------

    #[test]
    fn content_scripts_full() {
        let m = ok(&with(
            r#""content_scripts":[{"matches":["https://*.a.com/*"],"exclude_matches":["https://x.a.com/*"],
            "include_globs":["*foo*"],"exclude_globs":["*bar*"],"js":["a.js","/lib/b.js"],"css":["s.css"],
            "run_at":"document_start","all_frames":true,"match_about_blank":true,"world":"MAIN"}]"#,
        ));
        let cs = &m.content_scripts[0];
        assert_eq!(cs.js, vec!["a.js", "lib/b.js"]);
        assert_eq!(cs.run_at, RunAt::DocumentStart);
        assert_eq!(cs.world, World::Main);
        assert!(cs.all_frames && cs.match_about_blank && !cs.match_origin_as_fallback);
        assert_eq!(cs.exclude_matches.len(), 1);
        assert_eq!(cs.include_globs, vec!["*foo*"]);
    }

    #[test]
    fn content_script_defaults() {
        let m = ok(&with(
            r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]}]"#,
        ));
        let cs = &m.content_scripts[0];
        assert_eq!(cs.run_at, RunAt::DocumentIdle);
        assert_eq!(cs.world, World::Isolated);
        assert!(!cs.all_frames);
    }

    #[test]
    fn content_script_errors_name_the_field() {
        let e = err(&with(
            r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]},{"matches":["bad"],"js":["a.js"]}]"#,
        ));
        assert_eq!(e.field, "content_scripts[1].matches[0]");
        assert_eq!(
            err(&with(r#""content_scripts":[{"js":["a.js"]}]"#)).field,
            "content_scripts[0]"
        );
        assert_eq!(
            err(&with(r#""content_scripts":[{"matches":[],"js":["a.js"]}]"#)).field,
            "content_scripts[0].matches"
        );
        assert_eq!(
            err(&with(r#""content_scripts":[{"matches":["<all_urls>"]}]"#)).field,
            "content_scripts[0]"
        );
        assert_eq!(
            err(&with(
                r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"],"run_at":"later"}]"#
            ))
            .field,
            "content_scripts[0].run_at"
        );
        assert_eq!(
            err(&with(
                r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"],"world":"main"}]"#
            ))
            .field,
            "content_scripts[0].world"
        );
        assert_eq!(
            err(&with(r#""content_scripts":{}"#)).field,
            "content_scripts"
        );
        assert_eq!(
            err(&with(
                r#""content_scripts":[{"matches":["<all_urls>"],"js":["../a.js"]}]"#
            ))
            .field,
            "content_scripts[0].js[0]"
        );
        assert_eq!(
            err(&with(
                r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"],"all_frames":"yes"}]"#
            ))
            .field,
            "content_scripts[0].all_frames"
        );
    }

    #[test]
    fn content_script_counts_are_bounded() {
        let one = r#"{"matches":["<all_urls>"],"js":["a.js"]}"#;
        let many = vec![one; MAX_CONTENT_SCRIPTS + 1].join(",");
        assert!(err(&with(&format!(r#""content_scripts":[{many}]"#)))
            .message
            .contains("limit"));
        let files: Vec<String> = (0..MAX_FILES_PER_SCRIPT + 1)
            .map(|i| format!("\"f{i}.js\""))
            .collect();
        let e = err(&with(&format!(
            r#""content_scripts":[{{"matches":["<all_urls>"],"js":[{}]}}]"#,
            files.join(",")
        )));
        assert_eq!(e.field, "content_scripts[0].js");
    }

    // ---- Paths -----------------------------------------------------------------------

    #[test]
    fn path_normalisation() {
        assert_eq!(normalize_ext_path("a/b.js").unwrap(), "a/b.js");
        assert_eq!(normalize_ext_path("/a/b.js").unwrap(), "a/b.js");
        assert_eq!(normalize_ext_path("./a/./b.js").unwrap(), "a/b.js");
        for bad in [
            "",
            "/",
            "../a",
            "a/../b",
            "a/..",
            "//host/x",
            "a//b",
            "a/",
            "C:/x",
            "a\\b",
            "http://x/y.js",
            "a\0b",
            "a/%2e%2e/b",
            "%2E%2e/x",
            "a%2fb",
            "data:text/javascript,1",
            "\u{7}",
        ] {
            assert!(normalize_ext_path(bad).is_err(), "{bad:?}");
        }
        assert!(normalize_ext_path(&"a".repeat(MAX_PATH_CHARS + 1)).is_err());
    }

    // ---- Background --------------------------------------------------------------------

    #[test]
    fn background_variants() {
        let m = ok(&with(
            r#""background":{"service_worker":"sw.js","type":"module"}"#,
        ));
        let bg = m.background.unwrap();
        assert_eq!(bg.service_worker.as_deref(), Some("sw.js"));
        assert!(bg.module && !bg.persistent);
        assert_eq!(
            bg.preferred_entry(),
            BackgroundEntry::ServiceWorker("sw.js")
        );

        let m = ok(&with2(r#""background":{"scripts":["a.js","b.js"]}"#));
        let bg = m.background.unwrap();
        assert!(bg.persistent);
        assert_eq!(
            bg.preferred_entry(),
            BackgroundEntry::Scripts(&["a.js".to_string(), "b.js".to_string()])
        );

        let m = ok(&with2(
            r#""background":{"page":"bg.html","persistent":false}"#,
        ));
        assert_eq!(
            m.background.as_ref().unwrap().preferred_entry(),
            BackgroundEntry::Page("bg.html")
        );
        assert!(!m.background.unwrap().persistent);

        // Both worker and scripts: prefer scripts (works without service workers).
        let m = ok(&with(
            r#""background":{"service_worker":"sw.js","scripts":["bg.js"]}"#,
        ));
        assert_eq!(
            m.background.unwrap().preferred_entry(),
            BackgroundEntry::Scripts(&["bg.js".to_string()])
        );
    }

    #[test]
    fn background_errors() {
        assert_eq!(err(&with(r#""background":{}"#)).field, "background");
        assert_eq!(
            err(&with(r#""background":{"scripts":[]}"#)).field,
            "background.scripts"
        );
        assert_eq!(
            err(&with(r#""background":{"page":"b.html"}"#)).field,
            "background.page"
        );
        assert_eq!(
            err(&with2(
                r#""background":{"scripts":["a.js"],"page":"b.html"}"#
            ))
            .field,
            "background"
        );
        assert_eq!(
            err(&with2(r#""background":{"service_worker":"sw.js"}"#)).field,
            "background.service_worker"
        );
        assert_eq!(
            err(&with(r#""background":{"service_worker":"../sw.js"}"#)).field,
            "background.service_worker"
        );
        assert_eq!(
            err(&with(
                r#""background":{"service_worker":"sw.js","persistent":true}"#
            ))
            .field,
            "background.persistent"
        );
        assert_eq!(
            err(&with(
                r#""background":{"service_worker":"sw.js","type":"esm"}"#
            ))
            .field,
            "background.type"
        );
        assert_eq!(
            err(&with(r#""background":{"scripts":["a.js","/../b.js"]}"#)).field,
            "background.scripts[1]"
        );
        assert_eq!(err(&with(r#""background":"bg.js""#)).field, "background");
        // Firefox flavour only warns about persistent in MV3.
        let m = ok(&with(
            r#""background":{"scripts":["a.js"],"persistent":true}"#,
        ));
        assert!(m.warnings.iter().any(|w| w.contains("persistent")));
    }

    // ---- Actions -------------------------------------------------------------------------

    #[test]
    fn actions() {
        let m = ok(&with(
            r#""action":{"default_title":"T","default_popup":"p.html","default_icon":{"16":"i16.png","32":"/i32.png"}}"#,
        ));
        let a = m.action.unwrap();
        assert_eq!(a.kind, ActionKind::Action);
        assert_eq!(a.default_popup.as_deref(), Some("p.html"));
        assert_eq!(a.default_icon.get(&32).map(String::as_str), Some("i32.png"));

        let m = ok(&with2(
            r#""browser_action":{"default_icon":"i.png"},"page_action":{"default_title":"P"}"#,
        ));
        assert_eq!(
            m.action.unwrap().default_icon.get(&0).map(String::as_str),
            Some("i.png")
        );
        assert_eq!(m.page_action.unwrap().kind, ActionKind::PageAction);

        let m = ok(&with(r#""browser_action":{"default_title":"x"}"#));
        assert!(m.action.is_none());
        assert!(m.warnings.iter().any(|w| w.contains("browser_action")));
        let m = ok(&with2(r#""action":{"default_title":"x"}"#));
        assert!(m.action.is_none());

        let m = ok(&with(r#""action":{"default_popup":""}"#));
        assert!(m.action.unwrap().default_popup.is_none());
        assert_eq!(
            err(&with(r#""action":{"default_popup":"../p.html"}"#)).field,
            "action.default_popup"
        );
        assert_eq!(
            err(&with(r#""action":{"default_icon":{"big":"x.png"}}"#)).field,
            "action.default_icon.big"
        );
        assert_eq!(err(&with(r#""action":[]"#)).field, "action");
    }

    // ---- Commands --------------------------------------------------------------------------

    #[test]
    fn commands() {
        let m = ok(&with(
            r#""commands":{"_execute_action":{"suggested_key":{"default":"Ctrl+Shift+Y","mac":"Command+Shift+Y"}},
            "toggle":{"description":"Toggle","suggested_key":"Alt+T"},"media":{"suggested_key":{"default":"MediaPlayPause"}}}"#,
        ));
        assert_eq!(m.commands.len(), 3);
        let exec = m
            .commands
            .iter()
            .find(|c| c.name == "_execute_action")
            .unwrap();
        assert!(exec.is_action_command());
        assert_eq!(exec.suggested_key["mac"], "Command+Shift+Y");
        assert_eq!(
            m.commands
                .iter()
                .find(|c| c.name == "toggle")
                .unwrap()
                .suggested_key["default"],
            "Alt+T"
        );
    }

    #[test]
    fn shortcut_validation() {
        for good in [
            "Ctrl+Shift+Y",
            "Alt+1",
            "Command+Comma",
            "MacCtrl+Space",
            "F5",
            "Ctrl+F12",
            "MediaStop",
            "Ctrl+Alt+Shift+PageUp",
            "Alt+Left",
        ] {
            assert!(validate_shortcut(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "Y",
            "Shift+Y",
            "Ctrl+",
            "Ctrl+A+B",
            "Ctrl+Ctrl+A",
            "Ctrl+a",
            "Ctrl+F13",
            "Ctrl+Hyper+A",
            "Ctrl+Enter",
            "+",
            "Ctrl+Shift",
        ] {
            assert!(validate_shortcut(bad).is_err(), "{bad:?}");
        }
        let e = err(&with(
            r#""commands":{"x":{"suggested_key":{"default":"Q"}}}"#,
        ));
        assert_eq!(e.field, "commands.x.suggested_key.default");
        let e = err(&with(
            r#""commands":{"x":{"suggested_key":{"beos":"Ctrl+Q"}}}"#,
        ));
        assert!(e.message.contains("unknown platform"));
        assert_eq!(
            err(&with(r#""commands":{"x":{"suggested_key":5}}"#)).field,
            "commands.x.suggested_key"
        );
        let five: String = (0..5)
            .map(|i| format!(r#""c{i}":{{"suggested_key":"Ctrl+{i}"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        assert!(ok(&with(&format!(r#""commands":{{{five}}}"#)))
            .warnings
            .iter()
            .any(|w| w.contains("four")));
    }

    // ---- web_accessible_resources ------------------------------------------------------------

    #[test]
    fn war_mv3() {
        let m = ok(&with(
            r#""web_accessible_resources":[{"resources":["img/*.png","/inject.js"],"matches":["https://*.example.com/*"]},
            {"resources":["shared/*"],"extension_ids":["abcdefghijklmnopabcdefghijklmnop"]}]"#,
        ));
        let page = |u: &str| Requester::Page(parse_url(u).unwrap());
        assert!(m.is_web_accessible("img/logo.png", &page("https://www.example.com/page")));
        assert!(m.is_web_accessible("/inject.js", &page("https://example.com/")));
        assert!(!m.is_web_accessible("inject.js", &page("https://evil.com/")));
        assert!(!m.is_web_accessible("secret.js", &page("https://example.com/")));
        assert!(!m.is_web_accessible("img/../secret.js", &page("https://example.com/")));
        assert!(!m.is_web_accessible("shared/a.js", &page("https://example.com/")));
        assert!(m.is_web_accessible(
            "shared/a.js",
            &Requester::Extension("abcdefghijklmnopabcdefghijklmnop".into())
        ));
        assert!(!m.is_web_accessible("shared/a.js", &Requester::Extension("other".into())));
    }

    #[test]
    fn war_mv2_is_open_to_all_pages() {
        let m = ok(&with2(
            r#""web_accessible_resources":["icons/*","page.html"]"#,
        ));
        let page = Requester::Page(parse_url("https://anything.org/").unwrap());
        assert!(m.is_web_accessible("icons/a.png", &page));
        assert!(m.is_web_accessible("page.html", &page));
        assert!(!m.is_web_accessible("bg.js", &page));
    }

    #[test]
    fn war_errors() {
        assert_eq!(
            err(&with(r#""web_accessible_resources":["a.png"]"#)).field,
            "web_accessible_resources[0]"
        );
        assert_eq!(
            err(&with(
                r#""web_accessible_resources":[{"matches":["<all_urls>"]}]"#
            ))
            .field,
            "web_accessible_resources[0]"
        );
        assert_eq!(
            err(&with(
                r#""web_accessible_resources":[{"resources":[],"matches":["<all_urls>"]}]"#
            ))
            .field,
            "web_accessible_resources[0].resources"
        );
        assert_eq!(
            err(&with(r#""web_accessible_resources":[{"resources":["a"]}]"#)).field,
            "web_accessible_resources[0]"
        );
        assert_eq!(
            err(&with(
                r#""web_accessible_resources":[{"resources":["../x"],"matches":["<all_urls>"]}]"#
            ))
            .field,
            "web_accessible_resources[0].resources[0]"
        );
        assert_eq!(
            err(&with2(
                r#""web_accessible_resources":[{"resources":["a"]}]"#
            ))
            .field,
            "web_accessible_resources[0]"
        );
    }

    // ---- Misc keys -------------------------------------------------------------------------------

    #[test]
    fn icons_options_csp_dnr() {
        let m = ok(&with(
            r#""icons":{"16":"a.png","128":"b.png"},"options_ui":{"page":"o.html","open_in_tab":true},
            "content_security_policy":{"extension_pages":"script-src 'self'"},
            "declarative_net_request":{"rule_resources":[{"id":"r1","enabled":true,"path":"rules/r1.json"},{"id":"r2","path":"r2.json"}]},
            "externally_connectable":{"ids":["*"],"matches":["https://a.com/*"]},"incognito":"not_allowed","key":"MIIB""#,
        ));
        assert_eq!(m.icons.len(), 2);
        assert!(m.options_ui.as_ref().unwrap().open_in_tab);
        assert_eq!(
            m.content_security_policy.extension_pages.as_deref(),
            Some("script-src 'self'")
        );
        assert_eq!(m.declarative_net_request_rulesets.len(), 2);
        assert!(
            m.declarative_net_request_rulesets[0].enabled
                && !m.declarative_net_request_rulesets[1].enabled
        );
        assert_eq!(m.externally_connectable.unwrap().ids, vec!["*"]);
        assert_eq!(m.incognito, IncognitoMode::NotAllowed);
        assert_eq!(m.key.as_deref(), Some("MIIB"));
    }

    #[test]
    fn csp_and_dnr_errors() {
        assert_eq!(
            err(&with(r#""content_security_policy":"script-src 'self'""#)).field,
            "content_security_policy"
        );
        let m = ok(&with2(r#""content_security_policy":"script-src 'self'""#));
        assert_eq!(
            m.content_security_policy.extension_pages.as_deref(),
            Some("script-src 'self'")
        );
        let dup = r#""declarative_net_request":{"rule_resources":[{"id":"a","path":"a.json"},{"id":"a","path":"b.json"}]}"#;
        assert_eq!(
            err(&with(dup)).field,
            "declarative_net_request.rule_resources[1].id"
        );
        let bad = r#""declarative_net_request":{"rule_resources":[{"id":"_x","path":"a.json"}]}"#;
        assert_eq!(
            err(&with(bad)).field,
            "declarative_net_request.rule_resources[0].id"
        );
        let traversal =
            r#""declarative_net_request":{"rule_resources":[{"id":"a","path":"../a.json"}]}"#;
        assert_eq!(
            err(&with(traversal)).field,
            "declarative_net_request.rule_resources[0].path"
        );
        assert_eq!(err(&with(r#""incognito":"maybe""#)).field, "incognito");
        assert_eq!(err(&with(r#""options_ui":{}"#)).field, "options_ui");
        assert_eq!(err(&with(r#""icons":{"0":"a.png"}"#)).field, "icons.0");
        assert_eq!(
            err(&with(r#""icons":{"16":"/../a.png"}"#)).field,
            "icons.16"
        );
    }

    #[test]
    fn unsupported_and_unknown_keys_warn() {
        let m = ok(&with(
            r#""devtools_page":"d.html","side_panel":{"default_path":"p.html"},"made_up_key":1"#,
        ));
        assert_eq!(m.unsupported_keys, vec!["devtools_page", "side_panel"]);
        assert_eq!(m.unknown_keys, vec!["made_up_key"]);
        assert!(m.warnings.iter().any(|w| w.contains("devtools_page")));
        assert!(m.warnings.iter().any(|w| w.contains("made_up_key")));
    }

    #[test]
    fn warnings_are_bounded() {
        let keys: String = (0..200)
            .map(|i| format!(r#""k{i}":1"#))
            .collect::<Vec<_>>()
            .join(",");
        let m = ok(&with(&keys));
        assert!(m.warnings.len() <= MAX_WARNINGS + 1);
        assert_eq!(m.unknown_keys.len(), 200);
    }

    // ---- i18n ------------------------------------------------------------------------------------

    fn locales(entries: &[(&str, &str)]) -> MemoryLocales {
        MemoryLocales(
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    const EN: &str = r#"{
        "extName": {"message": "My Extension"},
        "extDesc": {"message": "Does $THING$ well", "placeholders": {"thing": {"content": "things"}}},
        "greet": {"message": "Hello $1, you have $2 items ($$)"},
        "withPh": {"message": "$A$ and $b$", "placeholders": {"a": {"content": "$1"}, "B": {"content": "static"}}},
        "title": {"message": "Title"}
    }"#;
    const DE: &str = r#"{"extName": {"message": "Meine Erweiterung"}}"#;

    #[test]
    fn manifest_messages_resolve() {
        let l = locales(&[("en", EN), ("de", DE)]);
        let text = r#"{"manifest_version":3,"name":"__MSG_extName__","version":"1","default_locale":"en",
            "description":"__MSG_extDesc__!","action":{"default_title":"__MSG_title__"},
            "commands":{"c":{"description":"__MSG_title__ cmd"}}}"#;
        let m = Manifest::parse(text, &l, "en-US").unwrap();
        assert_eq!(m.name, "My Extension");
        assert_eq!(m.description.as_deref(), Some("Does things well!"));
        assert_eq!(m.action.unwrap().default_title.as_deref(), Some("Title"));
        assert_eq!(m.commands[0].description.as_deref(), Some("Title cmd"));
        let m = Manifest::parse(text, &l, "de").unwrap();
        assert_eq!(m.name, "Meine Erweiterung");
        assert_eq!(m.description.as_deref(), Some("Does things well!")); // falls back to default locale
        let m = Manifest::parse(text, &l, "de_AT").unwrap();
        assert_eq!(m.name, "Meine Erweiterung");
    }

    #[test]
    fn manifest_message_errors() {
        let l = locales(&[("en", EN)]);
        let missing =
            r#"{"manifest_version":3,"name":"__MSG_nope__","version":"1","default_locale":"en"}"#;
        let e = Manifest::parse(missing, &l, "en").unwrap_err();
        assert_eq!(e.field, "name");
        assert!(e.message.contains("__MSG_nope__"));
        // __MSG_ without any locales
        assert!(
            err(r#"{"manifest_version":3,"name":"__MSG_x__","version":"1"}"#)
                .message
                .contains("no default_locale")
        );
        // default_locale without _locales, and _locales without default_locale
        assert_eq!(
            err(&with(r#""default_locale":"en""#)).field,
            "default_locale"
        );
        let no_default = r#"{"manifest_version":3,"name":"x","version":"1"}"#;
        assert_eq!(
            Manifest::parse(no_default, &l, "en").unwrap_err().field,
            "default_locale"
        );
        let wrong_default =
            r#"{"manifest_version":3,"name":"x","version":"1","default_locale":"fr"}"#;
        assert!(Manifest::parse(wrong_default, &l, "en")
            .unwrap_err()
            .message
            .contains("fr"));
        let bad_name = r#"{"manifest_version":3,"name":"x","version":"1","default_locale":"../x"}"#;
        assert_eq!(err(bad_name).field, "default_locale");
        let broken = locales(&[("en", "{")]);
        let ok_text = r#"{"manifest_version":3,"name":"x","version":"1","default_locale":"en"}"#;
        assert!(Manifest::parse(ok_text, &broken, "en")
            .unwrap_err()
            .message
            .contains("messages.json"));
        let evil = locales(&[("en", EN), ("../../etc", EN)]);
        assert!(Manifest::parse(ok_text, &evil, "en")
            .unwrap_err()
            .message
            .contains("invalid locale directory"));
    }

    #[test]
    fn msg_token_scanning() {
        let l = locales(&[("en", r#"{"a":{"message":"A"},"a_b":{"message":"AB"}}"#)]);
        let i18n = I18n::load(&l, "en", "en", "").unwrap();
        assert_eq!(
            i18n.resolve_manifest_string("x __MSG_a__ y __MSG_A__")
                .unwrap(),
            "x A y A"
        );
        assert_eq!(i18n.resolve_manifest_string("__MSG_a_b__").unwrap(), "AB");
        assert_eq!(i18n.resolve_manifest_string("__MSG_a__b").unwrap(), "Ab");
        assert_eq!(i18n.resolve_manifest_string("__MSG_a").unwrap(), "__MSG_a");
        assert_eq!(
            i18n.resolve_manifest_string("__MSG___").unwrap(),
            "__MSG___"
        );
        assert_eq!(
            i18n.resolve_manifest_string("no tokens").unwrap(),
            "no tokens"
        );
        assert!(i18n.resolve_manifest_string("__MSG_zzz__").is_err());
    }

    #[test]
    fn get_message_substitution_rules() {
        let l = locales(&[("en", EN)]);
        let i18n = I18n::load(&l, "en", "en", "ext-id").unwrap();
        let subs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            i18n.get_message("greet", &subs(&["Ann", "3"])),
            "Hello Ann, you have 3 items ($)"
        );
        assert_eq!(
            i18n.get_message("greet", &subs(&["Ann"])),
            "Hello Ann, you have  items ($)"
        );
        assert_eq!(
            i18n.get_message("withPh", &subs(&["one"])),
            "one and static"
        );
        assert_eq!(i18n.get_message("EXTNAME", &[]), "My Extension");
        assert_eq!(i18n.get_message("missing", &[]), "");
        assert_eq!(i18n.get_message("@@extension_id", &[]), "ext-id");
        assert_eq!(i18n.get_message("@@ui_locale", &[]), "en");
        assert_eq!(i18n.get_message("@@bidi_dir", &[]), "ltr");
        assert_eq!(i18n.get_message("@@bidi_start_edge", &[]), "left");
        let too_many: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        assert_eq!(i18n.get_message("greet", &too_many), "");
        let ar = I18n::load(&l, "en", "ar", "x").unwrap();
        assert_eq!(ar.get_message("@@bidi_dir", &[]), "rtl");
        assert_eq!(ar.get_message("@@bidi_end_edge", &[]), "left");
    }

    #[test]
    fn catalog_validation() {
        assert!(MessageCatalog::parse(r#"{"a b":{"message":"x"}}"#).is_err());
        assert!(MessageCatalog::parse(r#"{"a":{}}"#).is_err());
        assert!(MessageCatalog::parse(r#"{"a":"x"}"#).is_err());
        assert!(MessageCatalog::parse(r#"{"a":{"message":"x","placeholders":{"p":{}}}}"#).is_err());
        assert!(MessageCatalog::parse("[]").is_err());
        assert!(MessageCatalog::parse(r#"{"@@x":{"message":"x"}}"#).is_ok());
        assert_eq!(
            MessageCatalog::parse(r#"{"a":{"message":"x"},"A":{"message":"y"}}"#)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn dollar_edge_cases() {
        let m = |text: &str| Message {
            text: text.into(),
            placeholders: BTreeMap::new(),
        };
        assert_eq!(expand_message(&m("price: $5"), &["x".into()]), "price: ");
        assert_eq!(expand_message(&m("cost $$5"), &[]), "cost $5");
        assert_eq!(expand_message(&m("trailing $"), &[]), "trailing $");
        assert_eq!(expand_message(&m("$unknown$ here"), &[]), " here");
        assert_eq!(expand_message(&m("a $ b"), &[]), "a $ b");
    }

    #[test]
    fn locale_fallback_chain() {
        let l = locales(&[
            ("en", r#"{"x":{"message":"en"},"y":{"message":"en-y"}}"#),
            ("en_GB", r#"{"x":{"message":"gb"}}"#),
            ("fr", r#"{"x":{"message":"fr"}}"#),
        ]);
        let gb = I18n::load(&l, "fr", "en-GB", "").unwrap();
        assert_eq!(gb.get_message("x", &[]), "gb");
        assert_eq!(gb.get_message("y", &[]), "en-y");
        let us = I18n::load(&l, "fr", "en-US", "").unwrap();
        assert_eq!(us.get_message("x", &[]), "en");
        let ja = I18n::load(&l, "fr", "ja", "").unwrap();
        assert_eq!(ja.get_message("x", &[]), "fr");
    }
}
