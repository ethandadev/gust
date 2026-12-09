#!/usr/bin/env python3
"""Seeded fuzz smoke test for the Gust command line (no cargo-fuzz needed).

Generates malformed and adversarial HTML, CSS and JavaScript with a seeded PRNG
and feeds it to `gust js`, `gust measure`, `gust screenshot`, `gust session`
and `gust fetch` (invalid or loopback-only URLs, so no external network).
Every case asserts that Gust

  * does not crash (no signal such as SIGSEGV/SIGBUS from stack overflow, no
    Rust panic, no abort),
  * does not hang (finishes within the per-case timeout), and
  * stays within a resident-memory ceiling,

and exits 0 or 1 (success, or a clean `gust: ...` error). Anything else is a
finding: the input is saved under target/fuzz-findings/ with the exact command
to reproduce it, and the script exits 1.

Reproducibility: case N of seed S is generated from Random(f"{S}/{N}") alone, so
`--replay S:N` regenerates exactly that case regardless of the other cases.
Hangs and memory kills are re-run once alone to filter load-induced flakes.

This is a smoke test, not coverage-guided fuzzing: it finds shallow robustness
bugs (unbounded recursion, unchecked arithmetic, unbounded allocation) quickly.
"""

import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import random
import shutil
import sys
import tempfile
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
from gust_proc import ROOT, find_gust, run_limited, text  # noqa: E402

FIXTURES = ROOT / "fixtures"
FINDINGS = ROOT / "target/fuzz-findings"
KNOWN = ROOT / "tests/data/fuzz-known.json"
KINDS = (  # (name, weight)
    ("html", 30), ("css", 16), ("js", 16), ("page-js", 12), ("mutated-fixture", 10),
    ("viewport", 6), ("session", 6), ("screenshot", 3), ("fetch", 1),
)
PANIC_MARKERS = ("panicked at", "stack overflow", "fatal runtime error", "RUST_BACKTRACE", "Assertion failed",
                 "SIGABRT", "double free", "malloc:")

TAGS = ["div", "span", "p", "a", "b", "i", "u", "em", "strong", "pre", "code", "ul", "ol", "li", "table", "thead",
        "tbody", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6", "form", "input", "button", "select",
        "option", "textarea", "label", "img", "svg", "circle", "rect", "path", "g", "defs", "use", "canvas",
        "iframe", "template", "section", "article", "nav", "header", "footer", "main", "br", "hr", "title",
        "style", "script", "noscript", "object", "embed", "video", "audio", "ruby", "details", "dialog", "slot"]
ATTRS = ["class", "id", "style", "href", "src", "onclick", "type", "name", "value", "width", "height", "viewBox",
         "d", "fill", "stroke", "transform", "colspan", "rowspan", "hidden", "dir", "lang", "title", "data-x",
         "xmlns", "aria-label", "tabindex", "role", "for", "rel", "charset", "content", "http-equiv"]
PROPERTIES = ["display", "position", "width", "height", "min-width", "max-width", "min-height", "max-height",
              "margin", "padding", "border", "border-radius", "flex", "flex-grow", "flex-shrink", "flex-basis",
              "flex-direction", "flex-wrap", "justify-content", "align-items", "gap", "grid-template-columns",
              "font-size", "font-family", "font", "line-height", "letter-spacing", "word-spacing", "transform",
              "overflow", "float", "clear", "background", "background-image", "color", "opacity", "z-index",
              "box-shadow", "text-align", "text-indent", "white-space", "content", "top", "left", "right",
              "bottom", "columns", "vertical-align", "list-style", "visibility", "box-sizing", "outline",
              "--a", "--b", "--c", "filter", "clip-path", "text-shadow", "counter-increment", "quotes"]
KEYWORDS = ["auto", "none", "inherit", "initial", "unset", "block", "inline", "flex", "grid", "table", "absolute",
            "fixed", "relative", "sticky", "hidden", "scroll", "bold", "italic", "center", "wrap", "nowrap",
            "transparent", "currentColor", "red", "calc", "var", "url", "attr", "min", "max", "clamp"]
UNITS = ["px", "em", "rem", "%", "vw", "vh", "pt", "ex", "ch", "deg", "s", "fr", "", "x"]
NUMBERS = ["0", "1", "-1", "0.5", "1e308", "-1e308", "1e-308", "4294967296", "2147483648", "9007199254740993",
           "99999999", "0.0000001", "NaN", "Infinity", "-0", ".", "1.2.3", "1e", "+", "--", "٣"]
UNICODE = ["é", "中文", "🏔️", "\u200b", "\u202e", "\u0301" * 20, "\ufffd", "\uffff", "\U0010ffff", "ﷺ", "\u0000",
           "a\u0308" * 50, "שלום", "مرحبا", "\U0001f468\u200d\U0001f469\u200d\U0001f467", "\t\r\n\x0b\x0c"]
