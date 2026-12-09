//! The DOM surface: element and document members, observers, ranges, parsing, geometry,
//! computed styles and CSSOM.

use super::library_tests::{eval, eval_timers};

const PAGE: &str = "<div id='root' class='a b' data-foo-bar='1' title='t'><p id='p1'>one</p>\
    <p id='p2'>two</p><!-- c --><span>s</span></div>";

fn dom(body: &str) -> String {
    eval(&format!(
        "var __box = document.createElement('section'); document.body.appendChild(__box); \
         __box.innerHTML = \"{}\"; {body}",
        PAGE.replace('"', "\\\"")
    ))
}

#[test]
fn element_reflection_and_serialization() {
    assert_eq!(
        dom("var r = document.getElementById('root'); \
             return [r.innerHTML.length > 10, r.outerHTML.indexOf('<div id=\"root\"') === 0, \
             r.childElementCount, r.localName, r.namespaceURI, r.isConnected, r.title, r.hidden, \
             r.tabIndex, r.dir === '', r.dataset.fooBar, r.attributes.length, r.attributes[0].name, \
             r.hasAttributes(), r.getAttributeNames().join('+')].join('|')"),
        "true|true|3|div|http://www.w3.org/1999/xhtml|true|t|false|-1|true|1|4|id|true|id+class+data-foo-bar+title"
    );
}

#[test]
fn class_list_and_dataset_read_and_write() {
    assert_eq!(
        dom("var r = document.getElementById('root'); var c = r.classList; \
             var out = [c.length, c.contains('a'), c.contains('z'), c.value, c.item(1)]; \
             c.add('z', 'y'); c.remove('a'); out.push(r.className, c.toggle('q'), c.toggle('q'), \
             c.toggle('w', true), c.replace('z', 'zz'), r.className); \
             r.dataset.newKey = 'v'; out.push(r.getAttribute('data-new-key'), r.dataset.newKey); \
             try { c.add(''); } catch (e) { out.push(e.name); } \
             try { c.add('a b'); } catch (e) { out.push(e.name); } \
             return out.join('|')"),
        "2|true|false|a b|b|b z y|true|false|true|true|b zz y w|v|v|SyntaxError|InvalidCharacterError"
    );
}

#[test]
fn matching_cloning_and_tree_edits() {
    assert_eq!(
        dom(
            "var p = document.getElementById('p1'); var r = document.getElementById('root'); \
             var out = [p.matches('#root > p'), p.closest('div').id, p.closest('.nope'), \
             p.cloneNode(true).textContent, p.cloneNode(false).childNodes.length, \
             p.cloneNode(true).parentNode, r.getRootNode() === document]; \
             p.before('x'); p.after(document.createElement('hr')); out.push(r.children.length); \
             p.replaceWith('R'); out.push(document.getElementById('p1')); \
             r.insertAdjacentText('beforeend', 'E'); out.push(r.lastChild.data); \
             r.replaceChildren(document.createElement('i')); out.push(r.innerHTML); \
             return out.join('|')"
        ),
        "true|root||one|0||true|4||E|<i></i>"
    );
}

#[test]
fn comments_fragments_and_collections() {
    assert_eq!(
        dom(
            "var c = document.createComment('hello'); var f = document.createDocumentFragment(); \
             f.appendChild(document.createElement('a')); f.appendChild(c); \
             var r = document.getElementById('root'); r.appendChild(f); \
             return [c.nodeType, c.nodeValue, c.data, c.parentNode === r, f.childNodes.length, \
             r.getElementsByTagName('p').length, r.getElementsByClassName('zz').length, \
             document.getElementsByTagName('*').length > 5, document.forms.length, \
             document.head === null || typeof document.head, c instanceof Comment, \
             document.querySelector('#root').innerHTML.indexOf('<!--hello-->') > 0].join('|')"
        ),
        "8|hello|hello|true|0|2|0|true|0|true|true|true"
    );
}

