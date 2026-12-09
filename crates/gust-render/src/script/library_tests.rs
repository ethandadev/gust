//! Tests for the page-facing JavaScript library (`prelude/*.js`), one group per area.

use super::*;

/// The page the library tests run in: a real http URL so relative URLs resolve.
pub(super) fn test_page() -> PageInfo {
    PageInfo {
        url: "http://a.test/".into(),
        ..PageInfo::default()
    }
}

/// Runs `body` as a function body in a fresh document and returns what it returned.
/// A thrown exception comes back as `THROW <message>`; library or script errors fail the test.
pub(super) fn eval(body: &str) -> String {
    eval_page("", body).1
}

pub(super) fn eval_page(markup: &str, body: &str) -> (Document, String) {
    let (document, text, errors) = eval_page_errors(markup, body);
    assert!(errors.is_empty(), "{errors:?}");
    (document, text)
}

/// Like `eval_page`, but also returns the errors the page reported instead of failing on them.
pub(super) fn eval_page_errors(markup: &str, body: &str) -> (Document, String, Vec<String>) {
    let page = format!(
        "<body><p id='out'></p>{markup}<script>try {{ var __r = (function () {{ {body} }})(); \
         document.getElementById('out').textContent = String(__r); }} catch (e) {{ \
         document.getElementById('out').textContent = 'THROW ' + e; }}</script></body>"
    );
    let mut document = Document::parse(page.as_bytes()).unwrap();
    let scripts = document.scripts();
    let (_, errors) = run_with_modules(
        &mut document,
        scripts,
        crate::ModuleGraph::default(),
        test_page(),
    );
    let out = document.by_id("out").unwrap();
    let text = document.text_content(out).unwrap_or_default();
    (document, text, errors)
}

/// Like `eval_page`, then runs every pending timer (as if the time had passed) until none are
/// left or `rounds` timers have fired, and returns the text of `#out` again.
pub(super) fn eval_timers(body: &str, rounds: usize) -> String {
    let page = format!(
        "<body><p id='out'></p><script>var __log = []; (function () {{ {body} }})(); \
         function __flush() {{ document.getElementById('out').textContent = __log.join(','); }}\
         </script></body>"
    );
    let mut document = Document::parse(page.as_bytes()).unwrap();
    let scripts = document.scripts();
    let (mut state, errors) = run_with_modules(
        &mut document,
        scripts,
        crate::ModuleGraph::default(),
        test_page(),
    );
    assert!(errors.is_empty(), "{errors:?}");
    let mut fired = 0;
    while fired < rounds && state.next_timer_delay().is_some() {
        let now = Instant::now();
        for timer in &mut state.host.timers {
            timer.due = now;
        }
        assert!(state.run_due_timers(&mut document));
        fired += 1;
    }
    let result = {
        let mut host = DocumentHost {
            document: &mut document,
            state: &mut state.host,
        };
        let mut errors = Vec::new();
        state
            .realm
            .eval("__flush()", &mut host)
            .map_err(|e| errors.push(e.to_string()))
            .ok();
        assert!(errors.is_empty(), "{errors:?}");
        host.document
            .text_content(host.document.by_id("out").unwrap())
            .unwrap_or_default()
    };
    result
}

#[test]
fn the_library_loads_without_errors_and_hides_its_bridge() {
    assert_eq!(eval("return typeof __gust"), "undefined");
    assert_eq!(
        eval("return typeof Event + typeof EventTarget"),
        "functionfunction"
    );
}

#[test]
fn event_constructors_have_prototypes_and_defaults() {
    assert_eq!(
        eval(
            "var e = new Event('x', {bubbles: true}); \
             return [e.type, e.bubbles, e.cancelable, e.defaultPrevented, e.isTrusted, \
             e instanceof Event, typeof e.timeStamp, Event.AT_TARGET].join()"
        ),
        "x,true,false,false,false,true,number,2"
    );
    assert_eq!(
        eval(
            "var m = new MouseEvent('click', {clientX: 5, ctrlKey: true}); \
             return [m instanceof MouseEvent, m instanceof UIEvent, m instanceof Event, \
             m.clientX, m.ctrlKey, m.button, m.getModifierState('Control')].join()"
        ),
        "true,true,true,5,true,0,true"
    );
    assert_eq!(
        eval(
            "var k = new KeyboardEvent('keydown', {key: 'a', code: 'KeyA'}); \
             var p = new PointerEvent('pointerdown', {pointerId: 3, pointerType: 'touch'}); \
             var c = new CustomEvent('c', {detail: {a: 1}}); \
             return [k.key, k.code, p.pointerId, p.pointerType, p instanceof MouseEvent, c.detail.a].join()"
        ),
        "a,KeyA,3,touch,true,1"
    );
    assert_eq!(
        eval("try { new Event(); } catch (e) { return e instanceof TypeError; }"),
        "true"
    );
}

#[test]
fn every_event_interface_exists() {
    let names = "UIEvent MouseEvent KeyboardEvent PointerEvent TouchEvent FocusEvent InputEvent \
                 WheelEvent MessageEvent ErrorEvent PromiseRejectionEvent ProgressEvent StorageEvent \
                 PopStateEvent HashChangeEvent PageTransitionEvent CloseEvent AnimationEvent \
                 TransitionEvent ClipboardEvent DragEvent CompositionEvent CustomEvent \
                 MediaQueryListEvent";
    let body = format!(
        "var out = []; '{names}'.split(' ').forEach(function (n) {{ \
           var C = window[n]; var e = new C('t'); \
           if (!(e instanceof Event) || e.type !== 't') out.push(n); }}); return out.join()"
    );
    assert_eq!(eval(&body), "");
}