JS_TOKENS = ["var", "let", "const", "function", "return", "if", "else", "for", "while", "do", "break", "continue",
             "switch", "case", "default", "try", "catch", "finally", "throw", "new", "delete", "typeof", "void",
             "in", "of", "instanceof", "this", "null", "undefined", "true", "false", "class", "extends", "super",
             "yield", "async", "await", "import", "export", "with", "debugger", "get", "set", "static", "=>",
             "(", ")", "{", "}", "[", "]", ";", ",", ".", "...", "?", ":", "?.", "??", "=", "==", "===", "!=",
             "!==", "<", ">", "<=", ">=", "+", "-", "*", "/", "%", "**", "++", "--", "&", "|", "^", "~", "!",
             "<<", ">>", ">>>", "&&", "||", "+=", "-=", "*=", "/=", "**=", "&&=", "||=", "??=", "${", "`",
             "'", "\"", "/", "/*", "*/", "//", "<!--", "-->", "\\", "@", "#", "0", "1", "0x", "0b2", "1e999",
             "08", "1_000", "NaN", "a", "b", "x", "foo", "arguments", "Object", "Array", "Math", "document",
             "window", "console", "print", "Symbol", "Date", "RegExp", "Error", "Map", "Set", "\u00e9", "\\u0061",
             "\\u{110000}", "\"\\ud800\"", "/[/", "/(?<n>a)\\k<n>/", "/(a+)+$/", "/\\p{L}/u"]