#[test]
fn document_properties_and_events() {
    assert_eq!(
        eval(
            "return [document.URL, document.documentURI, document.characterSet, document.compatMode, \
             document.contentType, document.readyState, document.hidden, document.visibilityState, \
             document.defaultView === window, typeof document.fonts.ready.then, document.cookie === '', \
             typeof document.createRange, typeof document.createTreeWalker, document.domain, \
             document.implementation.createHTMLDocument('t').title].join('|')"
        ),
        "http://a.test/|http://a.test/|UTF-8|CSS1Compat|text/html|loading|false|visible|true|function|true|function|function|a.test|t"
    );
    assert_eq!(
        eval_timers(
            "document.addEventListener('readystatechange', function () { __log.push(document.readyState); }); \
             document.cookie = 'a=1; path=/'; document.cookie = 'b=2'; __log.push(document.cookie); \
             document.cookie = 'a=; max-age=0'; __log.push(document.cookie);",
            4
        ),
        "a=1; b=2,b=2,interactive,complete"
    );
}

#[test]
fn mutation_observer_delivers_batched_records_after_the_script() {
    assert_eq!(
        eval_timers(
            "var seen = []; var o = new MutationObserver(function (records, obs) { \
               records.forEach(function (r) { __log.push(r.type + ':' + (r.attributeName || '') + ':' + \
               r.addedNodes.length + ':' + r.removedNodes.length + ':' + r.oldValue); }); }); \
             var el = document.createElement('div'); document.body.appendChild(el); \
             o.observe(document.body, {childList: true, attributes: true, subtree: true, attributeOldValue: true}); \
             el.setAttribute('x', '1'); el.setAttribute('x', '2'); \
             var span = document.createElement('span'); el.appendChild(span); span.remove(); \
             __log.push('sync');",
            4
        ),
        "sync,attributes:x:0:0:null,attributes:x:0:0:1,childList::1:0:null,childList::0:1:null"
    );
}

#[test]
fn geometry_defaults_and_rect_objects() {
    assert_eq!(
        dom("var r = document.getElementById('root'); var b = r.getBoundingClientRect(); \
             return [b.width, b.height, b.top, b.left, typeof b.toJSON, r.offsetWidth, r.clientHeight, \
             r.getClientRects().length, new DOMRect(1, 2, 3, 4).bottom, \
             DOMRectReadOnly.fromRect({width: 5}).width, r.scrollTop].join('|')"),
        "0|0|0|0|function|0|0|0|6|5|0"
    );
}

#[test]
fn tree_walker_node_iterator_and_range() {
    assert_eq!(
        dom("var r = document.getElementById('root'); \
             var w = document.createTreeWalker(r, NodeFilter.SHOW_ELEMENT); var names = []; \
             while (w.nextNode()) names.push(w.currentNode.localName); \
             var it = document.createNodeIterator(r, NodeFilter.SHOW_TEXT); var texts = []; var n; \
             while ((n = it.nextNode())) texts.push(n.data); \
             var range = document.createRange(); range.selectNodeContents(document.getElementById('p1')); \
             var sel = getSelection(); sel.removeAllRanges(); sel.addRange(range); \
             var frag = range.createContextualFragment('<b>x</b>'); \
             return [names.join('+'), texts.join('+'), range.toString(), sel.rangeCount, sel.toString(), \
             frag.firstChild.localName, range.collapsed].join('|')"),
        "p+p+span|one+two+s|one|1|one|b|false"
    );
}

#[test]
fn dom_parser_and_xml_serializer() {
    assert_eq!(
        eval(
            "var d = new DOMParser().parseFromString('<html><body><p id=\"q\">hi</p></body></html>', 'text/html'); \
             var s = new XMLSerializer().serializeToString(d.getElementById('q')); \
             return [d.querySelector('p').textContent, d.body.localName, s, \
             d.querySelectorAll('p').length].join('|')"
        ),
        "hi|body|<p id=\"q\">hi</p>|1"
    );
}

#[test]
fn computed_style_follows_the_cascade() {
    assert_eq!(
        eval(
            "document.body.insertAdjacentHTML('beforeend', '<style>.x { color: red; display: flex } #y { font-size: 20px }</style>'); \
             var box = document.createElement('section'); document.body.appendChild(box); \
             box.innerHTML = '<div id=\"y\" class=\"x\" style=\"opacity: 0.5\"></div><span hidden>h</span>'; \
             var y = document.getElementById('y'); var c = getComputedStyle(y); \
             var out = [c.color, c.display, c.fontSize, c.opacity, c.getPropertyValue('font-size'), \
             getComputedStyle(document.querySelector('span')).display]; \
             y.className = ''; out.push(getComputedStyle(y).display); \
             return out.join('|')"
        ),
        "rgb(255, 0, 0)|flex|20px|0.5|20px|none|block"
    );
}

