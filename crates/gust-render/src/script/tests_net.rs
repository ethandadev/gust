//! fetch, XMLHttpRequest, Headers/Request/Response and streams against a fake network.

use super::*;

/// Runs `body` in a page, answers every request with `respond`, runs timers and request
/// completions until nothing is left, and returns the page's `__log` joined by `|`.
fn eval_net(body: &str, respond: impl Fn(&NetRequest) -> Result<NetResponse, String>) -> String {
    let page = format!(
        "<body><p id='out'></p><script>var __log = []; (function () {{ {body} }})(); \
         function __flush() {{ document.getElementById('out').textContent = __log.join('|'); }}\
         </script></body>"
    );
    let mut document = Document::parse(page.as_bytes()).unwrap();
    let scripts = document.scripts();
    let page = PageInfo {
        url: "http://a.test/dir/page".into(),
        ..PageInfo::default()
    };
    let (mut state, errors) =
        run_with_modules(&mut document, scripts, crate::ModuleGraph::default(), page);
    assert!(errors.is_empty(), "{errors:?}");
    for _ in 0..40 {
        let requests = state.take_net_requests();
        let mut progressed = !requests.is_empty();
        for request in requests {
            let outcome = respond(&request);
            let errors = state.complete_net_request(&mut document, request.id, outcome);
            assert!(errors.is_empty(), "{errors:?}");
        }
        if state.next_timer_delay().is_some() {
            let now = Instant::now();
            for timer in &mut state.host.timers {
                timer.due = now;
            }
            progressed |= state.run_due_timers(&mut document);
        }
        if !progressed {
            break;
        }
    }
    let mut host = DocumentHost {
        document: &mut document,
        state: &mut state.host,
    };
    state.realm.eval("__flush()", &mut host).unwrap();
    host.document
        .text_content(host.document.by_id("out").unwrap())
        .unwrap_or_default()
}

fn ok(body: &str, content_type: &str) -> Result<NetResponse, String> {
    Ok(NetResponse {
        status: 200,
        status_text: "OK".into(),
        headers: vec![
            ("Content-Type".into(), content_type.into()),
            ("X-Test".into(), "yes".into()),
        ],
        url: String::new(),
        body: body.as_bytes().to_vec(),
    })
}

#[test]
fn fetch_returns_a_response_with_every_body_reader() {
    let out = eval_net(
        "fetch('/api/data?x=1').then(function (r) { \
           __log.push(r.status + ' ' + r.ok + ' ' + r.url + ' ' + r.headers.get('x-test')); \
           var c = r.clone(); \
           return r.json().then(function (j) { __log.push(j.a); return c.text(); }); \
         }).then(function (t) { __log.push(t); });",
        |request| {
            assert_eq!(request.method, "GET");
            assert_eq!(request.url, "http://a.test/api/data?x=1");
            ok("{\"a\":7}", "application/json")
        },
    );
    assert!(out.contains("200 true"), "{out}");
    assert!(out.contains("|7|{\"a\":7}"), "{out}");
}

#[test]
fn fetch_sends_method_headers_and_body_and_rejects_on_error() {
    let out = eval_net(
        "fetch('http://a.test/post', {method: 'post', headers: {'X-A': '1'}, body: 'hello'}) \
           .then(function (r) { __log.push(r.status); \
              return fetch('http://a.test/fail'); }) \
           .catch(function (e) { __log.push(e instanceof TypeError); });",
        |request| {
            if request.url.ends_with("/post") {
                assert_eq!(request.method, "POST");
                assert_eq!(request.body, b"hello");
                assert!(request.headers.iter().any(|(n, v)| n == "x-a" && v == "1"));
                assert!(request
                    .headers
                    .iter()
                    .any(|(n, v)| n == "content-type" && v == "text/plain;charset=UTF-8"));
                ok("", "text/plain")
            } else {
                Err("connection refused".into())
            }
        },
    );
    assert_eq!(out, "200|true");
}

#[test]
fn fetch_abort_signal_rejects_with_abort_error() {
    let out = eval_net(
        "var c = new AbortController(); \
         fetch('http://a.test/slow', {signal: c.signal}).catch(function (e) { __log.push(e.name); }); \
         c.abort();",
        |_| panic!("an aborted request must not reach the network"),
    );
    assert_eq!(out, "AbortError");
}

#[test]
fn xhr_runs_its_state_machine_and_fires_events() {
    let out = eval_net(
        "var x = new XMLHttpRequest(); \
         x.onreadystatechange = function () { __log.push('rs' + x.readyState); }; \
         x.addEventListener('load', function () { \
           __log.push(x.status + ':' + x.responseText + ':' + x.getResponseHeader('X-Test')); }); \
         x.addEventListener('loadend', function () { __log.push('end'); }); \
         x.open('GET', 'http://a.test/x'); x.setRequestHeader('Accept', 'a/b'); x.send();",
        |request| {
            assert!(request.headers.iter().any(|(n, _)| n == "accept"));
            ok("body", "text/plain")
        },
    );
    assert_eq!(out, "rs1|rs2|rs3|rs4|200:body:yes|end");
}