class Gen:
    def __init__(self, rnd):
        self.r = rnd

    def pick(self, seq):
        return seq[self.r.randrange(len(seq))]

    def chance(self, p):
        return self.r.random() < p

    def depth(self):
        return self.pick([4, 16, 64, 300, 1000, 5000, 20000, 100000])

    # ---------------------------------------------------------------- CSS
    def length(self):
        return self.pick(NUMBERS) + self.pick(UNITS)

    def value(self, depth=0):
        r = self.r.random()
        if r < 0.25:
            return self.length()
        if r < 0.4:
            return self.pick(KEYWORDS)
        if r < 0.5:
            return self.pick(["#", "#1", "#12", "#12345", "#1234567", "#ggg", "#abcdef"]) + self.pick(["", ")", ";"])
        if r < 0.6 and depth < 6:
            fn = self.pick(["calc", "min", "max", "clamp", "var", "rgb", "rgba", "hsl", "url", "attr", "translate",
                            "rotate", "scale", "matrix", "linear-gradient", "radial-gradient", "repeat", "minmax",
                            "fit-content", "counter", "format", "local", "env", "cubic-bezier", "steps", "-x-bogus"])
            args = [self.value(depth + 1) for _ in range(self.r.randrange(0, 4))]
            return fn + "(" + self.pick([", ", " ", " + ", " * ", " / "]).join(args) + \
                self.pick([")", ")", ")", "", "))"])
        if r < 0.7:
            return "var(--" + self.pick("abc") + self.pick(["", ", " + self.length(), ", var(--a)"]) + ")"
        if r < 0.78:
            return f'"{self.pick(UNICODE)}"' + self.pick(["", '"', "\\", "\\\n"])
        if r < 0.85:
            return self.pick(["url(", "url('", "url(data:,", "url(\"x", "url(  )", "\\", "\\0", "!important",
                              "! important", "!", ";;", "}", "{", "@", "/*", "*/", "<!--", "-->"])
        return " ".join(self.value(depth + 1) for _ in range(self.r.randrange(1, 4)))

    def selector(self, depth=0):
        parts = []
        for _ in range(self.r.randrange(1, 5)):
            r = self.r.random()
            if r < 0.3:
                parts.append(self.pick(TAGS))
            elif r < 0.45:
                parts.append("." + self.pick(["x", "y", "a-b", "\\31 23", "é", "-", "--"]))
            elif r < 0.55:
                parts.append("#" + self.pick(["a", "b", "1", "\\#"]))
            elif r < 0.65:
                parts.append("[" + self.pick(ATTRS) + self.pick(["", "=x", "^='a'", "$=\"b\"", "*=c i", "~=", "|=a", "=", "!="]) +
                             self.pick(["]", "]", "]", ""]))
            elif r < 0.8 and depth < 4:
                fn = self.pick([":not", ":is", ":where", ":has", ":nth-child", ":nth-of-type", ":nth-last-child",
                                ":lang", ":dir", ":host", ":matches", ":-x-bogus"])
                inner = self.selector(depth + 1) if fn not in (":nth-child", ":nth-of-type", ":nth-last-child") \
                    else self.pick(["2n+1", "odd", "-n+3", "n", "0", "+", "2n+", "99999999999n+1", "-0n-0"])
                parts.append(f"{fn}({inner}" + self.pick([")", ")", ")", ""]))
            elif r < 0.9:
                parts.append(self.pick([":first-child", ":last-child", ":hover", ":focus", ":root", ":empty",
                                        "::before", "::after", "::marker", "::selection", ":link", "*", "&", "|a",
                                        "*|*", ":", "::", ":::x"]))
            else:
                parts.append(self.pick([">", "+", "~", " ", ">>>", "||", ",", " , ,"]))
        return self.pick(["", " ", ">", " + "]).join(parts) if self.chance(0.3) else "".join(parts)

    def css(self):
        out = []
        for _ in range(self.r.randrange(1, 30)):
            r = self.r.random()
            if r < 0.72:
                decls = "".join(
                    f"{self.pick(PROPERTIES)}{self.pick([':', ':', ':', ''])}{self.value()}{self.pick([';', ';', ';', '', ';;'])}"
                    for _ in range(self.r.randrange(0, 8)))
                out.append(f"{self.selector()}{{{decls}{self.pick(['}', '}', '}', ''])}")
            elif r < 0.85:
                out.append(self.pick(["@media", "@supports", "@font-face", "@keyframes", "@import", "@charset",
                                      "@namespace", "@page", "@layer", "@container", "@property", "@bogus"])
                           + " " + self.pick(["(min-width:1px)", "screen and (", "x{", "\"a\"", "url(", "a b c", "", "not all"])
                           + "{" + self.pick([".a{color:red}", "", "@media{", ".a{", "}"]) + self.pick(["}", "}}", ""]))
            elif r < 0.92:
                out.append(self.pick(["/*", "*/", "<!--", "-->", "\\", "}", "{", ";", "\"", "'", "(", ")", "[", "]",
                                      "\x00", self.pick(UNICODE)]))
            else:
                n = self.depth()
                out.append((":not(" * n) + "a" + self.pick([")", ""]) * n if self.chance(0.5)
                           else "a{" + "b{" * n + "c:d" + "}" * self.pick([0, n]) + "}")
            if self.chance(0.1):
                out.append("--a:var(--b);--b:var(--a);x{width:var(--a)}")
        return self.pick(["\n", "", " "]).join(out)

    # --------------------------------------------------------------- HTML
    def attribute(self):
        name = self.pick(ATTRS) if self.chance(0.85) else self.pick(["", "=", "\"", "<", "a b", "é", "x" * 300])
        r = self.r.random()
        if name == "style" and r < 0.6:
            value = self.css_declarations()
        elif r < 0.3:
            value = self.pick(UNICODE) * self.r.randrange(1, 6)
        elif r < 0.4:
            value = "x" * self.pick([1000, 70000, 300000])
        else:
            value = self.pick(["", "a", "1", "x y z", "javascript:1", "#a", "//x", "data:,", "&amp;", "&#0;", "&bogus;",
                               "&#x110000;", "&#xD800;", "&#", "&", "\\", "'\"'", "a\nb", "a\x00b"])
        quote = self.pick(['"', "'", "", "`", '"', '"'])
        close = quote if not self.chance(0.08) else ""
        sep = self.pick([" ", " ", "\n", "\t", "", "/"])
        return f"{sep}{name}={quote}{value}{close}" if self.chance(0.9) else f"{sep}{name}"

    def css_declarations(self):
        return ";".join(f"{self.pick(PROPERTIES)}:{self.value()}" for _ in range(self.r.randrange(1, 5)))

    def element(self, depth=0):
        tag = self.pick(TAGS)
        attrs = "".join(self.attribute() for _ in range(self.r.randrange(0, 5)))
        r = self.r.random()
        if tag == "style":
            inner = self.css()
        elif tag == "script":
            inner = self.js()
        elif r < 0.5 and depth < 5:
            inner = "".join(self.node(depth + 1) for _ in range(self.r.randrange(0, 4)))
        else:
            inner = self.text()
        closing = self.pick([f"</{tag}>", f"</{tag}>", f"</{tag}>", "", f"</{self.pick(TAGS)}>", "</>", "</", f"</{tag}"])
        return f"<{tag}{attrs}{self.pick(['>', '>', '>', '/>', '', ' >'])}{inner}{closing}"

    def text(self):
        r = self.r.random()
        if r < 0.5:
            return self.pick(["hello", "A quick brown fox ", "lorem ipsum dolor sit amet " * 8]) + self.pick(UNICODE)
        if r < 0.7:
            return self.pick(["&amp;", "&lt;", "&#65;", "&#x1F3D4;", "&#0;", "&#x110000;", "&#xD800;", "&nbsp",
                              "&bogus;", "&", "&#", "&#x", "&amp", "&AMP;", "&notit;", "&" + "a" * 100])
        if r < 0.85:
            return self.pick(UNICODE) * self.r.randrange(1, 200)
        return "word " * self.r.randrange(1, 4000)

    def node(self, depth=0):
        r = self.r.random()
        if r < 0.65:
            return self.element(depth)
        if r < 0.8:
            return self.text()
        return self.pick(["<!--", "<!---->", "<!-->", "<!--->", "<!-- a -- b -->", "<!DOCTYPE", "<!DOCTYPE html",
                          "<![CDATA[", "<![CDATA[x]]>", "<?php x ?>", "<?", "<!", "</", "<", "<>", "< a>", "<a<b>",
                          "<a b='", "<a b=\"", "<script>", "<style>", "<textarea>", "<title>", "</script>",
                          "<svg><foreignObject><div>", "<table><div>", "<select><div>", "<p><p><p>", "<a><a>",
                          "<template><div>", "<noscript>", "\x00", "\x80\xff"])

    def html(self):
        parts = [self.pick(["<!DOCTYPE html>", "", "<!doctype html public \"x\">", "<?xml version='1.0'?>"])]
        r = self.r.random()
        if r < 0.5:
            parts += [self.node() for _ in range(self.r.randrange(1, 40))]
        elif r < 0.65:  # extreme depth
            tag, n = self.pick(["div", "span", "b", "table", "ul", "svg", "p", "a", "blockquote", "g"]), self.depth()
            parts.append(f"<{tag}>" * n + "x" + (f"</{tag}>" * n if self.chance(0.5) else ""))
        elif r < 0.8:  # extreme width
            tag, n = self.pick(["div", "span", "li", "p", "td", "b", "i", "br"]), self.pick([1000, 20000, 150000])
            parts.append(f"<{tag}>{self.pick(['x', 'ab c', ''])}</{tag}>" * n)
        elif r < 0.9:  # deep inline formatting / adoption agency stress
            parts.append("<b><i><u><a><em><strong>" * self.pick([10, 500, 5000]) + "x" + "</b></i>" * self.pick([1, 500]))
        else:
            parts.append(self.raw_bytes_text())
        if self.chance(0.4):
            parts.append(f"<style>{self.css()}</style>")
        if self.chance(0.3):
            parts.append(f"<script>{self.js()}</script>")
        return "".join(parts)

    def raw_bytes_text(self):
        return "".join(chr(self.r.randrange(0, 0x3000)) if self.chance(0.9) else chr(self.r.randrange(0x3000, 0x10000))
                       for _ in range(self.r.randrange(10, 2000)))

    # ---------------------------------------------------------------- JS
    def js_soup(self):
        return " ".join(self.pick(JS_TOKENS) for _ in range(self.r.randrange(3, 400)))

    def nest(self, open_, close, core="1"):
        n = self.depth()
        return open_ * n + core + (close * n if self.chance(0.85) else "")

    def js_stress(self):
        n = self.pick([10, 100, 1000, 10000, 100000])
        templates = [
            lambda: self.nest("(", ")"),
            lambda: self.nest("[", "]"),
            lambda: "var x = " + self.nest("{a:", "}") + ";",
            lambda: self.nest("function(){", "}", "1") + ";",
            lambda: self.nest("-", "", "1") + ";",
            lambda: self.nest("!", "", "0") + ";",
            lambda: "var s = " + "+".join(["1"] * n) + ";",
            lambda: "var s = " + " ".join(["a" + str(i) + "=1," for i in range(min(n, 5000))]) + "z;",
            lambda: "if(0){}" + " else if(0){}" * n,
            lambda: "var a = " + "a." * n + "a;",
            lambda: "x = `" + "${`" * min(n, 20000) + "`" * min(n, 20000),
            lambda: "while(true){}",
            lambda: "for(;;);",
            lambda: "function f(){return f()} f();",
            lambda: "function f(n){return n?f(n-1)+1:0} print(f(%d));" % n,
            lambda: "var a=[]; while(true){a.push(a)}",
            lambda: "var a=[]; for(var i=0;i<%d;i++){a.push('xxxxxxxxxxxxxxxx'+i)} print(a.length);" % (n * 100),
            lambda: "var s='x'; for(var i=0;i<40;i++){s+=s} print(s.length);",
            lambda: "var s='x'; for(var i=0;i<%d;i++){s=s+'xx'} print(s.length);" % (n * 10),
            lambda: "var a=new Array(%s); print(a.length);" % self.pick(["4294967295", "4294967296", "-1", "1e10", "0.5", "NaN"]),
            lambda: "var a=[]; a[%s]=1; print(a.length);" % self.pick(["4294967294", "4294967295", "4294967296", "-1", "1e300"]),
            lambda: "print(/(a+)+$/.test('%s!'));" % ("a" * self.pick([20, 28, 40, 5000])),
            lambda: "print(/%s/.test('x'));" % self.pick(["[", "(", "(?<", "a{2,1}", "\\", "(?=a)*", "[b-a]", "\\1(a)",
                                                          "(a|b|c|d)*e", "(?:a*)*b", "\\p{Foo}", "x{99999999999}"]),
            lambda: "var r=new RegExp(%s,%s); print(r.source);" % (json.dumps(self.js_soup()[:40]), json.dumps(self.pick(["", "g", "gg", "z", "u", "y", "s"]))),
            lambda: "print(%s);" % self.pick(["2**1024", "-(2**1024)", "1/0", "0/0", "1e999", "5%0", "1<<31", "1<<32", "-1>>>0",
                                              "~~1e20", "0.1+0.2", "9007199254740993", "-0", "1/-0", "2**53+1", "(-8)**(1/3)",
                                              "0x7fffffff|0", "1e21+''", "(1e21).toFixed(2)", "(0.000001234).toString()"]),
            lambda: "print('abc'.slice(%s,%s), 'abc'.indexOf('', %s));" % (
                self.pick(["-1", "1e20", "NaN", "Infinity", "-Infinity"]),
                self.pick(["-1", "1e20", "NaN", "Infinity"]), self.pick(["-1", "1e20", "NaN"])),
            lambda: "var a={}; a.__proto__=a; print(a.x);",
            lambda: "var a={valueOf:function(){throw 1},toString:function(){return a}}; print(a+1);",
            lambda: "var o={get x(){return this.x}}; print(o.x);",
            lambda: "print('\\ud800'.length, '\\u{110000}', '\\x', '\\u12');",
            lambda: "label: for(;;){ break label; continue label2; }",
            lambda: "try{ try{ throw 1 }finally{ return } }catch(e){} ",
            lambda: "function f(){ arguments.callee(); } f();",
            lambda: "var f=function g(){ return g }; print(f()()()()());",
            lambda: "var a=[1,2,3]; for(var i in a){a.push(i)}",
            lambda: "var a=[1,2,3]; a.forEach(function(x){a.push(x)});",
            lambda: "var d=new Date(%s); print(d.getTime());" % self.pick(["NaN", "8.64e15", "8.64e15+1", "-8.64e15", "1e300", "'x'"]),
            lambda: "print(Math.%s(%s));" % (self.pick(["floor", "pow", "sqrt", "max", "min", "round", "abs", "random", "atan2", "log"]),
                                           self.pick(["NaN", "1e308", "-1e308", "Infinity", "-0", "'a'", "[]", "{}"])),
            lambda: "var m=new Map(); for(var i=0;i<%d;i++){m.set(i,i)} print(m.size);" % (n * 20),
            lambda: "var s=new Set([1,1,NaN,NaN,0,-0]); print(s.size);",
            lambda: "print(typeof Symbol(), Symbol('a').toString());",
            lambda: "class A extends A {}",
            lambda: "class A { constructor(){ super() } }",
            lambda: "function* g(){ yield* g() } g().next();",
            lambda: "async function f(){ await f() } f();",
            lambda: "var o={}; Object.defineProperty(o,'x',{get:function(){return o.x}}); print(o.x);",
            lambda: "print(([]+{}), ([]+[]), (typeof null), ([1,[2,[3,[4]]]]+''));",
        ]
        return self.pick(templates)()

    def dom_stress(self):
        n = self.pick([10, 200, 3000])
        templates = [
            "var a=document.createElement('div'); try{ a.appendChild(a); }catch(e){} print(a.childNodes.length);",
            "var a=document.createElement('div'); var b=document.createElement('p'); a.appendChild(b); try{ b.appendChild(a) }catch(e){}",
            "try{ document.body.appendChild(document.body); }catch(e){}",
            "var p=document.body; for(var i=0;i<%d;i++){ var d=document.createElement('div'); p.appendChild(d); p=d; }" % (n * 10),
            "for(var i=0;i<%d;i++){ document.body.appendChild(document.createElement('span')); }" % (n * 50),
            "var s=document.querySelector(%s); " % json.dumps(self.selector()),
            "var s=document.querySelectorAll(%s); print(s.length);" % json.dumps(self.selector()),
            "var e=document.createElement(%s); document.body.appendChild(e);" % json.dumps(self.pick(TAGS + ["", "a b", "1", "é", "<", "svg:rect"])),
            "document.body.style.%s=%s;" % (self.pick(["width", "color", "margin", "display", "cssText", "transform", "fontSize"]), json.dumps(self.value())),
            "document.body.setAttribute(%s,%s);" % (json.dumps(self.pick(ATTRS + ["", "a b", "1", "<"])), json.dumps(self.value())),
            "var c=document.createElement('canvas'); c.width=%s; c.height=%s; var g=c.getContext('webgl'); " % (self.pick(["0", "1", "1e9", "-1", "NaN", "65536", "300"]), self.pick(["0", "1", "1e9", "-1", "NaN", "65536", "150"])),
            "var c=document.createElement('canvas'); document.body.appendChild(c); var g=c.getContext('webgl'); if(g){ g.clearColor(%s,%s,%s,%s); g.clear(g.COLOR_BUFFER_BIT); }" % ((self.pick(NUMBERS),) * 4),
            "document.body.addEventListener(%s, %s);" % (json.dumps(self.pick(["click", "", "x", "\u0000"])), self.pick(["null", "1", "function(){}", "{}", "undefined", "'a'"])),
            "document.body.addEventListener('click', function f(){ document.body.dispatchEvent && document.body.dispatchEvent(); f(); });",
            "setTimeout(function f(){ setTimeout(f, 0) }, 0);",
            "var e=document.getElementById(%s); e.x = 1;" % json.dumps(self.pick(["a", "", "nope"])),
            "document.title = %s; document.body.textContent = %s;" % ((json.dumps(self.pick(UNICODE) * 50),) * 2),
            "print(navigator.language, navigator.languages.length, window.self === window);",
            "document.body.innerHTML = %s;" % json.dumps(self.html()[:2000]),
        ]
        return self.pick(templates)

    def js(self):
        r = self.r.random()
        if r < 0.4:
            return self.js_soup()
        if r < 0.85:
            return self.js_stress()
        return self.js_stress() + "\n" + self.js_soup()

    def page_js(self):
        parts = []
        for _ in range(self.r.randrange(1, 4)):
            parts.append(self.dom_stress() if self.chance(0.7) else self.js())
        return "<!doctype html><body><div id=a>x</div>" + "".join(f"<script>{p}</script>" for p in parts)


