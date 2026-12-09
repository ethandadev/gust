//! Host classes: the DOM interface names a page can see, how they relate to markup, and
//! which host objects belong to which class.
//!
//! The interpreter represents DOM nodes as opaque ids, so `instanceof`, `.prototype` and
//! method lookup all go back through these tables. Tag-specific element classes
//! (`HTMLInputElement`, ...) are table rows; the generic ones (`Node`, `Element`, ...)
//! are matched on the node kind.

use super::super::html::Kind;

/// First function id of the constructors in [`CONSTRUCTORS`].
pub(super) const CONSTRUCTOR_BASE: u64 = 1 << 43;

/// Element classes bound to specific tag names. A tag that appears in no row is an
/// `HTMLUnknownElement` (or `HTMLElement` for a valid custom element name).
const TAG_CLASSES: &[(&str, &[&str])] = &[
    ("HTMLAnchorElement", &["a"]),
    ("HTMLAreaElement", &["area"]),
    ("HTMLAudioElement", &["audio"]),
    ("HTMLBaseElement", &["base"]),
    ("HTMLBodyElement", &["body"]),
    ("HTMLBRElement", &["br"]),
    ("HTMLButtonElement", &["button"]),
    ("HTMLCanvasElement", &["canvas"]),
    ("HTMLDataElement", &["data"]),
    ("HTMLDetailsElement", &["details"]),
    ("HTMLDialogElement", &["dialog"]),
    ("HTMLDivElement", &["div"]),
    ("HTMLDListElement", &["dl"]),
    ("HTMLEmbedElement", &["embed"]),
    ("HTMLFieldSetElement", &["fieldset"]),
    ("HTMLFormElement", &["form"]),
    ("HTMLHeadElement", &["head"]),
    ("HTMLHeadingElement", &["h1", "h2", "h3", "h4", "h5", "h6"]),
    ("HTMLHRElement", &["hr"]),
    ("HTMLHtmlElement", &["html"]),
    ("HTMLIFrameElement", &["iframe"]),
    ("HTMLImageElement", &["img"]),
    ("HTMLInputElement", &["input"]),
    ("HTMLLabelElement", &["label"]),
    ("HTMLLegendElement", &["legend"]),
    ("HTMLLIElement", &["li"]),
    ("HTMLLinkElement", &["link"]),
    ("HTMLMapElement", &["map"]),
    ("HTMLMetaElement", &["meta"]),
    ("HTMLMeterElement", &["meter"]),
    ("HTMLModElement", &["ins", "del"]),
    ("HTMLObjectElement", &["object"]),
    ("HTMLOListElement", &["ol"]),
    ("HTMLOptGroupElement", &["optgroup"]),
    ("HTMLOptionElement", &["option"]),
    ("HTMLOutputElement", &["output"]),
    ("HTMLParagraphElement", &["p"]),
    ("HTMLPictureElement", &["picture"]),
    ("HTMLPreElement", &["pre"]),
    ("HTMLProgressElement", &["progress"]),
    ("HTMLQuoteElement", &["blockquote", "q"]),
    ("HTMLScriptElement", &["script"]),
    ("HTMLSelectElement", &["select"]),
    ("HTMLSlotElement", &["slot"]),
    ("HTMLSourceElement", &["source"]),
    ("HTMLSpanElement", &["span"]),
    ("HTMLStyleElement", &["style"]),
    ("HTMLTableCaptionElement", &["caption"]),
    ("HTMLTableCellElement", &["td", "th"]),
    ("HTMLTableColElement", &["col", "colgroup"]),
    ("HTMLTableElement", &["table"]),
    ("HTMLTableSectionElement", &["thead", "tbody", "tfoot"]),
    ("HTMLTableRowElement", &["tr"]),
    ("HTMLTemplateElement", &["template"]),
    ("HTMLTextAreaElement", &["textarea"]),
    ("HTMLTimeElement", &["time"]),
    ("HTMLTitleElement", &["title"]),
    ("HTMLTrackElement", &["track"]),
    ("HTMLUListElement", &["ul"]),
    ("HTMLVideoElement", &["video"]),
    ("SVGSVGElement", &["svg"]),
];

/// Tags that are HTML elements without a dedicated class of their own here.
const GENERIC_HTML_TAGS: &[&str] = &[
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "cite",
    "code",
    "dd",
    "dfn",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "header",
    "hgroup",
    "i",
    "kbd",
    "main",
    "mark",
    "menu",
    "nav",
    "noscript",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "section",
    "small",
    "strong",
    "sub",
    "summary",
    "sup",
    "u",
    "var",
    "wbr",
    "center",
    "font",
    "big",
    "tt",
    "strike",
];

