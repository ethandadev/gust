#!/usr/bin/env python3
"""Count which web-platform names a page script can see in Gust.

Builds one HTML page that evaluates `typeof <name>` for a fixed list of window
globals, constructors, document, element, navigator, location, history, screen,
performance and console members, runs it with `gust measure` and prints how many
names are present and which are missing. The result travels out of the page
through an uncaught error, because `gust measure` prints those.

    python3 tools/test/web_api_probe.py [--gust target/release/gust] [--json] [--missing]

This is the probe behind the numbers in docs/YOUTUBE-BLOCKERS.md ("Progress").
It is a reproduction, not the original list, so absolute counts differ from the
first measurement; compare runs of this script with each other.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]

WINDOW = """
window self globalThis top parent frames document navigator location history screen
performance console localStorage sessionStorage indexedDB caches crypto customElements
visualViewport innerWidth innerHeight outerWidth outerHeight devicePixelRatio scrollX scrollY
pageXOffset pageYOffset screenX screenY name closed origin isSecureContext length opener
frameElement trustedTypes
setTimeout clearTimeout setInterval clearInterval requestAnimationFrame cancelAnimationFrame
requestIdleCallback cancelIdleCallback queueMicrotask structuredClone atob btoa fetch
matchMedia getComputedStyle scrollTo scrollBy scroll open close focus blur postMessage alert
confirm prompt print getSelection addEventListener removeEventListener dispatchEvent
reportError createImageBitmap stop
Event CustomEvent UIEvent MouseEvent KeyboardEvent PointerEvent TouchEvent FocusEvent InputEvent
WheelEvent MessageEvent ErrorEvent PromiseRejectionEvent ProgressEvent StorageEvent PopStateEvent
HashChangeEvent PageTransitionEvent CloseEvent AnimationEvent TransitionEvent ClipboardEvent
DragEvent CompositionEvent EventTarget
Node Element HTMLElement Document DocumentFragment ShadowRoot Text Comment CharacterData Attr
NamedNodeMap NodeList HTMLCollection DOMTokenList DOMStringMap DOMParser XMLSerializer Range
Selection TreeWalker NodeIterator NodeFilter DOMImplementation
MutationObserver MutationRecord IntersectionObserver ResizeObserver PerformanceObserver
HTMLDivElement HTMLSpanElement HTMLAnchorElement HTMLButtonElement HTMLInputElement
HTMLFormElement HTMLImageElement HTMLScriptElement HTMLLinkElement HTMLStyleElement
HTMLTemplateElement HTMLSlotElement HTMLVideoElement HTMLAudioElement HTMLMediaElement
HTMLCanvasElement HTMLIFrameElement HTMLSelectElement HTMLTextAreaElement HTMLBodyElement
HTMLHeadElement HTMLHtmlElement HTMLUnknownElement HTMLLabelElement HTMLOptionElement
SVGElement SVGSVGElement
URL URLSearchParams Blob File FileReader FormData Headers Request Response AbortController
AbortSignal TextEncoder TextDecoder ReadableStream WritableStream TransformStream
MessageChannel MessagePort BroadcastChannel Worker XMLHttpRequest XMLHttpRequestEventTarget
XMLHttpRequestUpload WebSocket EventSource Image Audio Option FontFace FontFaceSet
CSSStyleSheet CSSStyleDeclaration CSSRule CSSRuleList CSSStyleRule CSSMediaRule StyleSheet
StyleSheetList MediaQueryList MediaQueryListEvent DOMRect DOMRectReadOnly DOMPoint DOMMatrix
DOMException Path2D CanvasRenderingContext2D ImageData ImageBitmap OffscreenCanvas
CanvasGradient WebGLRenderingContext AudioContext MediaSource SourceBuffer TimeRanges
MediaError Notification Storage Crypto SubtleCrypto CryptoKey PerformanceEntry PerformanceMark
PerformanceMeasure PerformanceNavigationTiming PerformanceResourceTiming Performance
Intl WebAssembly BigInt DataView Uint32Array Int32Array Float64Array Uint8ClampedArray
Reflect Proxy WeakRef Symbol Map Set WeakMap WeakSet Promise
TrustedHTML TrustedScriptURL TrustedTypePolicy
""".split()

DOCUMENT = """
head body documentElement readyState currentScript cookie referrer URL documentURI domain title
characterSet charset contentType compatMode doctype defaultView scrollingElement hidden
visibilityState activeElement forms images links scripts styleSheets fonts adoptedStyleSheets
designMode dir lastModified location implementation fullscreenElement
createElement createElementNS createTextNode createComment createDocumentFragment createEvent
createRange createTreeWalker createNodeIterator createAttribute importNode adoptNode
getElementById getElementsByTagName getElementsByClassName getElementsByName querySelector
querySelectorAll elementFromPoint elementsFromPoint hasFocus execCommand getSelection open
close write writeln addEventListener removeEventListener dispatchEvent append prepend
replaceChildren exitFullscreen
""".split()

ELEMENT = """
id className classList dataset attributes style innerHTML outerHTML textContent innerText
children childNodes firstChild lastChild firstElementChild lastElementChild nextSibling
previousSibling nextElementSibling previousElementSibling parentNode parentElement
childElementCount nodeType nodeName nodeValue tagName localName namespaceURI prefix
isConnected ownerDocument tabIndex title lang dir hidden draggable contentEditable slot
getAttribute setAttribute removeAttribute hasAttribute hasAttributes getAttributeNames
toggleAttribute getAttributeNS setAttributeNS removeAttributeNS getAttributeNode
querySelector querySelectorAll matches closest contains cloneNode appendChild insertBefore
removeChild replaceChild append prepend before after replaceWith remove replaceChildren
insertAdjacentHTML insertAdjacentElement insertAdjacentText getBoundingClientRect
getClientRects getElementsByTagName getElementsByClassName offsetWidth offsetHeight offsetTop
offsetLeft offsetParent clientWidth clientHeight clientTop clientLeft scrollWidth scrollHeight
scrollTop scrollLeft scrollIntoView scrollTo scrollBy focus blur click attachShadow shadowRoot
assignedSlot animate getAnimations getRootNode isEqualNode isSameNode normalize
compareDocumentPosition hasChildNodes checkVisibility addEventListener removeEventListener
dispatchEvent onclick onload onerror setPointerCapture releasePointerCapture
""".split()

NAVIGATOR = """
userAgent platform vendor language languages cookieEnabled onLine hardwareConcurrency
deviceMemory maxTouchPoints sendBeacon serviceWorker mediaDevices mediaCapabilities connection
storage permissions clipboard userAgentData geolocation appVersion appName product
doNotTrack webdriver plugins mimeTypes vibrate javaEnabled pdfViewerEnabled
""".split()

LOCATION = """
href origin protocol host hostname port pathname search hash assign replace reload toString
""".split()

HISTORY = "length state scrollRestoration pushState replaceState back forward go".split()
SCREEN = "width height availWidth availHeight colorDepth pixelDepth orientation".split()
PERFORMANCE = """
now mark measure timing getEntries getEntriesByType getEntriesByName clearMarks clearMeasures
timeOrigin navigation toJSON memory clearResourceTimings setResourceTimingBufferSize
""".split()
CONSOLE = """
log info warn error debug trace assert clear count countReset dir dirxml group groupCollapsed
groupEnd table time timeEnd timeLog
""".split()

GROUPS = [
    ("window", "window_", WINDOW),
    ("document", "document.", DOCUMENT),
    ("element", "__el.", ELEMENT),
    ("navigator", "navigator.", NAVIGATOR),
    ("location", "location.", LOCATION),
    ("history", "history.", HISTORY),
    ("screen", "screen.", SCREEN),
    ("performance", "performance.", PERFORMANCE),
    ("console", "console.", CONSOLE),
]


def build_page():
    groups = [
        {"group": group, "prefix": prefix, "names": names} for group, prefix, names in GROUPS
    ]
    source = """