#[test]
fn css_om_builds_sheets_from_text() {
    assert_eq!(
        eval(
            "var s = new CSSStyleSheet(); s.replaceSync('a { color: red } @media (min-width: 1px) { b { top: 1px } }'); \
             var out = [s.cssRules.length, s.cssRules[0].selectorText, s.cssRules[0].style.color, \
             s.cssRules[1].media.mediaText, s.cssRules[1].cssRules.length]; \
             s.insertRule('i { margin: 0 }', 0); out.push(s.cssRules.length, s.cssRules[0].selectorText); \
             s.deleteRule(0); document.adoptedStyleSheets = [s]; out.push(document.adoptedStyleSheets.length); \
             return out.join('|')"
        ),
        "2|a|red|(min-width: 1px)|1|3|i|1"
    );
}

#[test]
fn intersection_and_resize_observers_report_initial_state() {
    assert_eq!(
        eval_timers(
            "var el = document.createElement('div'); document.body.appendChild(el); \
             new IntersectionObserver(function (entries) { __log.push('io:' + entries[0].isIntersecting); }).observe(el); \
             new ResizeObserver(function (entries) { __log.push('ro:' + entries[0].contentRect.width); }).observe(el);",
            4
        ),
        "io:true,ro:0"
    );
}

#[test]
fn custom_elements_registry_and_constructors_exist() {
    assert_eq!(
        eval_timers(
            "customElements.whenDefined('x-a').then(function () { __log.push('defined'); }); \
             customElements.define('x-a', function () {}); __log.push(typeof customElements.get('x-a')); \
             try { customElements.define('bad', function () {}); } catch (e) { __log.push(e.name); } \
             __log.push([typeof Worker, typeof FontFace, typeof AudioContext, typeof Path2D, \
             typeof OffscreenCanvas, typeof ImageData, typeof TimeRanges, typeof MediaError, \
             typeof DOMMatrix, typeof DOMPoint, typeof CanvasGradient].join());",
            3
        ),
        "function,SyntaxError,function,function,function,function,function,function,function,function,function,function,function,defined"
    );
}

#[test]
fn reflected_properties_template_content_and_slots() {
    assert_eq!(
        eval(
            "var box = document.createElement('div'); document.body.appendChild(box); \
             box.innerHTML = '<a id=\"l\" href=\"/x/y?q=1\" rel=\"nofollow\">a</a>\
             <template id=\"t\"><b>in</b><i>two</i></template><input id=\"i\" disabled>'; \
             var a = document.getElementById('l'); var t = document.getElementById('t'); \
             var i = document.getElementById('i'); \
             var out = [a.href, a.rel, a.target === '', i.disabled, a.assignedSlot, \
             t.content.childNodes.length, t.content.querySelector('i').textContent, t.childNodes.length]; \
             i.disabled = false; a.target = '_blank'; a.setAttribute('download', ''); \
             out.push(i.hasAttribute('disabled'), a.getAttribute('target'), a.download === '', \
             document.importNode(t.content, true).childNodes.length); \
             return out.join('|')"
        ),
        "http://a.test/x/y?q=1|nofollow|true|true||2|two|0|false|_blank|true|2"
    );
}

#[test]
fn dom_view_and_collection_objects_enumerate_like_the_platform() {
    let (_, text) = super::library_tests::eval_page(
        "<div id=a data-foo-bar=1 data-x=2 class='k l'><i></i><b></b></div>",
        "const a = document.getElementById('a'); \
         const keys = []; for (const k in a.dataset) keys.push(k); \
         return [Object.keys(a.dataset).join('+'), keys.join('+'), JSON.stringify(Object.assign({}, a.dataset)), \
         Object.keys(a.classList).join(''), Object.keys(a.attributes).join(''), \
         Object.keys(a.children).join(''), Object.keys(a.childNodes).length, \
         Object.keys({ ...a.dataset }).length].join('|')",
    );
    assert_eq!(
        text,
        "fooBar+x|fooBar+x|{\"fooBar\":\"1\",\"x\":\"2\"}|01|0123|01|2|2"
    );
}