def mutate(rnd, data):
    """Byte-level mutation of a seed document."""
    data = bytearray(data)
    interesting = [b"<", b">", b"\"", b"'", b"{", b"}", b"(", b")", b"</", b"<!--", b"&#", b"\x00", b"\xff\xfe",
                   b"\xc3", b"\xf0\x9f", b"9" * 40, b"-1", b"1e999", b"calc(", b"url(", b"var(--", b";", b"/*"]
    for _ in range(rnd.randrange(1, 40)):
        if not data:
            break
        op, pos = rnd.randrange(6), rnd.randrange(len(data))
        if op == 0:
            data[pos] = rnd.randrange(256)
        elif op == 1:
            del data[pos:pos + rnd.randrange(1, 200)]
        elif op == 2:
            data[pos:pos] = rnd.choice(interesting)
        elif op == 3:
            chunk = data[pos:pos + rnd.randrange(1, 2000)]
            data[pos:pos] = chunk * rnd.randrange(2, 20)
        elif op == 4:
            data[pos] ^= 1 << rnd.randrange(8)
        else:
            del data[pos:]
    return bytes(data[:3_000_000])


# ------------------------------------------------------------------ cases

def build_case(seed, index, gust, work, fixtures):
    """Return (kind, argv, stdin_bytes, input_path, input_bytes) for one case, deterministically."""
    rnd = random.Random(f"{seed}/{index}")
    gen = Gen(rnd)
    kind = rnd.choices([k for k, _ in KINDS], [w for _, w in KINDS])[0]
    base = work / f"case-{index}"
    stdin = None
    out_png = f"{base}.png"
    if kind in ("html", "css", "page-js", "mutated-fixture", "viewport", "session", "screenshot"):
        suffix = ".html"
    elif kind == "js":
        suffix = ".js"
    else:
        suffix = ".txt"
    path = Path(f"{base}{suffix}")

    if kind == "html":
        data = gen.html().encode("utf-8", errors="surrogatepass")
        argv = [str(gust), "measure", str(path)]
    elif kind == "css":
        data = f"<!doctype html><style>{gen.css()}</style><body>{''.join(gen.node() for _ in range(8))}".encode()
        argv = [str(gust), "measure", str(path)]
    elif kind == "js":
        data = gen.js().encode("utf-8", errors="surrogatepass")
        argv = [str(gust), "js", str(path)]
    elif kind == "page-js":
        data = gen.page_js().encode()
        argv = [str(gust), "measure", str(path)]
    elif kind == "mutated-fixture":
        seed_file = rnd.choice(fixtures)
        data = mutate(rnd, seed_file.read_bytes())
        argv = [str(gust), "measure", str(path)]
    elif kind == "viewport":
        data = gen.html().encode("utf-8", errors="surrogatepass")[:20000]
        dims = lambda: rnd.choice(["0", "1", "-1", "3", "800", "4096", "16384", "65535", "65536", "1e9", "NaN",
                                   "inf", "-inf", "0.5", "99999999999999999999", "abc", ""])  # noqa: E731
        scale = rnd.choice(["1", "2", "0", "-1", "0.001", "1000", "1e9", "NaN", "inf", "0.5", "3.7", "x"])
        argv = [str(gust), "measure", str(path), dims(), dims(), scale]
    elif kind == "session":
        data = gen.html().encode("utf-8", errors="surrogatepass")[:50000]
        lines = []
        for _ in range(rnd.randrange(1, 12)):
            r = rnd.random()
            if r < 0.4:
                lines.append(f"paint {base}-s{len(lines)}.png")
            elif r < 0.7:
                lines.append(f"click {rnd.choice(['0', '10', '-5', '400.5', 'NaN', 'inf', '1e308', 'x'])} "
                             f"{rnd.choice(['0', '10', '-5', '300', 'NaN', '1e308', ''])} {base}-c{len(lines)}.png")
            elif r < 0.85:
                lines.append(rnd.choice(["", "paint", "paint ", "click", "click 1", "click 1 2", "quit extra", "PAINT x",
                                         "\x00", "paint " + "a" * 5000, "click 1 2 " + "b" * 3000, "é" * 100]))
            else:
                lines.append("".join(chr(rnd.randrange(32, 0x500)) for _ in range(rnd.randrange(1, 300))))
        stdin = ("\n".join(lines) + "\n").encode("utf-8")
        argv = [str(gust), "session", str(path), "400", "300", "1"]
    elif kind == "screenshot":
        data = gen.html().encode("utf-8", errors="surrogatepass")[:300000]
        argv = [str(gust), "screenshot", str(path), out_png, rnd.choice(["800", "1", "3", "2000"]),
                rnd.choice(["600", "1", "3", "2000"]), rnd.choice(["1", "2", "0.5"])]
    else:  # fetch: invalid URLs and refused loopback connections only
        url = rnd.choice(["", "x", "http://example.com/", "https://", "https:///", "https://user:pw@example.com/",
                          "https://[::1", "https://127.0.0.1:1/", "https://localhost:1/", "https://0.0.0.0:9/",
                          "ftp://example.com/", "file:///etc/passwd", "https://exa mple.com/", "https://" + "a" * 5000 + ".test/",
                          "https://\u00e9.test:99999/", "javascript:1", "https://127.0.0.1:1/" + "%" * 40,
                          "https://127.0.0.1:1/?" + "q" * 100000])
        data = url.encode()
        argv = [str(gust), "fetch", url]
    return kind, argv, stdin, path, data


