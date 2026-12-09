//! console, performance, location, history, screen, navigator, storage, structuredClone,
//! messaging and matchMedia.

use super::library_tests::{eval, eval_timers};
use super::*;

/// Runs `body` with a document at `url` and returns what it returned plus the navigations
/// and storage writes the page asked for.
fn eval_at(url: &str, body: &str) -> (String, Vec<Navigation>, Vec<StorageWrite>) {
    let page = format!(
        "<body><p id='out'></p><script>try {{ var __r = (function () {{ {body} }})(); \
         document.getElementById('out').textContent = String(__r); }} catch (e) {{ \
         document.getElementById('out').textContent = 'THROW ' + e; }}</script></body>"
    );
    let mut document = Document::parse(page.as_bytes()).unwrap();
    let scripts = document.scripts();
    let info = PageInfo {
        url: url.into(),
        local_storage: vec![("seed".into(), "1".into())],
        ..PageInfo::default()
    };
    let (mut state, errors) =
        run_with_modules(&mut document, scripts, crate::ModuleGraph::default(), info);
    assert!(errors.is_empty(), "{errors:?}");
    let out = document.by_id("out").unwrap();
    let text = document.text_content(out).unwrap_or_default();
    (text, state.take_navigations(), state.take_storage_writes())
}

#[test]
fn window_geometry_and_self_references() {
    assert_eq!(
        eval(
            "return [innerWidth, innerHeight, devicePixelRatio, window === top, parent === window, \
             self === window, window.frames === window, scrollX, scrollY, typeof scrollTo, \
             typeof matchMedia, typeof structuredClone, name === '', closed, screen.width].join()"
        ),
        "1280,800,1,true,true,true,true,0,0,function,function,function,true,false,1280"
    );
}

#[test]
fn location_parses_the_document_url_and_navigates() {
    let (out, navigations, _) = eval_at(
        "https://m.example.com:8443/a/b?q=1&r=2#frag",
        "var l = location; var parts = [l.href, l.origin, l.protocol, l.host, l.hostname, l.port, \
         l.pathname, l.search, l.hash, String(l), document.location === location]; \
         location.assign('/other?x=1'); location.replace('https://x.test/'); location.reload(); \
         location.href = 'https://y.test/p'; window.location = 'https://z.test/'; return parts.join('|')",
    );
    assert_eq!(
        out,
        "https://m.example.com:8443/a/b?q=1&r=2#frag|https://m.example.com:8443|https:|\
         m.example.com:8443|m.example.com|8443|/a/b|?q=1&r=2|#frag|\
         https://m.example.com:8443/a/b?q=1&r=2#frag|true"
    );
    let urls: Vec<_> = navigations
        .iter()
        .map(|n| (n.url.as_str(), n.replace, n.reload))
        .collect();
    assert_eq!(
        urls,
        vec![
            ("https://m.example.com:8443/other?x=1", false, false),
            ("https://x.test/", true, false),
            ("https://m.example.com:8443/a/b?q=1&r=2#frag", true, true),
            ("https://y.test/p", false, false),
            ("https://z.test/", false, false),
        ]
    );
}

#[test]
fn hash_changes_stay_in_the_document_and_fire_events() {
    assert_eq!(
        eval_timers(
            "addEventListener('hashchange', function (e) { __log.push('hash:' + e.newURL.slice(-4)); }); \
             addEventListener('popstate', function () { __log.push('pop'); }); \
             location.hash = 'abc'; __log.push(location.hash);",
            4
        ),
        "#abc,pop,hash:#abc"
    );
}

#[test]
fn history_push_replace_and_popstate() {
    let (out, navigations, _) = eval_at(
        "https://a.test/start",
        "history.pushState({n: 1}, '', '/one'); history.pushState({n: 2}, '', '/two?x=1#h'); \
         var a = [history.length, location.pathname + location.search + location.hash, history.state.n]; \
         history.replaceState({n: 3}, '', '/three'); a.push(location.pathname, history.state.n); \
         a.push(history.scrollRestoration); history.scrollRestoration = 'manual'; \
         a.push(history.scrollRestoration); \
         try { history.pushState(null, '', 'https://evil.test/x'); } catch (e) { a.push(e.name); } \
         return a.join('|')",
    );
    assert_eq!(out, "3|/two?x=1#h|2|/three|3|auto|manual|SecurityError");
    assert!(navigations.is_empty());
    assert_eq!(
        eval_timers(
            "history.pushState({n: 1}, '', '/one'); history.pushState({n: 2}, '', '/two'); \
             addEventListener('popstate', function (e) { __log.push(location.pathname + ':' + \
               (e.state && e.state.n)); }); history.back(); history.go(-1);",
            6
        ),
        "/one:1,/:null"
    );
}

