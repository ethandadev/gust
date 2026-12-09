//! Content script injection planning and the dynamic script registry
//! (`scripting.registerContentScripts` and friends).
//!
//! `plan` answers one question: for this frame, which scripts and styles run at
//! which phase and in which world? It is a pure function of the declared scripts,
//! the frame description and the extension's access, so the navigation layer can
//! call it at frame-commit time and hand the result to the JS/DOM layers.
//!
//! Ordering contract, per phase (`document_start`, `document_end`, `document_idle`):
//! scripts keep declaration order (static manifest scripts first, then registered
//! ones in registration order); within a phase every matching script's CSS is
//! inserted before any of that phase's JavaScript runs. See [`InjectionPlan::steps`].

use std::collections::BTreeMap;

use super::json::Json;
use super::manifest::{
    normalize_ext_path, parse_content_script, ContentScript, Flavor, RunAt, World,
};
use super::match_patterns::{parse_url, GlobSet, UrlParts};

pub const MAX_DYNAMIC_SCRIPTS: usize = 1024;
pub const MAX_SCRIPT_ID_CHARS: usize = 128;

/// What the navigation layer knows about a frame when its document commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    /// Document URL (`about:blank` and `about:srcdoc` for those frames).
    pub url: String,
    pub is_top_frame: bool,
    /// URL of the document that created this frame or opened this window. Only
    /// consulted for `about:`, `data:` and `blob:` documents.
    pub initiator_url: Option<String>,
    pub is_private: bool,
}

impl FrameInfo {
    pub fn top(url: &str) -> FrameInfo {
        FrameInfo {
            url: url.to_string(),
            is_top_frame: true,
            initiator_url: None,
            is_private: false,
        }
    }
    pub fn child(url: &str, parent_url: &str) -> FrameInfo {
        FrameInfo {
            url: url.to_string(),
            is_top_frame: false,
            initiator_url: Some(parent_url.to_string()),
            is_private: false,
        }
    }
}

/// Per-extension conditions that are not part of the script declarations.
pub struct PlanContext<'a> {
    /// May the extension touch this URL at all (host permissions, user site access, `activeTab`)?
    pub host_access: &'a dyn Fn(&UrlParts) -> bool,
    /// The user enabled "Allow access to file URLs" for the extension.
    pub file_access: bool,
    /// The extension may run in private windows.
    pub allowed_in_private: bool,
}

impl PlanContext<'static> {
    /// Everything allowed except private windows and file URLs; handy for tests.
    pub fn permissive() -> PlanContext<'static> {
        PlanContext {
            host_access: &|_| true,
            file_access: false,
            allowed_in_private: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection {
    /// Position of the script in the list passed to [`plan`].
    pub script_index: usize,
    /// Set for registered scripts.
    pub script_id: Option<String>,
    pub world: World,
    pub css: Vec<String>,
    pub js: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    InsertCss,
    ExecuteJs,
}

/// One concrete action for the DOM/JS layers, already in execution order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    pub world: World,
    /// Extension-relative path.
    pub file: String,
    pub script_index: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InjectionPlan {
    pub document_start: Vec<Injection>,
    pub document_end: Vec<Injection>,
    pub document_idle: Vec<Injection>,
}

impl InjectionPlan {
    pub fn is_empty(&self) -> bool {
        self.document_start.is_empty()
            && self.document_end.is_empty()
            && self.document_idle.is_empty()
    }

    pub fn phase(&self, run_at: RunAt) -> &[Injection] {
        match run_at {
            RunAt::DocumentStart => &self.document_start,
            RunAt::DocumentEnd => &self.document_end,
            RunAt::DocumentIdle => &self.document_idle,
        }
    }

    /// All CSS insertions of the phase, then all script executions, each in declaration order.
    pub fn steps(&self, run_at: RunAt) -> Vec<Step> {
        let phase = self.phase(run_at);
        let mut steps = Vec::new();
        for inj in phase {
            for file in &inj.css {
                steps.push(Step {
                    kind: StepKind::InsertCss,
                    world: inj.world,
                    file: file.clone(),
                    script_index: inj.script_index,
                });
            }
        }
        for inj in phase {
            for file in &inj.js {
                steps.push(Step {
                    kind: StepKind::ExecuteJs,
                    world: inj.world,
                    file: file.clone(),
                    script_index: inj.script_index,
                });
            }
        }
        steps
    }

    /// Every file the plan touches, deduplicated, for prefetching.
    pub fn files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for run_at in [
            RunAt::DocumentStart,
            RunAt::DocumentEnd,
            RunAt::DocumentIdle,
        ] {
            for inj in self.phase(run_at) {
                for f in inj.css.iter().chain(inj.js.iter()) {
                    if !out.contains(f) {
                        out.push(f.clone());
                    }
                }
            }
        }
        out
    }
}