def judge(result, max_rss_mb):
    """Return a failure label, or None when the run is acceptable."""
    stderr = text(result["stderr"])
    if result["timed_out"]:
        return "hang"
    if result["mem_exceeded"]:
        return "memory"
    if result["crashed"]:
        return f"crash:{result['signal']}"
    if any(marker in stderr for marker in PANIC_MARKERS) or result["returncode"] == 101:
        return "panic"
    if result["returncode"] not in (0, 1):
        return f"exit:{result['returncode']}"
    if result["maxrss_bytes"] > max_rss_mb * 1024 * 1024:
        return "memory"
    return None


def run_case(args, gust, work, fixtures, index):
    kind, argv, stdin, path, data = build_case(args.seed, index, gust, work, fixtures)
    path.write_bytes(data)
    result = run_limited(argv, args.timeout, stdin_bytes=stdin, mem_limit_mb=args.mem_limit_mb,
                         env={**os.environ, "RUST_BACKTRACE": "0"})
    failure = judge(result, args.mem_limit_mb)
    if failure == "hang":
        # Re-run with a longer allowance. A run that is merely slow (superlinear work) is reported as
        # "slow", one that still does not finish as "hang", and one that now finishes inside the
        # normal timeout was load noise.
        again = run_limited(argv, args.timeout * 3, stdin_bytes=stdin, mem_limit_mb=args.mem_limit_mb)
        second = judge(again, args.mem_limit_mb)
        if second is None:
            failure = None if again["elapsed_s"] < args.timeout else "slow"
        else:
            failure = second
        result = again
    elif failure == "memory":
        again = run_limited(argv, args.timeout, stdin_bytes=stdin, mem_limit_mb=args.mem_limit_mb)
        failure = judge(again, args.mem_limit_mb)
        result = again if failure else result
    return {
        "index": index, "kind": kind, "argv": argv, "input": path, "input_bytes": len(data),
        "failure": failure, "returncode": result["returncode"], "elapsed_s": round(result["elapsed_s"], 3),
        "maxrss_mb": round(result["maxrss_bytes"] / 1e6, 1), "stderr": text(result["stderr"])[-300:],
        "stdin": stdin,
    }


