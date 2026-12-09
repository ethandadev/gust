//! TextEncoder and TextDecoder.

use super::{failure, text};

#[test]
fn encoder_produces_utf8_bytes() {
    assert_eq!(text("new TextEncoder().encode('hi').join()"), "104,105");
    assert_eq!(text("new TextEncoder().encode('\u{e9}').join()"), "195,169");
    assert_eq!(
        text("new TextEncoder().encode('\u{20ac}').join()"),
        "226,130,172"
    );
    assert_eq!(
        text("new TextEncoder().encode('\\ud83d\\ude00').join()"),
        "240,159,152,128"
    );
    assert_eq!(text("new TextEncoder().encode().length"), "0");
    assert_eq!(
        text("new TextEncoder().encode('') instanceof Uint8Array"),
        "true"
    );
    assert_eq!(text("new TextEncoder().encoding"), "utf-8");
    assert_eq!(
        text("Object.prototype.toString.call(new TextEncoder())"),
        "[object TextEncoder]"
    );
}

#[test]
fn encode_into_stops_at_character_boundaries() {
    assert_eq!(
        text("const d = new Uint8Array(8); const r = new TextEncoder().encodeInto('abc', d); r.read + ',' + r.written + ',' + d.join()"),
        "3,3,97,98,99,0,0,0,0,0"
    );
    assert_eq!(
        text("const d = new Uint8Array(4); const r = new TextEncoder().encodeInto('a\u{20ac}\u{20ac}', d); r.read + ',' + r.written"),
        "2,4"
    );
    assert_eq!(
        text("const d = new Uint8Array(3); const r = new TextEncoder().encodeInto('\\ud83d\\ude00x', d); r.read + ',' + r.written"),
        "0,0"
    );
    assert!(failure("new TextEncoder().encodeInto('a', [])").contains("Uint8Array"));
}

#[test]
fn decoder_round_trips_and_replaces_invalid_bytes() {
    assert_eq!(
        text("new TextDecoder().decode(new TextEncoder().encode('h\u{e9}llo \u{20ac} \\ud83d\\ude00'))"),
        "h\u{e9}llo \u{20ac} \u{1f600}"
    );
    assert_eq!(
        text("new TextDecoder().decode(new Uint8Array([0xff, 0x41]))"),
        "\u{fffd}A"
    );
    assert_eq!(
        text("new TextDecoder().decode(new Uint8Array([0xe2, 0x82]))"),
        "\u{fffd}"
    );
    assert_eq!(text("new TextDecoder().decode()"), "");
    assert_eq!(
        text("new TextDecoder().decode(new Uint8Array([104, 105]).buffer)"),
        "hi"
    );
    assert_eq!(
        text(
            "new TextDecoder().decode(new DataView(new Uint8Array([104, 105, 106]).buffer, 1, 2))"
        ),
        "ij"
    );
    assert_eq!(
        text("new TextDecoder().decode(new Uint8Array([0, 104, 105, 0]).subarray(1, 3))"),
        "hi"
    );
    assert_eq!(
        text("new TextDecoder().encoding + new TextDecoder('UTF8').encoding"),
        "utf-8utf-8"
    );
    assert!(failure("new TextDecoder('nope')").contains("invalid"));
    assert!(failure("new TextDecoder().decode('str')").contains("ArrayBuffer"));
}

#[test]
fn decoder_handles_the_byte_order_mark_and_fatal_mode() {
    assert_eq!(
        text("new TextDecoder().decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41]))"),
        "A"
    );
    assert_eq!(
        text("new TextDecoder('utf-8', { ignoreBOM: true }).decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41])).length"),
        "2"
    );
    assert!(
        failure("new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xff]))")
            .contains("not valid")
    );
    assert_eq!(
        text("new TextDecoder('utf-8', { fatal: true }).fatal"),
        "true"
    );
    assert_eq!(text("new TextDecoder().fatal"), "false");
}

#[test]
fn streaming_decode_keeps_incomplete_sequences() {
    assert_eq!(
        text("const d = new TextDecoder(); const e = new TextEncoder().encode('\u{20ac}'); d.decode(e.subarray(0, 1), { stream: true }) + '|' + d.decode(e.subarray(1, 2), { stream: true }) + '|' + d.decode(e.subarray(2))"),
        "||\u{20ac}"
    );
    assert_eq!(
        text("const d = new TextDecoder(); d.decode(new Uint8Array([0xe2]), { stream: true }) + d.decode()"),
        "\u{fffd}"
    );
}

#[test]
fn utf16le_decoding() {
    assert_eq!(
        text("new TextDecoder('utf-16le').decode(new Uint8Array([0x68, 0, 0x69, 0]))"),
        "hi"
    );
    assert_eq!(
        text("new TextDecoder('utf-16le').decode(new Uint8Array([0x3d, 0xd8, 0x00, 0xde]))"),
        "\u{1f600}"
    );
    assert_eq!(
        text("new TextDecoder('utf-16le').decode(new Uint8Array([0x00, 0xd8, 0x41, 0]))"),
        "\u{fffd}A"
    );
    assert_eq!(text("new TextDecoder('utf-16le').encoding"), "utf-16le");
}
