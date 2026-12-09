//! `gust report <https-url>`: loads a page the way the browser does, with its response headers,
//! cookies and Content-Security-Policy, runs its classic scripts and prints what happened as one
//! JSON object on stdout.
//!
//! `gust screenshot` and `gust measure` take a saved HTML file, which has no response headers, so
//! they cannot apply a header Content-Security-Policy or send cookies. This command exists so a
//! page's *policy* outcome can be told apart from its *script* outcome: a script that the policy
//! refused is listed under `policy_errors`, one that ran and threw under `script_errors`, and
//! `scripts_blocked_by_policy` says how many scripts never ran for policy reasons.
//!
//! Limits: module scripts (`type=module`) are counted but not run here, because loading a module
//! graph is done by the browser process; stylesheets are not fetched.

use gust_net::{fetch, net, useragent};
use gust_render as render;

pub(crate) fn run(url: &str) -> Result<(), String> {
    let response = net::browse(url)?;
    let context = render::SecurityContext {
        url: response.url.clone(),
        csp: response.csp.clone(),
        user_agent: useragent::user_agent_for(&response.url),
        cookies: net::document_cookie(&response.url),
    };
    let mut document =
        render::RenderDocument::prepare_in(&response.body, !response.restricts_scripts, &context)?;

    let wanted: Vec<(usize, String, Option<render::CrossOrigin>)> = document
        .external_script_fetches()
        .map(|script| (script.slot, script.url.to_owned(), script.cors))
        .collect();
    let modules = document.module_requests().count();
    let mut fetch_errors = Vec::new();
    let mut fetched = 0;
    for (slot, src, cors) in &wanted {
        let result = match cors {
            None => net::fetch_browser_module(&response.url, src),
            Some(mode) => fetch::fetch_script(
                &response.url,
                src,
                matches!(mode, render::CrossOrigin::UseCredentials),
            )
            .map_err(String::from),
        };
        match result {
            Ok((resolved, source)) => {
                document.provide_script(*slot, &source);
                document.provide_script_url(*slot, &resolved);
                fetched += 1;
            }
            Err(error) => fetch_errors.push(format!("{src}: {error}")),
        }
    }
    document.run_scripts();

    let (policy, script): (Vec<&String>, Vec<&String>) = document
        .script_errors()
        .iter()
        .partition(|error| is_policy_error(error));
    let fields = [
        ("url", string(url)),
        ("final_url", string(&response.url)),
        ("status", response.status.to_string()),
        ("scripts_allowed", (!response.restricts_scripts).to_string()),
        ("csp", string(&response.csp)),
        ("external_scripts", wanted.len().to_string()),
        ("external_scripts_fetched", fetched.to_string()),
        ("module_scripts_not_run", modules.to_string()),
        ("scripts_blocked_by_policy", policy.len().to_string()),
        ("fetch_errors", list(fetch_errors.iter())),
        ("policy_errors", list(policy.into_iter())),
        ("script_errors", list(script.into_iter())),
    ];
    let body = fields
        .iter()
        .map(|(name, value)| format!("\"{name}\":{value}"))
        .collect::<Vec<_>>()
        .join(",");
    println!("{{{body}}}");
    Ok(())
}

/// Messages the loader and the Content Security Policy produce when a script is refused.
fn is_policy_error(message: &str) -> bool {
    message.starts_with("Refused to ")
        || message.starts_with("Failed to find a valid digest")
        || message.contains("exceeds the renderer's size budget")
}

fn list<'a>(items: impl Iterator<Item = &'a String>) -> String {
    let items: Vec<String> = items.take(20).map(|item| string(item)).collect();
    format!("[{}]", items.join(","))
}

fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_escape_quotes_and_control_characters() {
        assert_eq!(string("a\"b\\c\n\u{1}"), "\"a\\\"b\\\\c\\n\\u0001\"");
    }

    #[test]
    fn policy_refusals_are_told_apart_from_script_errors() {
        assert!(is_policy_error(
            "Refused to execute inline script because it violates the Content Security Policy"
        ));
        assert!(is_policy_error(
            "Failed to find a valid digest in the 'integrity' attribute"
        ));
        assert!(!is_policy_error("TypeError: x is not a function"));
    }
}