def save_finding(args, record, gust):
    FINDINGS.mkdir(parents=True, exist_ok=True)
    stem = f"seed{args.seed}-case{record['index']}-{record['kind']}-{record['failure'].replace(':', '_')}"
    saved = FINDINGS / (stem + record["input"].suffix)
    shutil.copyfile(record["input"], saved)
    replay = f"python3 tools/test/fuzz_smoke.py --seed {args.seed} --replay {args.seed}:{record['index']}"
    (FINDINGS / (stem + ".txt")).write_text(
        f"failure: {record['failure']}\nreturncode: {record['returncode']}\nmax RSS: {record['maxrss_mb']} MB\n"
        f"command: {' '.join(record['argv'])}\nreplay: {replay}\ninput: {saved}\nstderr tail:\n{record['stderr']}\n")
    return saved, replay


def parse_args():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--seed", default="1", help="PRNG seed (any string; default 1)")
    p.add_argument("--cases", type=int, default=400, help="number of cases (default 400)")
    p.add_argument("--start", type=int, default=0, help="first case index (default 0)")
    p.add_argument("--replay", metavar="SEED:INDEX", help="regenerate and run exactly one case, keeping its input")
    p.add_argument("--kind", action="append", choices=[k for k, _ in KINDS], help="only these case kinds")
    p.add_argument("--time-budget", type=float, help="stop starting new cases after this many seconds")
    p.add_argument("--timeout", type=float, default=10.0, help="seconds per case before it counts as a hang")
    p.add_argument("--mem-limit-mb", type=int, default=1024, help="resident memory ceiling per case")
    p.add_argument("--jobs", type=int, default=min(6, os.cpu_count() or 2))
    p.add_argument("--binary", type=Path, help="Gust binary (default target/release/gust)")
    p.add_argument("--json", type=Path, default=ROOT / "target/fuzz-report.json")
    p.add_argument("--keep", action="store_true", help="keep the generated inputs of passing cases too")
    p.add_argument("--known", type=Path, default=KNOWN,
                   help="JSON map of already-reported findings that do not fail the run "
                        "(default tests/data/fuzz-known.json)")
    p.add_argument("--update-known", action="store_true", help="record this run's findings as known; exit 0")
    args = p.parse_args()
    if args.replay:
        seed, _, idx = args.replay.rpartition(":")
        if not seed or not idx.isdigit():
            p.error("--replay expects SEED:INDEX")
        args.seed, args.start, args.cases, args.keep = seed, int(idx), 1, True
    return args