/// Interface names that exist as constructors but are not tied to one tag. Row order is
/// the constructor id; the names mirror the platform's inheritance chains.
pub(super) const CONSTRUCTORS: &[&str] = &[
    "DocumentFragment",
    "ShadowRoot",
    "Comment",
    "CharacterData",
    "Attr",
    "SVGElement",
    "SVGGraphicsElement",
    "HTMLUnknownElement",
    "NodeList",
    "HTMLCollection",
    "NamedNodeMap",
    "DOMTokenList",
    "DOMStringMap",
    "CSSStyleDeclaration",
    "DOMImplementation",
    "HTMLAnchorElement",
    "HTMLAreaElement",
    "HTMLBaseElement",
    "HTMLBodyElement",
    "HTMLBRElement",
    "HTMLButtonElement",
    "HTMLCanvasElement",
    "HTMLDataElement",
    "HTMLDetailsElement",
    "HTMLDialogElement",
    "HTMLDivElement",
    "HTMLDListElement",
    "HTMLEmbedElement",
    "HTMLFieldSetElement",
    "HTMLFormElement",
    "HTMLHeadElement",
    "HTMLHeadingElement",
    "HTMLHRElement",
    "HTMLHtmlElement",
    "HTMLImageElement",
    "HTMLInputElement",
    "HTMLLabelElement",
    "HTMLLegendElement",
    "HTMLLIElement",
    "HTMLLinkElement",
    "HTMLMapElement",
    "HTMLMetaElement",
    "HTMLMeterElement",
    "HTMLModElement",
    "HTMLObjectElement",
    "HTMLOListElement",
    "HTMLOptGroupElement",
    "HTMLOptionElement",
    "HTMLOutputElement",
    "HTMLParagraphElement",
    "HTMLPictureElement",
    "HTMLPreElement",
    "HTMLProgressElement",
    "HTMLQuoteElement",
    "HTMLScriptElement",
    "HTMLSelectElement",
    "HTMLSlotElement",
    "HTMLSourceElement",
    "HTMLSpanElement",
    "HTMLStyleElement",
    "HTMLTableCaptionElement",
    "HTMLTableCellElement",
    "HTMLTableColElement",
    "HTMLTableElement",
    "HTMLTableSectionElement",
    "HTMLTableRowElement",
    "HTMLTemplateElement",
    "HTMLTextAreaElement",
    "HTMLTimeElement",
    "HTMLTitleElement",
    "HTMLTrackElement",
    "HTMLUListElement",
    "SVGSVGElement",
];

/// Every class name JavaScript may register methods or prototypes for.
const EXTRA_CLASSES: &[&str] = &[
    "EventTarget",
    "Node",
    "Element",
    "HTMLElement",
    "Document",
    "Window",
    "Text",
    "HTMLMediaElement",
    "HTMLVideoElement",
    "HTMLAudioElement",
    "DOMTokenList",
    "NodeList",
    "HTMLCollection",
    "NamedNodeMap",
    "CSSStyleDeclaration",
    "CanvasRenderingContext2D",
];

/// Classes whose `prototype` objects the page library builds, parents before children.
pub(super) fn host_classes() -> Vec<&'static str> {
    let mut out = vec![
        "Node",
        "Element",
        "HTMLElement",
        "Document",
        "Text",
        "HTMLMediaElement",
        "HTMLVideoElement",
        "HTMLAudioElement",
    ];
    out.extend(CONSTRUCTORS.iter().copied());
    out
}

pub(super) fn class_name(name: &str) -> Option<&'static str> {
    CONSTRUCTORS
        .iter()
        .chain(EXTRA_CLASSES)
        .find(|candidate| **candidate == name)
        .copied()
}

/// The function id a global constructor name maps to, if it is one of the table's rows.
pub(super) fn constructor(name: &str) -> Option<u64> {
    CONSTRUCTORS
        .iter()
        .position(|candidate| *candidate == name)
        .map(|index| CONSTRUCTOR_BASE + index as u64)
}

pub(super) fn constructor_class(function: u64) -> Option<&'static str> {
    CONSTRUCTORS
        .get(function.checked_sub(CONSTRUCTOR_BASE)? as usize)
        .copied()
}

/// The tag-specific class of an element, if any.
pub(super) fn tag_class(tag: &str) -> Option<&'static str> {
    TAG_CLASSES
        .iter()
        .find(|(_, tags)| tags.contains(&tag))
        .map(|(class, _)| *class)
}

fn is_custom_element_name(tag: &str) -> bool {
    tag.contains('-')
        && tag.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Whether a node of this kind and tag belongs to `class` (an `instanceof` check).
pub(super) fn node_is(kind: &Kind, tag: &str, class: &str) -> bool {
    let comment = tag == "#comment";
    let element = matches!(kind, Kind::Element { .. }) && !comment && tag != "#document-fragment";
    let svg = tag == "svg";
    match class {
        "Node" | "EventTarget" => true,
        "Element" => element,
        "HTMLElement" => element && !svg,
        "SVGElement" => element && svg,
        "SVGGraphicsElement" | "SVGSVGElement" => element && svg,
        "Document" => matches!(kind, Kind::Root),
        "Text" => matches!(kind, Kind::Text(_)),
        "CharacterData" => matches!(kind, Kind::Text(_)) || comment,
        "Comment" => comment,
        "DocumentFragment" => tag == "#document-fragment",
        "HTMLUnknownElement" => {
            element
                && !svg
                && tag_class(tag).is_none()
                && !GENERIC_HTML_TAGS.contains(&tag)
                && !is_custom_element_name(tag)
        }
        "HTMLMediaElement" => element && matches!(tag, "video" | "audio"),
        other => element && tag_class(tag) == Some(other),
    }
}

/// Classes a host object belongs to, most specific first, padded with empty strings.
pub(super) fn chain(kind: &Kind, tag: &str) -> [&'static str; 6] {
    let comment = tag == "#comment";
    let mut out = [""; 6];
    let mut count = 0;
    let mut push = |name: &'static str| {
        out[count] = name;
        count += 1;
    };
    match kind {
        Kind::Root => push("Document"),
        Kind::Text(_) => {
            push("Text");
            push("CharacterData");
        }
        Kind::Element { .. } if comment => {
            push("Comment");
            push("CharacterData");
        }
        Kind::Element { .. } if tag == "#document-fragment" => push("DocumentFragment"),
        Kind::Element { .. } => {
            if let Some(class) = tag_class(tag) {
                push(class);
            }
            if matches!(tag, "video" | "audio") {
                push("HTMLMediaElement");
            }
            push(if tag == "svg" {
                "SVGElement"
            } else {
                "HTMLElement"
            });
            push("Element");
        }
    }
    push("Node");
    push("EventTarget");
    out
}
