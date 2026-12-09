//! URL, URLSearchParams and the text codecs.

use super::library_tests::eval;

#[test]
fn url_parses_resolves_and_serializes() {
    assert_eq!(
        eval(
            "var u = new URL('https://user:pw@Example.COM:8443/a/b/../c?x=1&y=%20z#frag'); \
             return [u.href, u.origin, u.protocol, u.username, u.password, u.host, u.hostname, \
             u.port, u.pathname, u.search, u.hash].join('|')"
        ),
        "https://user:pw@example.com:8443/a/c?x=1&y=%20z#frag|https://example.com:8443|https:|user|pw|\
         example.com:8443|example.com|8443|/a/c|?x=1&y=%20z|#frag"
    );
    assert_eq!(
        eval(
            "var b = 'https://m.youtube.com/watch?v=abc#t'; \
             return [new URL('/x/y', b).href, new URL('z', b).href, new URL('?q=1', b).href, \
             new URL('#h', b).href, new URL('//cdn.example/p', b).href, new URL('../up', 'http://a/b/c/d').href, \
             new URL('http://EXAMPLE.com:80/').href, new URL('HTTPS://a.b:443').href].join(' ')"
        ),
        "https://m.youtube.com/x/y https://m.youtube.com/z https://m.youtube.com/watch?q=1 \
         https://m.youtube.com/watch?v=abc#h https://cdn.example/p http://a/b/up http://example.com/ https://a.b/"
    );
    assert_eq!(
        eval(
            "return [new URL('data:text/plain;base64,SGk=').pathname, new URL('mailto:a@b.c').protocol, \
             new URL('blob:https://a.b/uuid').origin, new URL('file:///tmp/x y').href, \
             new URL('http://0x7f.1/').host, new URL('javascript:void(0)').href].join(' ')"
        ),
        "text/plain;base64,SGk= mailto: https://a.b file:///tmp/x%20y 127.0.0.1 javascript:void(0)"
    );
    assert_eq!(
        eval(
            "var r = []; ['', 'http://', 'http://a b/', 'http://a:99999/', '//x'].forEach(function (s) { \
               r.push(URL.canParse(s)); }); r.push(URL.canParse('//x', 'https://y')); \
             r.push(URL.parse('nope') === null); return r.join()"
        ),
        "false,false,false,false,false,true,true"
    );
    assert_eq!(
        eval("try { new URL('x'); } catch (e) { return e instanceof TypeError; }"),
        "true"
    );
}

#[test]
fn url_setters_and_search_params_stay_linked() {
    assert_eq!(
        eval(
            "var u = new URL('http://a.com/p?x=1'); \
             u.searchParams.append('y', 'a b&c'); u.searchParams.set('x', '2'); \
             var first = u.href; u.hash = 'top'; u.pathname = '/new path'; u.port = '8080'; \
             u.search = '?k=v'; var p = u.searchParams.get('k'); u.host = 'b.org:81'; \
             return [first, u.href, p].join(' ')"
        ),
        "http://a.com/p?x=2&y=a+b%26c http://b.org:81/new%20path?k=v#top v"
    );
    assert_eq!(
        eval(
            "var p = new URLSearchParams('a=1&b=2&a=3&c=%E2%9C%93+x'); \
             var out = [p.get('a'), p.getAll('a').join('+'), p.has('b'), p.has('z'), p.get('c'), p.size]; \
             p.delete('a'); out.push(p.toString()); \
             var q = new URLSearchParams({z: 1, y: 'two'}); q.sort(); out.push(q.toString()); \
             var r = new URLSearchParams([['k', 'v'], ['k2', 'v2']]); \
             var seen = []; for (var e of r) seen.push(e.join('=')); out.push(seen.join('&')); \
             var f = []; r.forEach(function (v, k) { f.push(k + v); }); out.push(f.join()); \
             return out.join('|')"
        ),
        "1|1+3|true|false|\u{2713} x|4|b=2&c=%E2%9C%93+x|y=two&z=1|k=v&k2=v2|kv,k2v2"
    );
}

#[test]
fn text_codecs_and_base64_round_trip() {
    assert_eq!(
        eval(
            "var e = new TextEncoder().encode('h\u{e9}\u{2713}\u{1f600}'); \
             var d = new TextDecoder().decode(e); \
             return [Array.from(e).join(), d, new TextEncoder().encoding, new TextDecoder('utf-16le').encoding, \
             new TextDecoder('latin1').encoding].join('|')"
        ),
        "104,195,169,226,156,147,240,159,152,128|h\u{e9}\u{2713}\u{1f600}|utf-8|utf-16le|windows-1252"
    );
    assert_eq!(
        eval(
            "return [btoa('Hello, world!'), atob('SGVsbG8sIHdvcmxkIQ=='), atob('SGk'), btoa(''), \
             (function () { try { atob('@@'); } catch (e) { return e.name; } })(), \
             (function () { try { btoa('\u{263a}'); } catch (e) { return e.name; } })()].join('|')"
        ),
        "SGVsbG8sIHdvcmxkIQ==|Hello, world!|Hi||InvalidCharacterError|InvalidCharacterError"
    );
    assert_eq!(
        eval(
            "var dec = new TextDecoder(); var bytes = new TextEncoder().encode('\u{2713}'); \
             var a = dec.decode(new Uint8Array(Array.from(bytes).slice(0, 1)), {stream: true}); \
             var b = dec.decode(new Uint8Array(Array.from(bytes).slice(1)), {stream: true}); \
             var into = new Uint8Array(4); var r = new TextEncoder().encodeInto('a\u{2713}b', into); \
             return [a === '', b, r.read, r.written].join('|')"
        ),
        "true|\u{2713}|2|4"
    );
}