#[test]
fn event_target_dispatches_capture_target_bubble_once_and_remove() {
    assert_eq!(
        eval(
            "var t = new EventTarget(); var log = []; \
             function a() { log.push('a'); } \
             t.addEventListener('x', a); t.addEventListener('x', a); \
             t.addEventListener('x', function () { log.push('once'); }, {once: true}); \
             t.dispatchEvent(new Event('x')); t.dispatchEvent(new Event('x')); \
             t.removeEventListener('x', a); t.dispatchEvent(new Event('x')); \
             return log.join()"
        ),
        "a,once,a"
    );
    assert_eq!(
        eval(
            "var t = new EventTarget(); \
             t.addEventListener('x', {handleEvent: function (e) { t.seen = e.type + ':' + this.k; }, k: 'obj'}); \
             t.dispatchEvent(new Event('x')); return t.seen"
        ),
        "x:obj"
    );
}

#[test]
fn dispatch_follows_the_dom_path_with_phases_and_stop_propagation() {
    let (_, out) = eval_page(
        "<div id='outer'><button id='inner'></button></div>",
        "var log = []; var o = document.getElementById('outer'); var i = document.getElementById('inner'); \
         window.addEventListener('ping', function (e) { log.push('win-capture:' + e.eventPhase); }, true); \
         document.addEventListener('ping', function (e) { log.push('doc-bubble'); }); \
         o.addEventListener('ping', function (e) { log.push('outer-capture:' + e.eventPhase); }, true); \
         o.addEventListener('ping', function (e) { log.push('outer-bubble:' + e.eventPhase + (e.target === i) + (e.currentTarget === o)); }); \
         i.addEventListener('ping', function (e) { log.push('inner:' + e.eventPhase); }); \
         i.onping = function (e) { log.push('inline'); }; \
         var ok = i.dispatchEvent(new Event('ping', {bubbles: true})); \
         log.push('result:' + ok); \
         return log.join()",
    );
    assert_eq!(
        out,
        "win-capture:1,outer-capture:1,inner:2,inline,outer-bubble:3truetrue,doc-bubble,result:true"
    );
    let (_, out) = eval_page(
        "<div id='outer'><button id='inner'></button></div>",
        "var log = []; var o = document.getElementById('outer'); var i = document.getElementById('inner'); \
         o.addEventListener('go', function () { log.push('outer'); }); \
         i.addEventListener('go', function (e) { log.push('first'); e.stopPropagation(); }); \
         i.addEventListener('go', function (e) { log.push('second'); e.stopImmediatePropagation(); }); \
         i.addEventListener('go', function () { log.push('third'); }); \
         i.dispatchEvent(new Event('go', {bubbles: true})); return log.join()",
    );
    assert_eq!(out, "first,second");
    let (_, out) = eval_page(
        "<a id='a'></a>",
        "var a = document.getElementById('a'); \
         a.addEventListener('c', function (e) { e.preventDefault(); }); \
         var yes = a.dispatchEvent(new Event('c', {cancelable: true})); \
         var no = a.dispatchEvent(new Event('c', {cancelable: false})); \
         var passive = new Event('p', {cancelable: true}); \
         a.addEventListener('p', function (e) { e.preventDefault(); }, {passive: true}); \
         a.dispatchEvent(passive); \
         return [yes, no, passive.defaultPrevented].join()",
    );
    assert_eq!(out, "false,true,false");
}

#[test]
fn listener_options_signal_once_and_errors() {
    assert_eq!(
        eval(
            "var t = new EventTarget(); var n = 0; var c = new AbortController(); \
             t.addEventListener('x', function () { n++; }, {signal: c.signal}); \
             t.dispatchEvent(new Event('x')); c.abort(); t.dispatchEvent(new Event('x')); return n"
        ),
        "1"
    );
    let (_, out, errors) = eval_page_errors(
        "",
        "var log = []; var t = new EventTarget(); \
         t.addEventListener('x', function () { throw new Error('boom'); }); \
         t.addEventListener('x', function () { log.push('after'); }); \
         t.dispatchEvent(new Event('x')); return log.join()",
    );
    assert_eq!(out, "after");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("boom"));
}

#[test]
fn dom_constructors_have_prototypes_and_instanceof() {
    assert_eq!(
        eval(
            "var d = document.createElement('div'); \
             return [typeof Element.prototype, typeof HTMLElement.prototype, d instanceof Element, \
             d instanceof HTMLElement, d instanceof HTMLDivElement, d instanceof HTMLSpanElement, \
             d instanceof Node, document instanceof Document, document instanceof Node, \
             document instanceof Element].join()"
        ),
        "object,object,true,true,true,false,true,true,true,false"
    );
}

#[test]
fn timers_clamp_repeat_and_cancel() {
    assert_eq!(
        eval_timers(
            "var n = 0; var id = setInterval(function () { n++; __log.push('i' + n); \
               if (n === 3) clearInterval(id); }, 10);",
            20
        ),
        "i1,i2,i3"
    );
    assert_eq!(
        eval_timers(
            "var id = setTimeout(function () { __log.push('no'); }, 5); clearTimeout(id); \
             setTimeout(function (a, b) { __log.push(a + b); }, 1, 'x', 'y'); \
             requestAnimationFrame(function (t) { __log.push(typeof t); }); \
             var f = requestAnimationFrame(function () { __log.push('cancelled'); }); \
             cancelAnimationFrame(f); \
             requestIdleCallback(function (d) { __log.push('idle:' + d.didTimeout + typeof d.timeRemaining()); });",
            20
        ),
        "xy,number,idle:falsenumber"
    );
}