#[test]
fn navigator_screen_and_performance_report_plausible_values() {
    assert_eq!(
        eval(
            "return [typeof navigator.userAgent, navigator.userAgent.indexOf('Mozilla') === 0, \
             navigator.platform, navigator.cookieEnabled, navigator.onLine, \
             typeof navigator.sendBeacon, typeof navigator.mediaCapabilities.decodingInfo, \
             typeof navigator.connection.effectiveType, typeof navigator.serviceWorker.register, \
             typeof navigator.permissions.query, typeof navigator.userAgentData.brands].join()"
        ),
        "string,true,MacIntel,true,true,function,function,string,function,function,object"
    );
    assert_eq!(
        eval(
            "performance.mark('a'); var m = performance.measure('d', 'a'); \
             return [typeof performance.now(), performance.now() >= 0, performance.timeOrigin > 1e12, \
             performance.getEntriesByType('mark').length, performance.getEntriesByName('d')[0] === m, \
             m.entryType, typeof performance.timing.navigationStart, \
             performance.getEntriesByType('navigation').length].join()"
        ),
        "number,true,true,1,true,measure,number,1"
    );
}

#[test]
fn performance_observer_delivers_entries() {
    assert_eq!(
        eval_timers(
            "new PerformanceObserver(function (list) { \
               list.getEntries().forEach(function (e) { __log.push(e.entryType + ':' + e.name); }); }) \
               .observe({entryTypes: ['mark']}); performance.mark('x'); performance.measure('y');",
            3
        ),
        "mark:x"
    );
}

#[test]
fn console_formats_and_counts() {
    assert_eq!(
        eval(
            "console.log('%s is %d years', 'Bob', 42, 'extra'); console.count(); console.count(); \
             console.group('g'); console.warn('inner'); console.groupEnd(); console.assert(false, 'bad'); \
             console.time('t'); console.timeEnd('t'); \
             return ['log', 'info', 'warn', 'error', 'debug', 'trace', 'assert', 'clear', 'count', 'group', \
             'groupEnd', 'table', 'time', 'timeEnd', 'dir'].map(function (n) { return typeof console[n]; }).join()"
        ),
        "function,function,function,function,function,function,function,function,function,function,\
         function,function,function,function,function"
    );
}

#[test]
fn storage_round_trips_persists_and_enforces_the_quota() {
    let (out, _, writes) = eval_at(
        "https://a.test/",
        "var a = [localStorage.getItem('seed'), localStorage.length]; localStorage.setItem('k', 'v'); \
         localStorage.other = 'o'; a.push(localStorage.k, localStorage['other'], localStorage.length, \
         localStorage.key(0), localStorage.nope === undefined, 'k' in localStorage, \
         Object.keys(localStorage).join('+')); localStorage.removeItem('k'); delete localStorage.other; \
         sessionStorage.setItem('s', 't'); a.push(sessionStorage.s); \
         var chunk = 'x'.repeat(900000); \
         try { for (var i = 0; i < 4; i++) localStorage.setItem('big' + i, chunk); } catch (e) { a.push(e.name); } \
         localStorage.clear(); a.push(localStorage.length); return a.join('|')",
    );
    assert_eq!(
        out,
        "1|1|v|o|3|seed|true|true|seed+k+other|t|QuotaExceededError|0"
    );
    let writes: Vec<_> = writes
        .into_iter()
        .filter(|w| !matches!(w, StorageWrite::Set { key, .. } if key.starts_with("big")))
        .collect();
    assert_eq!(
        writes,
        vec![
            StorageWrite::Set {
                key: "k".into(),
                value: "v".into()
            },
            StorageWrite::Set {
                key: "other".into(),
                value: "o".into()
            },
            StorageWrite::Remove { key: "k".into() },
            StorageWrite::Remove {
                key: "other".into()
            },
            StorageWrite::Clear,
        ]
    );
}