def main():
    args = parse_args()
    gust = find_gust(args.binary)
    fixtures = sorted(FIXTURES.glob("*.html")) + sorted((FIXTURES / "react-compat").glob("*.html"))
    if args.kind:  # restrict kinds by temporarily zeroing the others
        global KINDS
        KINDS = tuple((k, w if k in args.kind else 0) for k, w in KINDS)
    work = Path(tempfile.mkdtemp(prefix="gust-fuzz-"))
    if args.keep or args.replay:
        work = ROOT / "target/fuzz-work"
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
    deadline = time.monotonic() + args.time_budget if args.time_budget else None
    indices = range(args.start, args.start + args.cases)
    started = time.monotonic()
    findings, records = [], []

    def task(index):
        if deadline and time.monotonic() > deadline:
            return None
        record = run_case(args, gust, work, fixtures, index)
        if not record["failure"] and not args.keep:
            for leftover in work.glob(f"case-{index}*"):
                leftover.unlink(missing_ok=True)
        return record

    print(f"Fuzzing {gust.name}: seed={args.seed} cases={args.start}..{args.start + args.cases - 1} "
          f"jobs={args.jobs} timeout={args.timeout}s mem<={args.mem_limit_mb}MB", flush=True)
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for record in pool.map(task, indices):
            if record is None:
                continue
            records.append(record)
            if record["failure"]:
                saved, replay = save_finding(args, record, gust)
                findings.append(record)
                print(f"FINDING case {record['index']} [{record['kind']}] {record['failure']} "
                      f"(exit {record['returncode']}, {record['elapsed_s']}s, {record['maxrss_mb']} MB)\n"
                      f"  input: {saved}\n  replay: {replay}", flush=True)
    if not (args.keep or args.replay):
        shutil.rmtree(work, ignore_errors=True)

    known = json.loads(args.known.read_text()) if args.known and args.known.exists() else {}

    def key(record):
        return f"{args.seed}:{record['index']}"

    def family(label):
        # "slow" and "hang" differ only by how loaded the machine was, so they match each other.
        return "time" if label in ("slow", "hang") else label

    new_findings = [f for f in findings
                    if family(known.get(key(f), {}).get("failure")) != family(f["failure"])]
    known_hits = [f for f in findings if f not in new_findings]
    ran = {key(r) for r in records}
    still_failing = {key(f) for f in findings}
    fixed = sorted(k for k in known if k in ran and k not in still_failing)

    by_kind = collections.defaultdict(lambda: collections.Counter())
    for r in records:
        by_kind[r["kind"]]["cases"] += 1
        by_kind[r["kind"]]["clean_error" if r["returncode"] == 1 and not r["failure"] else
                           "failed" if r["failure"] else "ok"] += 1
    elapsed = time.monotonic() - started
    peak = max((r["maxrss_mb"] for r in records), default=0)
    slowest = max((r["elapsed_s"] for r in records if not r["failure"]), default=0)
    summary = {
        "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC"),
        "seed": args.seed, "cases_run": len(records), "findings": len(findings),
        "new_findings": len(new_findings), "known_findings": len(known_hits), "known_now_fixed": fixed,
        "wall_s": round(elapsed, 1), "peak_rss_mb": peak, "slowest_passing_case_s": slowest,
        "by_kind": {k: dict(v) for k, v in by_kind.items()},
        "failures": [{"case": key(f), "kind": f["kind"], "failure": f["failure"], "input_bytes": f["input_bytes"],
                      "elapsed_s": f["elapsed_s"], "known": f in known_hits} for f in findings],
    }
    args.json.parent.mkdir(parents=True, exist_ok=True)
    args.json.write_text(json.dumps(summary, indent=2) + "\n")
    print(f"\n{len(records)} cases in {elapsed:.1f}s, peak RSS {peak} MB, slowest passing case {slowest}s")
    print(f"{len(findings)} finding(s): {len(new_findings)} new, {len(known_hits)} already known")
    if fixed:
        print(f"Known findings that no longer reproduce (remove from {args.known.name}): {', '.join(fixed)}")
    for kind, counts in sorted(by_kind.items()):
        print(f"  {kind:<16} {counts['cases']:>4} cases: {counts['ok']} ok, {counts['clean_error']} clean error, "
              f"{counts['failed']} failed")
    print(f"Report: {args.json}")
    if args.update_known:
        kept = {k: v for k, v in known.items() if k not in ran}
        kept.update({key(f): {"kind": f["kind"], "failure": f["failure"], "input_bytes": f["input_bytes"]}
                     for f in findings})
        args.known.parent.mkdir(parents=True, exist_ok=True)
        args.known.write_text(json.dumps(dict(sorted(kept.items())), indent=1) + "\n")
        print(f"Known findings written: {args.known}")
        return 0
    return 1 if new_findings else 0


if __name__ == "__main__":
    sys.exit(main())
