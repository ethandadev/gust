//! Script collection: which scripts of a document run, in what order, and which are refused.
//!
//! The HTML spec orders classic scripts as follows, and this module reproduces it for a
//! document that has already been parsed:
//!
//! 1. parser-blocking scripts (inline, or external without `async` or `defer`) in document order;
//! 2. `defer` classic scripts and module scripts without `async`, in document order;
//! 3. `async` scripts (classic and module). The spec lets them run as soon as they are
//!    fetched; with all bytes already in hand they run last, in document order.
//!
//! Before a script is queued the document's Content-Security-Policy is applied: inline
//! scripts need a nonce, hash or `'unsafe-inline'`, external scripts a nonce, integrity
//! hash, source match or `'strict-dynamic'` trust. Refused scripts become a page error and
//! never reach the browser process, so nothing is fetched for them.

use crate::csp::{Policies, ScriptRequest};
use crate::dom::{CrossOrigin, PageScript, ScriptElement};
use crate::sri::IntegrityMetadata;
use crate::url::Url;

/// When a script runs relative to the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Blocking,
    Deferred,
    Async,
}

/// What the loader remembers about a queued script besides its [`PageScript`].
#[derive(Clone, Debug)]
pub struct ScriptMeta {
    pub phase: Phase,
    pub integrity: IntegrityMetadata,
    pub nonce: Option<String>,
    pub crossorigin: Option<CrossOrigin>,
    pub position: usize,
    /// The URL the script was resolved to before fetching, when it is external.
    pub url: Option<Url>,
}

pub struct Plan {
    pub scripts: Vec<(PageScript, ScriptMeta)>,
    pub errors: Vec<String>,
}

const MAX_INLINE_MODULE_BYTES: usize = 256 * 1024;

/// Applies the policy to the document's script elements and orders them.
pub fn plan(elements: Vec<ScriptElement>, policies: &Policies, base: Option<&Url>) -> Plan {
    let mut scripts = Vec::new();
    let mut errors = Vec::new();
    for element in elements {
        let integrity = element
            .integrity
            .as_deref()
            .map(IntegrityMetadata::parse)
            .unwrap_or_default();
        let nonce = element.nonce.clone();
        match &element.src {
            None => {
                if let Err(violation) = policies.check_inline_script(
                    nonce.as_deref(),
                    &element.text,
                    Some(element.position),
                ) {
                    errors.push(violation.to_string());
                    continue;
                }
                if element.module && element.text.len() > MAX_INLINE_MODULE_BYTES {
                    errors.push("Inline module script exceeds the renderer limit".into());
                    continue;
                }
                let (script, phase) = if element.module {
                    (
                        PageScript::Module {
                            input: element.text.clone(),
                            inline: true,
                            key: None,
                        },
                        if element.is_async {
                            Phase::Async
                        } else {
                            Phase::Deferred
                        },
                    )
                } else {
                    (PageScript::Inline(element.text.clone()), Phase::Blocking)
                };
                scripts.push((
                    script,
                    ScriptMeta {
                        phase,
                        integrity,
                        nonce,
                        crossorigin: element.crossorigin,
                        position: element.position,
                        url: None,
                    },
                ));
            }
            Some(src) => {
                let resolved = match base {
                    Some(base) => match base.resolve(src) {
                        Some(url) => Some(url),
                        None => {
                            errors.push(format!("Refused to load the script '{src}': invalid URL"));
                            continue;
                        }
                    },
                    None => Url::parse(src),
                };
                if let Some(url) = &resolved {
                    // A cross-origin resource with integrity metadata must be fetched with CORS.
                    let cross_origin = base.is_some_and(|base| base.origin() != url.origin());
                    if cross_origin && !integrity.is_empty() && element.crossorigin.is_none() {
                        errors.push(format!(
                            "Refused to load the script '{}': it has an 'integrity' attribute but \
                             is cross-origin and was not requested with CORS (add crossorigin)",
                            url.serialize()
                        ));
                        continue;
                    }
                    let request = ScriptRequest {
                        url,
                        nonce: nonce.as_deref(),
                        integrity: &integrity,
                        parser_inserted: true,
                        after_redirect: false,
                    };
                    if let Err(violation) =
                        policies.check_script_request(&request, Some(element.position))
                    {
                        errors.push(format!("{} ({})", violation, url.serialize()));
                        continue;
                    }
                } else if !policies.is_empty() {
                    errors.push(format!(
                        "Refused to load the script '{src}': its URL cannot be checked against \
                         the Content Security Policy"
                    ));
                    continue;
                }
                let text = resolved
                    .as_ref()
                    .map_or_else(|| src.clone(), Url::serialize);
                let (script, phase) = if element.module {
                    (
                        PageScript::Module {
                            input: text,
                            inline: false,
                            key: None,
                        },
                        if element.is_async {
                            Phase::Async
                        } else {
                            Phase::Deferred
                        },
                    )
                } else {
                    let phase = if element.is_async {
                        Phase::Async
                    } else if element.defer {
                        Phase::Deferred
                    } else {
                        Phase::Blocking
                    };
                    (
                        PageScript::External {
                            src: text,
                            source: None,
                            resolved_url: None,
                        },
                        phase,
                    )
                };
                scripts.push((
                    script,
                    ScriptMeta {
                        phase,
                        integrity,
                        nonce,
                        crossorigin: element.crossorigin,
                        position: element.position,
                        url: resolved,
                    },
                ));
            }
        }
    }
    Plan { scripts, errors }
}

/// The text of the error for an `integrity` mismatch.
pub fn integrity_error(url: &str, body: &[u8]) -> String {
    use crate::sri::{base64_encode, sha256};
    format!(
        "Failed to find a valid digest in the 'integrity' attribute for resource '{url}' with \
         computed SHA-256 integrity '{}'. The resource has been blocked.",
        base64_encode(&sha256(body))
    )
}