#[test]
fn xhr_response_types_and_json() {
    let out = eval_net(
        "var j = new XMLHttpRequest(); j.responseType = 'json'; \
         j.onload = function () { __log.push(j.response.k); }; \
         j.open('GET', 'http://a.test/j'); j.send(); \
         var b = new XMLHttpRequest(); b.responseType = 'arraybuffer'; \
         b.onload = function () { __log.push(b.response.byteLength); }; \
         b.open('GET', 'http://a.test/b'); b.send(); \
         var t = new XMLHttpRequest(); t.responseType = 'blob'; \
         t.onload = function () { __log.push(t.response.size + t.response.type); }; \
         t.open('GET', 'http://a.test/t'); t.send();",
        |request| {
            if request.url.ends_with("/j") {
                ok("{\"k\":\"v\"}", "application/json")
            } else if request.url.ends_with("/b") {
                ok("12345", "application/octet-stream")
            } else {
                ok("abc", "text/x")
            }
        },
    );
    assert_eq!(out, "v|5|3text/x");
}

#[test]
fn xhr_error_abort_and_misuse() {
    let out = eval_net(
        "var e = new XMLHttpRequest(); \
         e.onerror = function () { __log.push('error:' + e.status + ':' + e.readyState); }; \
         e.open('GET', 'http://a.test/err'); e.send(); \
         var a = new XMLHttpRequest(); \
         a.onabort = function () { __log.push('abort:' + a.readyState); }; \
         a.open('GET', 'http://a.test/ok'); a.send(); a.abort(); \
         try { new XMLHttpRequest().send(); } catch (x) { __log.push(x.name); } \
         try { a.open('GET', 'http://a.test/', false); } catch (x) { __log.push(x.name); }",
        |request| {
            if request.url.ends_with("/err") {
                Err("down".into())
            } else {
                ok("x", "text/plain")
            }
        },
    );
    assert_eq!(
        out,
        "abort:4|InvalidStateError|InvalidAccessError|error:0:4"
    );
}

#[test]
fn response_and_headers_work_without_the_network() {
    assert_eq!(
        eval(
            "var h = new Headers({'Content-Type': 'a'}); h.append('x', '1'); h.append('X', '2'); \
             var r = new Response('hi', {status: 201, headers: h}); \
             return [h.get('x'), h.has('content-type'), r.status, r.ok, r.headers.get('content-type'), \
             Array.from(h.keys()).join(), typeof r.body.getReader, Response.json({a: 1}).headers.get('content-type')].join('|')"
        ),
        "1, 2|true|201|true|a|content-type,x|function|application/json"
    );
    assert_eq!(
        eval_timers(
            "new Response('stream me').body.getReader().read().then(function (c) { \
               __log.push(c.done + ':' + new TextDecoder().decode(c.value)); }, function (e) { __log.push('rej ' + e); }); \
             new Request('http://a.test/p', {method: 'POST', body: 'b'}).text().then(function (t) { __log.push(t); });",
            4
        ),
        "b,false:stream me"
    );
}

#[test]
fn readable_streams_pull_and_tee() {
    assert_eq!(
        eval_timers(
            "var n = 0; var s = new ReadableStream({ pull: function (c) { \
               if (n < 3) c.enqueue(n++); else c.close(); } }); \
             var r = s.getReader(); \
             function loop() { return r.read().then(function (x) { \
               if (x.done) { __log.push('done'); return; } __log.push(x.value); return loop(); }); } loop();",
            6
        ),
        "0,1,2,done"
    );
}

use super::library_tests::{eval, eval_timers};

#[test]
fn image_src_loads_through_the_request_queue_and_fires_load_or_error() {
    let out = eval_net(
        "var good = new Image(); good.onload = function () { __log.push('good:load'); }; \
         good.onerror = function () { __log.push('good:error'); }; good.src = '/ok.png'; \
         var bad = new Image(); bad.addEventListener('error', function () { __log.push('bad:error'); }); \
         bad.src = 'http://a.test/missing.png'; \
         var data = new Image(); data.onload = function () { __log.push('data:load'); }; \
         data.src = 'data:image/gif;base64,R0lGOD'; \
         __log.push(good.getAttribute('src') + ',' + good.src);",
        |request| {
            if request.url.ends_with("/ok.png") {
                ok("png", "image/png")
            } else {
                Err("not found".into())
            }
        },
    );
    assert!(out.starts_with("/ok.png,http://a.test/ok.png"), "{out}");
    assert!(out.contains("good:load"), "{out}");
    assert!(out.contains("bad:error"), "{out}");
    assert!(out.contains("data:load"), "{out}");
}