/// Which URL a script is matched against for this frame, if any.
fn effective_match_url(
    script: &ContentScript,
    frame: &UrlParts,
    initiator: Option<&UrlParts>,
) -> Option<UrlParts> {
    if frame.is_hierarchical() {
        return Some(frame.clone());
    }
    let is_about_blank_like = frame.scheme == "about"
        && (frame.path_and_query == "blank" || frame.path_and_query == "srcdoc");
    let allowed =
        script.match_origin_as_fallback || (script.match_about_blank && is_about_blank_like);
    if !allowed {
        return None;
    }
    initiator.filter(|u| u.is_hierarchical()).cloned()
}

pub fn script_matches(script: &ContentScript, url: &UrlParts) -> bool {
    if !script.matches.iter().any(|p| p.matches(url)) {
        return false;
    }
    if script.exclude_matches.iter().any(|p| p.matches(url)) {
        return false;
    }
    if !script.include_globs.is_empty() && !GlobSet::new(&script.include_globs).any_match(&url.spec)
    {
        return false;
    }
    if !script.exclude_globs.is_empty() && GlobSet::new(&script.exclude_globs).any_match(&url.spec)
    {
        return false;
    }
    true
}

/// Decide what runs in `frame`.
pub fn plan<'a, I>(scripts: I, frame: &FrameInfo, ctx: &PlanContext<'_>) -> InjectionPlan
where
    I: IntoIterator<Item = &'a ContentScript>,
{
    let mut result = InjectionPlan::default();
    if frame.is_private && !ctx.allowed_in_private {
        return result;
    }
    let Some(frame_url) = parse_url(&frame.url) else {
        return result;
    };
    let initiator = frame.initiator_url.as_deref().and_then(parse_url);

    for (index, script) in scripts.into_iter().enumerate() {
        if !frame.is_top_frame && !script.all_frames {
            continue;
        }
        let Some(url) = effective_match_url(script, &frame_url, initiator.as_ref()) else {
            continue;
        };
        if url.scheme == "file" && !ctx.file_access {
            continue;
        }
        if !script_matches(script, &url) || !(ctx.host_access)(&url) {
            continue;
        }
        let injection = Injection {
            script_index: index,
            script_id: script.id.clone(),
            world: script.world,
            css: script.css.clone(),
            js: script.js.clone(),
        };
        match script.run_at {
            RunAt::DocumentStart => result.document_start.push(injection),
            RunAt::DocumentEnd => result.document_end.push(injection),
            RunAt::DocumentIdle => result.document_idle.push(injection),
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Dynamic registry
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptingError(pub String);

impl std::fmt::Display for ScriptingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScriptingError {}

fn serr<T>(message: impl Into<String>) -> Result<T, ScriptingError> {
    Err(ScriptingError(message.into()))
}

const API_KEYS: [(&str, &str); 8] = [
    ("matches", "matches"),
    ("excludeMatches", "exclude_matches"),
    ("js", "js"),
    ("css", "css"),
    ("allFrames", "all_frames"),
    ("matchOriginAsFallback", "match_origin_as_fallback"),
    ("runAt", "run_at"),
    ("world", "world"),
];

fn valid_script_id(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= MAX_SCRIPT_ID_CHARS && !id.starts_with('_')
}

/// Translate a `RegisteredContentScript` object to the manifest representation and parse it.
fn script_from_api(
    value: &Json,
    flavor: Flavor,
    existing: Option<&ContentScript>,
) -> Result<ContentScript, ScriptingError> {
    let Some(obj) = value.as_object() else {
        return serr("Invalid script: expected an object");
    };
    let id = match obj.get("id").and_then(Json::as_str) {
        Some(id) if valid_script_id(id) => id.to_string(),
        Some(id) => return serr(format!("Invalid id '{id}': ids must be non-empty, at most {MAX_SCRIPT_ID_CHARS} characters, and not start with '_'")),
        None => return serr("Invalid script: missing string 'id'"),
    };
    let mut manifest_form: BTreeMap<String, Json> =
        existing.map(script_to_manifest_object).unwrap_or_default();
    for key in obj.keys() {
        if key != "id"
            && key != "persistAcrossSessions"
            && !API_KEYS.iter().any(|(api, _)| api == key)
        {
            return serr(format!("Unexpected property '{key}' in script '{id}'"));
        }
    }
    for (api, manifest_key) in API_KEYS {
        if let Some(v) = obj.get(api) {
            manifest_form.insert(manifest_key.to_string(), v.clone());
        }
    }
    let mut script = parse_content_script(&manifest_form, &format!("script '{id}'"), flavor)
        .map_err(|e| ScriptingError(format!("{}: {}", e.field, e.message)))?;
    script.id = Some(id);
    Ok(script)
}

fn script_to_manifest_object(script: &ContentScript) -> BTreeMap<String, Json> {
    let strings = |items: &[String]| Json::Arr(items.iter().map(|s| Json::str(s)).collect());
    let patterns = |items: &[super::match_patterns::MatchPattern]| {
        Json::Arr(items.iter().map(|p| Json::str(p.as_str())).collect())
    };
    let mut m = BTreeMap::new();
    m.insert("matches".into(), patterns(&script.matches));
    m.insert("exclude_matches".into(), patterns(&script.exclude_matches));
    m.insert("js".into(), strings(&script.js));
    m.insert("css".into(), strings(&script.css));
    m.insert("all_frames".into(), Json::Bool(script.all_frames));
    m.insert(
        "match_origin_as_fallback".into(),
        Json::Bool(script.match_origin_as_fallback),
    );
    m.insert("run_at".into(), Json::str(script.run_at.as_str()));
    m.insert(
        "world".into(),
        Json::str(match script.world {
            World::Isolated => "ISOLATED",
            World::Main => "MAIN",
        }),
    );
    m
}

/// Scripts registered at runtime. Operations are atomic: on error nothing changes.
#[derive(Clone, Debug, Default)]
pub struct ScriptRegistry {
    scripts: Vec<ContentScript>,
    persistent: Vec<bool>,
}

impl ScriptRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn scripts(&self) -> &[ContentScript] {
        &self.scripts
    }

    pub fn len(&self) -> usize {
        self.scripts.len()
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.scripts
            .iter()
            .position(|s| s.id.as_deref() == Some(id))
    }

    /// `scripting.registerContentScripts(scripts)`.
    pub fn register(&mut self, scripts: &Json, flavor: Flavor) -> Result<(), ScriptingError> {
        let Some(list) = scripts.as_array() else {
            return serr("Invalid argument: expected an array of scripts");
        };
        if self.scripts.len() + list.len() > MAX_DYNAMIC_SCRIPTS {
            return serr(format!(
                "Too many registered scripts (limit {MAX_DYNAMIC_SCRIPTS})"
            ));
        }
        let mut staged: Vec<(ContentScript, bool)> = Vec::new();
        for item in list {
            let script = script_from_api(item, flavor, None)?;
            let id = script.id.clone().unwrap_or_default();
            if script.js.is_empty() && script.css.is_empty() {
                return serr(format!(
                    "Script '{id}' must specify at least one of 'js' or 'css'"
                ));
            }
            if self.position(&id).is_some()
                || staged.iter().any(|(s, _)| s.id.as_deref() == Some(&id))
            {
                return serr(format!("Duplicate script ID '{id}'"));
            }
            let persist = item
                .get("persistAcrossSessions")
                .and_then(Json::as_bool)
                .unwrap_or(true);
            staged.push((script, persist));
        }
        for (script, persist) in staged {
            self.scripts.push(script);
            self.persistent.push(persist);
        }
        Ok(())
    }

    /// `scripting.updateContentScripts(scripts)`: provided fields replace existing ones.
    pub fn update(&mut self, updates: &Json, flavor: Flavor) -> Result<(), ScriptingError> {
        let Some(list) = updates.as_array() else {
            return serr("Invalid argument: expected an array of scripts");
        };
        let mut staged: Vec<(usize, ContentScript, Option<bool>)> = Vec::new();
        for item in list {
            let id = item.get("id").and_then(Json::as_str).unwrap_or("");
            let Some(index) = self.position(id) else {
                return serr(format!(
                    "Content script with ID '{id}' does not exist or is not fully registered"
                ));
            };
            let script = script_from_api(item, flavor, Some(&self.scripts[index]))?;
            let persist = item.get("persistAcrossSessions").and_then(Json::as_bool);
            staged.push((index, script, persist));
        }
        for (index, script, persist) in staged {
            self.scripts[index] = script;
            if let Some(p) = persist {
                self.persistent[index] = p;
            }
        }
        Ok(())
    }

    /// `scripting.unregisterContentScripts({ids})`; `None` removes everything.
    pub fn unregister(&mut self, ids: Option<&[String]>) -> Result<(), ScriptingError> {
        match ids {
            None => {
                self.scripts.clear();
                self.persistent.clear();
            }
            Some(ids) => {
                for id in ids {
                    if self.position(id).is_none() {
                        return serr(format!("Nonexistent script ID '{id}'"));
                    }
                }
                for id in ids {
                    if let Some(i) = self.position(id) {
                        self.scripts.remove(i);
                        self.persistent.remove(i);
                    }
                }
            }
        }
        Ok(())
    }

    /// `scripting.getRegisteredContentScripts({ids})`.
    pub fn get(&self, ids: Option<&[String]>) -> Vec<&ContentScript> {
        self.scripts
            .iter()
            .filter(|s| ids.is_none_or(|ids| s.id.as_ref().is_some_and(|id| ids.contains(id))))
            .collect()
    }

    /// Scripts to restore on the next browser session.
    pub fn persistent_scripts(&self) -> Vec<&ContentScript> {
        self.scripts
            .iter()
            .zip(&self.persistent)
            .filter(|(_, p)| **p)
            .map(|(s, _)| s)
            .collect()
    }

    /// Drop everything that was not registered with `persistAcrossSessions`.
    pub fn end_session(&mut self) {
        let keep: Vec<bool> = self.persistent.clone();
        let mut flags = keep.iter();
        self.scripts.retain(|_| *flags.next().unwrap_or(&false));
        self.persistent.retain(|p| *p);
    }
}

/// Validate a path given to `scripting.executeScript({files})` / `insertCSS`.
pub fn validate_script_file(path: &str) -> Result<String, ScriptingError> {
    normalize_ext_path(path).map_err(|m| ScriptingError(format!("Invalid file '{path}': {m}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::json;
    use crate::ext::manifest::Manifest;

    fn scripts(json_scripts: &str) -> Vec<ContentScript> {
        let text = format!(
            r#"{{"manifest_version":3,"name":"t","version":"1","content_scripts":{json_scripts}}}"#
        );
        Manifest::parse_str(&text).unwrap().content_scripts
    }

    fn run(scripts: &[ContentScript], frame: &FrameInfo) -> InjectionPlan {
        plan(scripts, frame, &PlanContext::permissive())
    }

    fn files(plan: &InjectionPlan, run_at: RunAt) -> Vec<String> {
        plan.phase(run_at)
            .iter()
            .flat_map(|i| i.js.iter().chain(i.css.iter()).cloned())
            .collect()
    }

    #[test]
    fn basic_match_and_phases() {
        let s = scripts(
            r#"[
            {"matches":["https://*.a.com/*"],"js":["start.js"],"run_at":"document_start"},
            {"matches":["https://*.a.com/*"],"js":["end.js"],"run_at":"document_end"},
            {"matches":["https://*.a.com/*"],"js":["idle.js"]},
            {"matches":["https://other.com/*"],"js":["other.js"]}]"#,
        );
        let plan = run(&s, &FrameInfo::top("https://www.a.com/x"));
        assert_eq!(files(&plan, RunAt::DocumentStart), ["start.js"]);
        assert_eq!(files(&plan, RunAt::DocumentEnd), ["end.js"]);
        assert_eq!(files(&plan, RunAt::DocumentIdle), ["idle.js"]);
        assert_eq!(plan.document_idle[0].script_index, 2);
        assert!(run(&s, &FrameInfo::top("https://nomatch.org/")).is_empty());
        assert!(run(&s, &FrameInfo::top("garbage")).is_empty());
    }

    #[test]
    fn declaration_order_within_a_phase() {
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"js":["a.js","b.js"]},{"matches":["<all_urls>"],"js":["c.js"]},{"matches":["https://x.com/*"],"js":["d.js"]}]"#,
        );
        let plan = run(&s, &FrameInfo::top("https://x.com/"));
        assert_eq!(
            files(&plan, RunAt::DocumentIdle),
            ["a.js", "b.js", "c.js", "d.js"]
        );
        assert_eq!(plan.files(), ["a.js", "b.js", "c.js", "d.js"]);
    }

    #[test]
    fn css_runs_before_js_in_each_phase() {
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"js":["a.js"],"css":["a.css"]},{"matches":["<all_urls>"],"css":["b.css"],"js":["b.js"]}]"#,
        );
        let plan = run(&s, &FrameInfo::top("https://x.com/"));
        let steps = plan.steps(RunAt::DocumentIdle);
        let order: Vec<(StepKind, &str)> =
            steps.iter().map(|s| (s.kind, s.file.as_str())).collect();
        assert_eq!(
            order,
            [
                (StepKind::InsertCss, "a.css"),
                (StepKind::InsertCss, "b.css"),
                (StepKind::ExecuteJs, "a.js"),
                (StepKind::ExecuteJs, "b.js")
            ]
        );
        assert!(plan.steps(RunAt::DocumentStart).is_empty());
    }

    #[test]
    fn worlds_are_preserved() {
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"js":["iso.js"]},{"matches":["<all_urls>"],"js":["main.js"],"world":"MAIN","run_at":"document_start"}]"#,
        );
        let plan = run(&s, &FrameInfo::top("https://x.com/"));
        assert_eq!(plan.document_start[0].world, World::Main);
        assert_eq!(plan.document_idle[0].world, World::Isolated);
        assert_eq!(plan.steps(RunAt::DocumentStart)[0].world, World::Main);
    }

    #[test]
    fn exclude_matches_and_globs() {
        let s = scripts(
            r#"[{"matches":["https://a.com/*"],"exclude_matches":["https://a.com/private/*"],"js":["x.js"]},
                {"matches":["https://a.com/*"],"include_globs":["*://a.com/*article*"],"js":["inc.js"]},
                {"matches":["https://a.com/*"],"exclude_globs":["*?debug=1*"],"js":["exc.js"]}]"#,
        );
        let at = |url: &str| run(&s, &FrameInfo::top(url)).files();
        assert_eq!(at("https://a.com/x"), ["x.js", "exc.js"]);
        assert_eq!(at("https://a.com/private/x"), ["exc.js"]);
        assert_eq!(at("https://a.com/article/1"), ["x.js", "inc.js", "exc.js"]);
        assert_eq!(at("https://a.com/x?debug=1"), ["x.js"]);
        assert!(at("https://b.com/article").is_empty());
    }

    #[test]
    fn all_frames_flag() {
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"js":["top.js"]},{"matches":["<all_urls>"],"js":["all.js"],"all_frames":true}]"#,
        );
        let child = FrameInfo::child("https://ads.com/f", "https://a.com/");
        assert_eq!(run(&s, &child).files(), ["all.js"]);
        assert_eq!(
            run(&s, &FrameInfo::top("https://a.com/")).files(),
            ["top.js", "all.js"]
        );
    }

    #[test]
    fn frame_url_is_what_gets_matched() {
        let s = scripts(r#"[{"matches":["https://a.com/*"],"js":["x.js"],"all_frames":true}]"#);
        // An a.com page embedding a foreign frame: the foreign frame does not match.
        assert!(run(&s, &FrameInfo::child("https://evil.com/", "https://a.com/")).is_empty());
        // A foreign page embedding an a.com frame: the frame matches.
        assert_eq!(
            run(
                &s,
                &FrameInfo::child("https://a.com/frame", "https://evil.com/")
            )
            .files(),
            ["x.js"]
        );
    }

    #[test]
    fn about_blank_frames() {
        let plain = scripts(r#"[{"matches":["https://a.com/*"],"js":["x.js"],"all_frames":true}]"#);
        let blank = scripts(
            r#"[{"matches":["https://a.com/*"],"js":["x.js"],"all_frames":true,"match_about_blank":true}]"#,
        );
        let frame = FrameInfo::child("about:blank", "https://a.com/page");
        assert!(run(&plain, &frame).is_empty());
        assert_eq!(run(&blank, &frame).files(), ["x.js"]);
        // The initiator, not the frame, decides.
        assert!(run(&blank, &FrameInfo::child("about:blank", "https://b.com/")).is_empty());
        assert_eq!(
            run(&blank, &FrameInfo::child("about:srcdoc", "https://a.com/")).files(),
            ["x.js"]
        );
        // match_about_blank does not extend to data: URLs.
        assert!(run(
            &blank,
            &FrameInfo::child("data:text/html,hi", "https://a.com/")
        )
        .is_empty());
        // No initiator, no match.
        let orphan = FrameInfo {
            url: "about:blank".into(),
            is_top_frame: true,
            initiator_url: None,
            is_private: false,
        };
        assert!(run(&blank, &orphan).is_empty());
    }

    #[test]
    fn match_origin_as_fallback_covers_opaque_urls() {
        let s = scripts(
            r#"[{"matches":["https://a.com/*"],"js":["x.js"],"all_frames":true,"match_origin_as_fallback":true}]"#,
        );
        for url in [
            "about:blank",
            "data:text/html,hi",
            "blob:https://a.com/uuid",
            "about:srcdoc",
        ] {
            assert_eq!(
                run(&s, &FrameInfo::child(url, "https://a.com/p")).files(),
                ["x.js"],
                "{url}"
            );
            assert!(
                run(&s, &FrameInfo::child(url, "https://b.com/p")).is_empty(),
                "{url}"
            );
        }
        // Initiator that is itself opaque never matches.
        assert!(run(&s, &FrameInfo::child("about:blank", "about:blank")).is_empty());
        // A normal URL ignores the fallback and matches on its own.
        assert!(run(&s, &FrameInfo::child("https://c.com/", "https://a.com/")).is_empty());
    }

    #[test]
    fn javascript_and_other_schemes_never_match() {
        let s = scripts(r#"[{"matches":["<all_urls>"],"js":["x.js"],"all_frames":true}]"#);
        for url in [
            "javascript:alert(1)",
            "chrome://settings",
            "view-source:https://a.com/",
            "about:config",
        ] {
            assert!(run(&s, &FrameInfo::top(url)).is_empty(), "{url}");
        }
    }

    #[test]
    fn file_urls_need_user_opt_in() {
        let s = scripts(r#"[{"matches":["file:///*"],"js":["x.js"]}]"#);
        let frame = FrameInfo::top("file:///Users/me/a.html");
        assert!(run(&s, &frame).is_empty());
        let ctx = PlanContext {
            host_access: &|_| true,
            file_access: true,
            allowed_in_private: false,
        };
        assert_eq!(plan(&s, &frame, &ctx).files(), ["x.js"]);
    }

    #[test]
    fn private_windows_need_opt_in() {
        let s = scripts(r#"[{"matches":["<all_urls>"],"js":["x.js"]}]"#);
        let mut frame = FrameInfo::top("https://a.com/");
        frame.is_private = true;
        assert!(run(&s, &frame).is_empty());
        let ctx = PlanContext {
            host_access: &|_| true,
            file_access: false,
            allowed_in_private: true,
        };
        assert_eq!(plan(&s, &frame, &ctx).files(), ["x.js"]);
    }

    #[test]
    fn host_access_gate_applies_to_the_matched_url() {
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"js":["x.js"],"all_frames":true,"match_about_blank":true}]"#,
        );
        let only_a = |u: &UrlParts| u.host == "a.com";
        let ctx = PlanContext {
            host_access: &only_a,
            file_access: false,
            allowed_in_private: false,
        };
        assert_eq!(
            plan(&s, &FrameInfo::top("https://a.com/"), &ctx).files(),
            ["x.js"]
        );
        assert!(plan(&s, &FrameInfo::top("https://b.com/"), &ctx).is_empty());
        // about:blank is gated on the initiator's host.
        assert_eq!(
            plan(&s, &FrameInfo::child("about:blank", "https://a.com/"), &ctx).files(),
            ["x.js"]
        );
        assert!(plan(&s, &FrameInfo::child("about:blank", "https://b.com/"), &ctx).is_empty());
    }

    #[test]
    fn empty_script_list_and_plan_helpers() {
        let none: Vec<ContentScript> = vec![];
        assert!(run(&none, &FrameInfo::top("https://a.com/")).is_empty());
        let s = scripts(
            r#"[{"matches":["<all_urls>"],"css":["a.css"],"js":["a.js"]},{"matches":["<all_urls>"],"css":["a.css"]}]"#,
        );
        assert_eq!(
            run(&s, &FrameInfo::top("https://a.com/")).files(),
            ["a.css", "a.js"]
        );
    }

    // ---- Registry -----------------------------------------------------------------

    fn reg_json(text: &str) -> Json {
        json::parse(text, json::Limits::DEFAULT).unwrap()
    }

    #[test]
    fn register_get_unregister() {
        let mut reg = ScriptRegistry::new();
        reg.register(
            &reg_json(r#"[{"id":"a","matches":["https://a.com/*"],"js":["a.js"],"runAt":"document_start","allFrames":true},
                         {"id":"b","matches":["<all_urls>"],"css":["b.css"],"persistAcrossSessions":false}]"#),
            Flavor::Chrome,
        )
        .unwrap();
        assert_eq!(reg.len(), 2);
        let a = reg.get(Some(&["a".to_string()]));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].run_at, RunAt::DocumentStart);
        assert!(a[0].all_frames);
        assert_eq!(reg.get(None).len(), 2);
        assert_eq!(reg.persistent_scripts().len(), 1);

        // Registered scripts participate in planning after static ones.
        let plan = run(reg.scripts(), &FrameInfo::top("https://a.com/"));
        assert_eq!(plan.document_start[0].script_id.as_deref(), Some("a"));
        assert_eq!(plan.document_idle[0].script_id.as_deref(), Some("b"));

        reg.unregister(Some(&["a".to_string()])).unwrap();
        assert_eq!(reg.len(), 1);
        reg.unregister(None).unwrap();
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn register_is_atomic_and_validated() {
        let mut reg = ScriptRegistry::new();
        let ok = r#"{"id":"a","matches":["<all_urls>"],"js":["a.js"]}"#;
        reg.register(&reg_json(&format!("[{ok}]")), Flavor::Chrome)
            .unwrap();
        // Duplicate against existing: nothing from the batch is added.
        let err = reg
            .register(
                &reg_json(&format!(
                    r#"[{{"id":"new","matches":["<all_urls>"],"js":["n.js"]}},{ok}]"#
                )),
                Flavor::Chrome,
            )
            .unwrap_err();
        assert!(err.0.contains("Duplicate script ID 'a'"));
        assert_eq!(reg.len(), 1);
        // Duplicate within the batch.
        let dup = r#"[{"id":"x","matches":["<all_urls>"],"js":["a.js"]},{"id":"x","matches":["<all_urls>"],"js":["a.js"]}]"#;
        assert!(reg.register(&reg_json(dup), Flavor::Chrome).is_err());
        assert_eq!(reg.len(), 1);

        for (bad, needle) in [
            (
                r#"[{"matches":["<all_urls>"],"js":["a.js"]}]"#,
                "missing string 'id'",
            ),
            (
                r#"[{"id":"_x","matches":["<all_urls>"],"js":["a.js"]}]"#,
                "Invalid id",
            ),
            (
                r#"[{"id":"","matches":["<all_urls>"],"js":["a.js"]}]"#,
                "Invalid id",
            ),
            (r#"[{"id":"y","js":["a.js"]}]"#, "matches"),
            (r#"[{"id":"y","matches":["<all_urls>"]}]"#, "at least one"),
            (
                r#"[{"id":"y","matches":["bad"],"js":["a.js"]}]"#,
                "matches[0]",
            ),
            (
                r#"[{"id":"y","matches":["<all_urls>"],"js":["../a.js"]}]"#,
                "js[0]",
            ),
            (
                r#"[{"id":"y","matches":["<all_urls>"],"js":["a.js"],"include_globs":["*"]}]"#,
                "Unexpected property",
            ),
            (
                r#"[{"id":"y","matches":["<all_urls>"],"js":["a.js"],"runAt":"later"}]"#,
                "run_at",
            ),
            (r#"{"id":"y"}"#, "array"),
            (r#"[1]"#, "expected an object"),
        ] {
            let e = reg.register(&reg_json(bad), Flavor::Chrome).unwrap_err();
            assert!(e.0.contains(needle), "{bad}: {e}");
        }
        assert_eq!(reg.len(), 1);
    }

    #[test]
    fn registry_limit() {
        let mut reg = ScriptRegistry::new();
        let items: Vec<String> = (0..MAX_DYNAMIC_SCRIPTS + 1)
            .map(|i| format!(r#"{{"id":"s{i}","matches":["<all_urls>"],"js":["a.js"]}}"#))
            .collect();
        let e = reg
            .register(&reg_json(&format!("[{}]", items.join(","))), Flavor::Chrome)
            .unwrap_err();
        assert!(e.0.contains("Too many"));
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn update_merges_fields() {
        let mut reg = ScriptRegistry::new();
        reg.register(
            &reg_json(r#"[{"id":"a","matches":["https://a.com/*"],"js":["a.js"],"runAt":"document_end","allFrames":true}]"#),
            Flavor::Chrome,
        )
        .unwrap();
        reg.update(
            &reg_json(r#"[{"id":"a","matches":["https://b.com/*"],"css":["s.css"]}]"#),
            Flavor::Chrome,
        )
        .unwrap();
        let s = &reg.scripts()[0];
        assert_eq!(s.matches[0].as_str(), "https://b.com/*");
        assert_eq!(s.js, vec!["a.js"]);
        assert_eq!(s.css, vec!["s.css"]);
        assert_eq!(s.run_at, RunAt::DocumentEnd);
        assert!(s.all_frames);
        let e = reg
            .update(&reg_json(r#"[{"id":"zzz"}]"#), Flavor::Chrome)
            .unwrap_err();
        assert!(e.0.contains("does not exist"));
        // A failing update leaves the script untouched.
        assert!(reg
            .update(
                &reg_json(r#"[{"id":"a","js":["../x.js"]}]"#),
                Flavor::Chrome
            )
            .is_err());
        assert_eq!(reg.scripts()[0].js, vec!["a.js"]);
    }

    #[test]
    fn unregister_unknown_id_changes_nothing() {
        let mut reg = ScriptRegistry::new();
        reg.register(
            &reg_json(r#"[{"id":"a","matches":["<all_urls>"],"js":["a.js"]}]"#),
            Flavor::Chrome,
        )
        .unwrap();
        let e = reg
            .unregister(Some(&["a".to_string(), "nope".to_string()]))
            .unwrap_err();
        assert!(e.0.contains("nope"));
        assert_eq!(reg.len(), 1);
    }

    #[test]
    fn end_session_drops_non_persistent() {
        let mut reg = ScriptRegistry::new();
        reg.register(
            &reg_json(r#"[{"id":"keep","matches":["<all_urls>"],"js":["a.js"]},{"id":"drop","matches":["<all_urls>"],"js":["a.js"],"persistAcrossSessions":false}]"#),
            Flavor::Chrome,
        )
        .unwrap();
        reg.end_session();
        assert_eq!(reg.scripts().len(), 1);
        assert_eq!(reg.scripts()[0].id.as_deref(), Some("keep"));
    }

    #[test]
    fn script_file_validation() {
        assert_eq!(validate_script_file("/a/b.js").unwrap(), "a/b.js");
        assert!(validate_script_file("../x.js").is_err());
        assert!(validate_script_file("https://x/y.js").is_err());
    }
}
