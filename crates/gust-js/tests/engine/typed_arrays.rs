//! Typed arrays, ArrayBuffer and DataView.

use super::{failure, run, text};
use gust_js::Value;

#[test]
fn every_element_type_wraps_and_reads_back() {
    assert_eq!(
        text("new Int8Array([127, 128, -129, 255]).join()"),
        "127,-128,127,-1"
    );
    assert_eq!(
        text("new Uint8Array([256, -1, 1.9, NaN]).join()"),
        "0,255,1,0"
    );
    assert_eq!(
        text("new Uint8ClampedArray([300, -5, 1.5, 2.5, NaN]).join()"),
        "255,0,2,2,0"
    );
    assert_eq!(
        text("new Int16Array([32768, -32769, 70000]).join()"),
        "-32768,32767,4464"
    );
    assert_eq!(text("new Uint16Array([65536, -1]).join()"), "0,65535");
    assert_eq!(
        text("new Int32Array([2147483648, -2147483649]).join()"),
        "-2147483648,2147483647"
    );
    assert_eq!(
        text("new Uint32Array([4294967296, -1, 4000000000]).join()"),
        "0,4294967295,4000000000"
    );
    assert_eq!(
        text("new Float32Array([1.5, 0.1]).join()"),
        "1.5,0.10000000149011612"
    );
    assert_eq!(
        text("new Float64Array([0.1, -0, Infinity]).join()"),
        "0.1,0,Infinity"
    );
    assert_eq!(
        text("[Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array].map(C => C.BYTES_PER_ELEMENT + C.name).join()"),
        "1Int8Array,1Uint8Array,1Uint8ClampedArray,2Int16Array,2Uint16Array,4Int32Array,4Uint32Array,4Float32Array,8Float64Array"
    );
}

#[test]
fn views_share_one_buffer_with_correct_offsets() {
    assert_eq!(
        text("var b = new ArrayBuffer(8); var u8 = new Uint8Array(b); var u32 = new Uint32Array(b, 4, 1); u32[0] = 0x01020304; [u8[4], u8[7], u32.byteOffset, u32.byteLength, u32.length].join()"),
        "4,1,4,4,1"
    );
    assert!(failure("new Uint32Array(new ArrayBuffer(8), 2)").contains("RangeError"));
    assert!(failure("new Uint32Array(new ArrayBuffer(7))").contains("RangeError"));
    assert!(failure("new Uint32Array(new ArrayBuffer(8), 0, 3)").contains("RangeError"));
    assert!(failure("Uint32Array(2)").contains("TypeError"));
    assert_eq!(
        text("new Float64Array(new Int8Array([1, 2, 3])).join()"),
        "1,2,3"
    );
    assert_eq!(text("new Uint8Array(new Set([1, 2, 3])).join()"), "1,2,3");
    assert_eq!(
        text("new Uint8Array((function* () { yield 7; yield 8; })()).join()"),
        "7,8"
    );
    assert_eq!(
        text("new Uint8Array({ length: 2, 0: 5, 1: 6 }).join()"),
        "5,6"
    );
}

#[test]
fn prototype_methods_work_on_all_types() {
    assert_eq!(
        text("var a = new Int16Array([5, 1, 4]); a.sort(); a.join()"),
        "1,4,5"
    );
    assert_eq!(
        text("new Float32Array([3, NaN, -0, 0, -1]).sort().join()"),
        "-1,0,0,3,NaN"
    );
    assert_eq!(
        text("new Uint8Array([1, 2, 3]).map(x => x * 100).join()"),
        "100,200,44"
    );
    assert_eq!(
        text("new Uint8Array([1, 2, 3, 4]).filter(x => x % 2).join()"),
        "1,3"
    );
    assert_eq!(
        text("new Uint16Array([1, 2, 3, 4]).subarray(1, 3).join()"),
        "2,3"
    );
    assert_eq!(
        text("var a = new Uint8Array([1, 2, 3, 4]); var s = a.subarray(1); s[0] = 9; a.join()"),
        "1,9,3,4"
    );
    assert_eq!(text("var a = new Uint8Array([1, 2, 3, 4]); var s = a.slice(1); s[0] = 9; a.join() + s.join()"), "1,2,3,49,3,4");
    assert_eq!(text("var a = new Uint8Array(5); a.set([1, 2], 1); a.set(new Uint8Array([7, 8]), 3); a.join()"), "0,1,2,7,8");
    assert!(failure("new Uint8Array(2).set([1, 2, 3])").contains("RangeError"));
    assert_eq!(
        text("var a = new Uint8Array([1, 2, 3, 4, 5]); a.copyWithin(0, 3); a.join()"),
        "4,5,3,4,5"
    );
    assert_eq!(
        text("var a = new Uint8Array([1, 2, 3]); a.set(a.subarray(0, 2), 1); a.join()"),
        "1,1,2"
    );
    assert_eq!(text("new Int8Array(3).fill(-2, 1).join()"), "0,-2,-2");
    assert_eq!(text("var a = new Uint8Array([1, 2, 3]); [a.indexOf(2), a.includes(9), a.at(-1), a.reduce((x, y) => x + y), a.find(x => x > 1), a.findLast(x => x < 3), a.every(x => x > 0), a.some(x => x > 2)].join()"), "1,false,3,6,2,2,true,true");
    assert_eq!(text("[...new Uint8Array([4, 5])].join() + Array.from(new Uint8Array([6]).entries()).join('|')"), "4,50,6");
    assert_eq!(text("var out = []; for (var v of new Int8Array([1, 2])) out.push(v); for (var k in new Int8Array(2)) out.push('k' + k); out.join()"), "1,2,k0,k1");
    assert_eq!(
        text("Uint8Array.from([1, 2, 3], x => x + 1).join() + Uint8Array.of(9, 8).join()"),
        "2,3,49,8"
    );
    assert_eq!(text("new Uint8Array([3, 1, 2]).toSorted().join() + new Uint8Array([1, 2]).toReversed().join() + new Uint8Array([1, 2]).with(0, 5).join()"), "1,2,32,15,2");
    assert_eq!(text("var a = new Uint8Array([1, 2, 3]); a.reverse(); a.join() + a.toString() + a.lastIndexOf(1)"), "3,2,13,2,12");
}