var __groups = %s;
var __out = {};
var __el;
try { __el = document.createElement('div'); } catch (e) { __el = {}; }
for (var gi = 0; gi < __groups.length; gi++) {
  var g = __groups[gi], present = [], missing = [];
  for (var ni = 0; ni < g.names.length; ni++) {
    var n = g.names[ni], t;
    try {
      if (g.prefix === 'window_') t = typeof eval(n);
      else t = typeof eval(g.prefix + n);
    } catch (e) { t = 'undefined'; }
    (t === 'undefined' ? missing : present).push(n);
  }
  __out[g.group] = {present: present.length, missing: missing};
}
throw new Error('R:' + JSON.stringify(__out));
""" % json.dumps(groups)
    return "<!doctype html><html><body><script>%s</script></body></html>" % source


def probe(gust):
    with tempfile.TemporaryDirectory() as directory:
        page = Path(directory) / "probe.html"
        page.write_text(build_page(), encoding="utf-8")
        result = subprocess.run(
            [str(gust), "measure", str(page)], capture_output=True, text=True, timeout=120
        )
    for line in result.stderr.splitlines():
        marker = line.find("R:{")
        if marker >= 0:
            return json.loads(line[marker + 2 :])
    raise SystemExit("probe did not report: " + result.stderr[-2000:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--missing", action="store_true", help="list the missing names")
    args = parser.parse_args()
    out = probe(args.gust)
    present = sum(group["present"] for group in out.values())
    missing = sum(len(group["missing"]) for group in out.values())
    if args.json:
        print(json.dumps({"present": present, "missing": missing, "groups": out}, indent=1))
        return
    for name, group in out.items():
        total = group["present"] + len(group["missing"])
        print("%-12s %3d / %3d present" % (name, group["present"], total))
        if args.missing and group["missing"]:
            print("    missing: " + " ".join(group["missing"]))
    print("TOTAL        %3d present, %3d missing, %3d names" % (present, missing, present + missing))


if __name__ == "__main__":
    main()