#[test]
fn structured_clone_copies_deeply_and_rejects_functions() {
    assert_eq!(
        eval(
            "var o = {a: [1, {b: 2}], d: new Date(5), m: new Map([[1, 2]]), s: new Set([3]), r: /x/g}; \
             o.self = o; var c = structuredClone(o); \
             return [c !== o, c.a[1].b, c.a !== o.a, c.d.getTime(), c.m.get(1), c.s.has(3), c.r.source, \
             c.self === c, (function () { try { structuredClone({f: function () {}}); } catch (e) { \
             return e.name; } })()].join()"
        ),
        "true,2,true,5,2,true,x,true,DataCloneError"
    );
}

#[test]
fn message_channels_post_message_and_broadcast_channels() {
    assert_eq!(
        eval_timers(
            "var ch = new MessageChannel(); ch.port1.onmessage = function (e) { __log.push('p1:' + e.data.v); }; \
             ch.port2.postMessage({v: 1}); \
             addEventListener('message', function (e) { __log.push('w:' + e.data + ':' + (e.source === window)); }); \
             postMessage('hi', '*'); postMessage('no', 'https://other.test'); \
             var a = new BroadcastChannel('c'); var b = new BroadcastChannel('c'); \
             b.onmessage = function (e) { __log.push('b:' + e.data); }; a.postMessage('x');",
            6
        ),
        "p1:1,w:hi:true,b:x"
    );
}

#[test]
fn match_media_evaluates_queries_against_the_viewport() {
    assert_eq!(
        eval(
            "var q = function (s) { return matchMedia(s).matches; }; \
             return [q('(min-width: 1000px)'), q('(max-width: 600px)'), q('(orientation: landscape)'), \
             q('screen and (min-width: 100px)'), q('print'), q('(prefers-color-scheme: light)'), \
             q('(prefers-reduced-motion: no-preference)'), q('(hover: none)'), q('not all and (min-width: 5000px)'), \
             q('(width >= 1200px)'), matchMedia('(min-width: 1px)').media, \
             typeof matchMedia('all').addListener].join()"
        ),
        "true,false,true,true,false,true,true,true,true,true,(min-width: 1px),function"
    );
}

#[test]
fn viewport_updates_fire_resize_and_media_query_changes() {
    let page = "<body><p id='out'></p><script>var log = []; \
        var m = matchMedia('(max-width: 500px)'); \
        m.addEventListener('change', function (e) { log.push('mq:' + e.matches); }); \
        addEventListener('resize', function () { log.push('resize:' + innerWidth); }); \
        window.__log = log;</script></body>";
    let mut document = Document::parse(page.as_bytes()).unwrap();
    let scripts = document.scripts();
    let (mut state, errors) = run(&mut document, scripts);
    assert!(errors.is_empty(), "{errors:?}");
    state.set_viewport(&mut document, 400.0, 800.0, 2.0);
    let mut host = DocumentHost {
        document: &mut document,
        state: &mut state.host,
    };
    let value = state
        .realm
        .eval("__log.join(',') + devicePixelRatio", &mut host)
        .unwrap();
    assert_eq!(value.to_js_string(), "resize:400,mq:true2");
}

#[test]
fn small_globals_exist_and_do_not_throw() {
    assert_eq!(
        eval(
            "return [typeof Image, new Image(3, 4).getAttribute('width'), typeof Audio, typeof Option, \
             typeof indexedDB.open, typeof caches.open, typeof Notification, Notification.permission, \
             typeof Intl === 'undefined' || typeof Intl, typeof visualViewport.width, \
             typeof open, open('http://a.test/') === null, confirm('x'), typeof alert].join()"
        )
        .split(',')
        .map(str::to_owned)
        .take(10)
        .collect::<Vec<_>>()
        .join(","),
        "function,3,function,function,function,function,function,denied,object,number"
    );
}
