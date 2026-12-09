//! Blob, File, FileReader, FormData and crypto.

use super::library_tests::{eval, eval_timers};

#[test]
fn blob_slices_and_reads_back() {
    assert_eq!(
        eval(
            "var b = new Blob(['hello ', new Uint8Array([119, 111]), 'rld'], {type: 'Text/Plain'}); \
             var s = b.slice(-5, -1, 'x/y'); \
             return [b.size, b.type, s.size, s.type, b instanceof Blob, new Blob().size].join()"
        ),
        "11,text/plain,4,x/y,true,0"
    );
    assert_eq!(
        eval_timers(
            "var b = new Blob(['h\u{e9}']); \
             b.text().then(function (t) { __log.push(t); return b.arrayBuffer(); }) \
              .then(function (ab) { __log.push(ab.byteLength); });",
            3
        ),
        "h\u{e9},3"
    );
}

#[test]
fn file_reader_delivers_events_and_results() {
    assert_eq!(
        eval_timers(
            "var r = new FileReader(); \
             r.onload = function () { __log.push('load:' + r.result); }; \
             r.onloadend = function () { __log.push('end'); }; \
             r.readAsText(new File(['abc'], 'a.txt', {type: 'text/plain'})); \
             var u = new FileReader(); \
             u.onload = function () { __log.push(u.result); }; \
             u.readAsDataURL(new Blob(['Hi'], {type: 'text/plain'}));",
            3
        ),
        "load:abc,end,data:text/plain;base64,SGk="
    );
    assert_eq!(
        eval("var f = new File(['x'], 'n.bin'); return [f.name, f.size, f instanceof Blob, typeof f.lastModified].join()"),
        "n.bin,1,true,number"
    );
}

#[test]
fn form_data_collects_and_orders_entries() {
    assert_eq!(
        eval(
            "var f = new FormData(); f.append('a', '1'); f.append('b', '2'); f.append('a', '3'); \
             f.set('b', 'two'); f.append('file', new Blob(['x']), 'f.txt'); \
             var seen = []; for (var e of f) seen.push(e[0] + '=' + (typeof e[1] === 'string' ? e[1] : e[1].name)); \
             return [f.get('a'), f.getAll('a').join('+'), f.has('b'), f.has('z'), seen.join('&'), \
             f.get('file') instanceof File].join('|')"
        ),
        "1|1+3|true|false|a=1&b=two&a=3&file=f.txt|true"
    );
}

#[test]
fn crypto_random_uuid_and_digest() {
    assert_eq!(
        eval(
            "var a = new Uint8Array(16); var r = crypto.getRandomValues(a); \
             var id = crypto.randomUUID(); \
             return [r === a, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(id), \
             id !== crypto.randomUUID(), typeof crypto.subtle.digest].join()"
        ),
        "true,true,true,function"
    );
    assert_eq!(
        eval_timers(
            "var hex = function (b) { return Array.from(new Uint8Array(b)).map(function (x) { \
               return (x < 16 ? '0' : '') + x.toString(16); }).join(''); }; \
             crypto.subtle.digest('SHA-256', new TextEncoder().encode('abc')).then(function (b) { __log.push(hex(b)); \
               return crypto.subtle.digest('SHA-1', new TextEncoder().encode('abc')); }) \
              .then(function (b) { __log.push(hex(b)); });",
            3
        ),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad,\
         a9993e364706816aba3e25717850c26c9cd0d89d"
    );
}