#[test]
fn tags_prototypes_and_species() {
    assert_eq!(
        text("Object.prototype.toString.call(new Uint32Array(1))"),
        "[object Uint32Array]"
    );
    assert_eq!(
        text("new Float64Array(1)[Symbol.toStringTag]"),
        "Float64Array"
    );
    assert_eq!(run("var T = Object.getPrototypeOf(Uint8Array); T === Object.getPrototypeOf(Int32Array) && T.prototype === Object.getPrototypeOf(Uint8Array.prototype)"), Value::Bool(true));
    assert_eq!(run("class Bytes extends Uint8Array {} var b = new Bytes(2); b instanceof Uint8Array && b.map(x => x) instanceof Bytes && b.subarray(0) instanceof Bytes"), Value::Bool(true));
    assert_eq!(run("ArrayBuffer.isView(new Int8Array(1)) && !ArrayBuffer.isView({}) && !ArrayBuffer.isView(new ArrayBuffer(1))"), Value::Bool(true));
    assert_eq!(text("new ArrayBuffer(8).slice(2, 6).byteLength + ':' + Object.prototype.toString.call(new ArrayBuffer(1))"), "4:[object ArrayBuffer]");
    assert_eq!(
        text("var a = new Uint8Array([1, 2, 3, 4]).buffer.slice(1, 3); new Uint8Array(a).join()"),
        "2,3"
    );
}

#[test]
fn data_view_reads_and_writes_with_endianness() {
    assert_eq!(
        text("var b = new ArrayBuffer(16); var d = new DataView(b); d.setUint32(0, 0x01020304); d.setUint32(4, 0x01020304, true); d.setFloat64(8, Math.PI, true); [d.getUint8(0), d.getUint8(3), d.getUint8(4), d.getUint8(7), d.getUint32(0), d.getUint32(0, true), d.getFloat64(8, true) === Math.PI, d.getInt16(0), d.getInt8(0)].join()"),
        "1,4,4,1,16909060,67305985,true,258,1"
    );
    assert_eq!(text("var d = new DataView(new ArrayBuffer(4)); d.setInt16(0, -2); d.setUint16(2, 65535, true); [d.getInt16(0), d.getUint16(0), d.getInt16(2, true), d.getUint8(2)].join()"), "-2,65534,-1,255");
    assert_eq!(text("var d = new DataView(new ArrayBuffer(8), 2, 4); [d.byteOffset, d.byteLength, d.buffer.byteLength].join()"), "2,4,8");
    assert_eq!(text("var d = new DataView(new ArrayBuffer(4)); d.setFloat32(0, 1.5); d.getFloat32(0) + ',' + d.getUint8(0)"), "1.5,63");
    assert!(failure("new DataView(new ArrayBuffer(2)).getInt32(0)").contains("RangeError"));
    assert!(failure("new DataView(new ArrayBuffer(2)).getInt8(-1)").contains("RangeError"));
    assert!(failure("new DataView({})").contains("TypeError"));
    assert!(failure("DataView(new ArrayBuffer(1))").contains("TypeError"));
    assert_eq!(run("var d = new DataView(new ArrayBuffer(1)); ArrayBuffer.isView(d) && Object.prototype.toString.call(d) === '[object DataView]'"), Value::Bool(true));
}

#[test]
fn large_buffers_respect_the_storage_limit() {
    assert!(
        failure("new Uint8Array(1e12)").contains("limit")
            || failure("new Uint8Array(1e12)").contains("RangeError")
    );
    assert!(!failure("new Float64Array(2 ** 53)").is_empty());
    assert_eq!(run("new Uint32Array(1000).length"), Value::Number(1000.0));
}
