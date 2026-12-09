//! BigInt: literals, operators, conversions and the builtin.

use super::{failure, run, text};
use gust_js::Value;

#[test]
fn literals_in_every_radix_with_separators() {
    assert_eq!(text("String(123n)"), "123");
    assert_eq!(text("String(0n)"), "0");
    assert_eq!(text("String(0xFFn)"), "255");
    assert_eq!(text("String(0b101n)"), "5");
    assert_eq!(text("String(0o17n)"), "15");
    assert_eq!(text("String(1_000_000n)"), "1000000");
    assert_eq!(
        text("String(123456789012345678901234567890n)"),
        "123456789012345678901234567890"
    );
    assert_eq!(text("typeof 1n"), "bigint");
    assert_eq!(text("1n.toString()"), "1");
    assert_eq!(text("({1n: 'a'})[1]"), "a");
    for bad in ["01n", "1.5n", "1e3n", ".5n", "0x1.5n", "1nn", "1_n", "1n2"] {
        assert!(
            gust_js::Realm::new().eval(bad, &mut ()).is_err(),
            "{bad} must be a syntax error"
        );
    }
}

#[test]
fn arithmetic_is_exact_and_arbitrary_precision() {
    assert_eq!(
        text("String(2n ** 100n)"),
        "1267650600228229401496703205376"
    );
    assert_eq!(text("String(9007199254740993n + 2n)"), "9007199254740995");
    assert_eq!(
        text("String(123456789012345678901234567890n * 987654321098765432109876543210n)"),
        "121932631137021795226185032733622923332237463801111263526900"
    );
    assert_eq!(text("String(-7n / 2n)"), "-3");
    assert_eq!(text("String(-7n % 2n)"), "-1");
    assert_eq!(text("String(7n % -2n)"), "1");
    assert_eq!(text("String(5n - 8n)"), "-3");
    assert_eq!(text("String(-(-5n))"), "5");
    assert_eq!(text("String((-2n) ** 3n)"), "-8");
    assert_eq!(text("String(0n ** 0n)"), "1");
    assert_eq!(text("String(2n ** 0n)"), "1");
}

#[test]
fn bitwise_and_shift_operators() {
    assert_eq!(text("String(5n & 3n)"), "1");
    assert_eq!(text("String(5n | 3n)"), "7");
    assert_eq!(text("String(5n ^ 3n)"), "6");
    assert_eq!(text("String(~5n)"), "-6");
    assert_eq!(text("String(-6n & 3n)"), "2");
    assert_eq!(
        text("String(1n << 100n)"),
        "1267650600228229401496703205376"
    );
    assert_eq!(text("String(-5n >> 1n)"), "-3");
    assert_eq!(text("String(5n >> 1n)"), "2");
    assert_eq!(text("String(5n << -1n)"), "2");
    assert_eq!(text("String(-1n >> 1000n)"), "-1");
    assert_eq!(text("String(1n >> 1000n)"), "0");
}

#[test]
fn increment_decrement_and_compound_assignment() {
    assert_eq!(
        text("let a = 5n; let b = a++; let c = ++a; a -= 1n; a *= 3n; [a, b, c].join()"),
        "18,5,7"
    );
    assert_eq!(text("let a = 0n; a--; String(a)"), "-1");
    assert_eq!(text("let a = 2n; a **= 10n; String(a)"), "1024");
    assert_eq!(
        text("let a = 1n; a <<= 70n; String(a)"),
        "1180591620717411303424"
    );
}

#[test]
fn mixing_with_numbers_and_other_misuse_throws() {
    assert!(failure("1n + 1").contains("Cannot mix BigInt"));
    assert!(failure("1 * 2n").contains("Cannot mix BigInt"));
    assert!(failure("1n | 1").contains("Cannot mix BigInt"));
    assert!(failure("1n + undefined").contains("Cannot mix BigInt"));
    assert!(failure("+1n").contains("BigInt"));
    assert!(failure("Math.max(1n)").contains("BigInt"));
    assert!(failure("1n >>> 1n").contains("unsigned"));
    assert!(failure("1n / 0n").contains("Division by zero"));
    assert!(failure("1n % 0n").contains("Division by zero"));
    assert!(failure("2n ** -1n").contains("non-negative"));
    assert!(failure("new BigInt(1)").contains("not a constructor"));
    assert!(failure("JSON.stringify({a: 1n})").contains("serialize"));
    assert!(failure("2n ** 10000000n").contains("Maximum BigInt size"));
    assert!(failure("1n << 10000000n").contains("Maximum BigInt size"));
    assert_eq!(
        text("try { 1n + 1 } catch (e) { e.constructor.name }"),
        "TypeError"
    );
    assert_eq!(
        text("try { 1n / 0n } catch (e) { e.constructor.name }"),
        "RangeError"
    );
}

#[test]
fn string_concatenation_and_template_literals_use_decimal() {
    assert_eq!(text("'n=' + 10n"), "n=10");
    assert_eq!(text("10n + 'x'"), "10x");
    assert_eq!(text("`${2n ** 64n}`"), "18446744073709551616");
    assert_eq!(text("[1n, 2n].join('-')"), "1-2");
    assert_eq!(text("String(-0n)"), "0");
}

#[test]
fn equality_and_relational_comparison_cross_types() {
    assert_eq!(text("1n === 1n"), "true");
    assert_eq!(text("1n === 1"), "false");
    assert_eq!(text("1n == 1"), "true");
    assert_eq!(text("1n == '1'"), "true");
    assert_eq!(text("1n == true"), "true");
    assert_eq!(text("0n == false"), "true");
    assert_eq!(text("1n == 1.5"), "false");
    assert_eq!(text("1n == NaN"), "false");
    assert_eq!(text("2n ** 64n == 2 ** 64"), "true");
    assert_eq!(text("1n != 2n"), "true");
    assert_eq!(text("1n == 'x'"), "false");
    assert_eq!(text("1n < 2"), "true");
    assert_eq!(text("2 > 1n"), "true");
    assert_eq!(text("1n < 1.5"), "true");
    assert_eq!(text("2n > 1.5"), "true");
    assert_eq!(text("1n < NaN"), "false");
    assert_eq!(text("1n >= NaN"), "false");
    assert_eq!(text("1n < Infinity"), "true");
    assert_eq!(text("-1n > -Infinity"), "true");
    assert_eq!(text("1n < '2'"), "true");
    assert_eq!(text("1n < 'x'"), "false");
    assert_eq!(text("9007199254740993n > 9007199254740992"), "true");
    assert_eq!(text("9007199254740993n == 9007199254740992"), "false");
    assert_eq!(
        text("[3n, 1n, 2n].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)).join()"),
        "1,2,3"
    );
    assert_eq!(text("Object.is(1n, 1n)"), "true");
}

#[test]
fn truthiness_and_typeof() {
    assert_eq!(text("0n ? 'y' : 'n'"), "n");
    assert_eq!(text("1n ? 'y' : 'n'"), "y");
    assert_eq!(text("!0n"), "true");
    assert_eq!(text("0n || 'fallback'"), "fallback");
    assert_eq!(text("0n ?? 'x'"), "0");
    assert_eq!(text("typeof Object(1n)"), "object");
    assert_eq!(text("typeof BigInt"), "function");
}

#[test]
fn bigint_function_converts_and_validates() {
    assert_eq!(text("String(BigInt(42))"), "42");
    assert_eq!(text("String(BigInt('0x10'))"), "16");
    assert_eq!(text("String(BigInt('  12  '))"), "12");
    assert_eq!(text("String(BigInt(''))"), "0");
    assert_eq!(text("String(BigInt(true))"), "1");
    assert_eq!(text("String(BigInt(1e21))"), "1000000000000000000000");
    assert_eq!(
        text("String(BigInt(Number.MAX_SAFE_INTEGER) + 2n)"),
        "9007199254740993"
    );
    assert_eq!(text("String(BigInt({valueOf() { return 7; }}))"), "7");
    assert_eq!(text("String(BigInt(-0))"), "0");
    assert!(failure("BigInt(1.5)").contains("not an integer"));
    assert!(failure("BigInt(NaN)").contains("not an integer"));
    assert!(failure("BigInt(Infinity)").contains("not an integer"));
    assert!(failure("BigInt(undefined)").contains("BigInt"));
    assert!(failure("BigInt(null)").contains("BigInt"));
    assert!(failure("BigInt(Symbol())").contains("BigInt"));
    assert_eq!(
        text("try { BigInt('abc') } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert_eq!(
        text("try { BigInt('1.5') } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert_eq!(text("BigInt.name + BigInt.length"), "BigInt1");
}

#[test]
fn number_conversion_of_bigints() {
    assert_eq!(text("Number(10n)"), "10");
    assert_eq!(text("Number(2n ** 53n + 1n)"), "9007199254740992");
    assert_eq!(text("Number(2n ** 2000n)"), "Infinity");
    assert_eq!(text("Number(-5n)"), "-5");
    assert_eq!(text("parseInt(255n)"), "255");
    assert_eq!(text("Number.isInteger(5n)"), "false");
}

#[test]
fn as_int_n_and_as_uint_n() {
    assert_eq!(text("String(BigInt.asUintN(8, 257n))"), "1");
    assert_eq!(text("String(BigInt.asUintN(8, -1n))"), "255");
    assert_eq!(text("String(BigInt.asIntN(8, 255n))"), "-1");
    assert_eq!(text("String(BigInt.asIntN(8, 128n))"), "-128");
    assert_eq!(
        text("String(BigInt.asIntN(64, 2n ** 63n))"),
        "-9223372036854775808"
    );
    assert_eq!(
        text("String(BigInt.asUintN(64, -1n))"),
        "18446744073709551615"
    );
    assert_eq!(text("String(BigInt.asUintN(0, 5n))"), "0");
    assert!(failure("BigInt.asUintN(-1, 1n)").contains("Invalid"));
    assert!(failure("BigInt.asIntN(8, 1)").contains("BigInt"));
}

#[test]
fn prototype_methods_and_wrappers() {
    assert_eq!(text("(255n).toString(16)"), "ff");
    assert_eq!(text("(-255n).toString(2)"), "-11111111");
    assert_eq!(text("(35n).toString(36)"), "z");
    assert_eq!(text("(1234567n).toLocaleString()"), "1,234,567");
    assert_eq!(text("(-1234n).toLocaleString()"), "-1,234");
    assert_eq!(text("typeof (5n).valueOf()"), "bigint");
    assert_eq!(text("Object(5n) + 1n == 6n"), "true");
    assert_eq!(
        text("Object.prototype.toString.call(5n)"),
        "[object BigInt]"
    );
    assert_eq!(text("Object(5n) instanceof BigInt"), "true");
    assert_eq!(text("BigInt.prototype.constructor === BigInt"), "true");
    assert_eq!(text("Object(3n).toString()"), "3");
    assert!(failure("(5n).toString(1)").contains("radix"));
    assert!(failure("BigInt.prototype.toString.call(5)").contains("BigInt"));
    assert_eq!(text("Object(1).constructor === Number"), "true");
    assert_eq!(text("Object('ab').length"), "2");
}

#[test]
fn collections_treat_equal_bigints_as_one_key() {
    assert_eq!(text("new Set([1n, 1n, 2n]).size"), "2");
    assert_eq!(text("new Map([[1n, 'a']]).get(1n)"), "a");
    assert_eq!(text("[1n, 2n].includes(2n)"), "true");
    assert_eq!(text("[1n, 2n].indexOf(2n)"), "1");
    assert_eq!(text("({ [1n]: 'x' })['1']"), "x");
    assert_eq!(text("const o = {}; o[10n] = 'y'; o['10']"), "y");
}

#[test]
fn bigints_cross_the_host_boundary_as_values() {
    assert!(matches!(run("5n"), Value::BigInt(_)));
    assert_eq!(run("5n").to_js_string(), "5");
}

#[test]
fn bigint_typed_arrays_store_64_bit_integers() {
    assert_eq!(
        text("new BigInt64Array([1n, -1n, 2n ** 63n]).join()"),
        "1,-1,-9223372036854775808"
    );
    assert_eq!(
        text("new BigUint64Array([1n, -1n, 2n ** 64n + 5n]).join()"),
        "1,18446744073709551615,5"
    );
    assert_eq!(text("typeof new BigInt64Array(1)[0]"), "bigint");
    assert_eq!(text("new BigInt64Array(3).length"), "3");
    assert_eq!(text("BigInt64Array.BYTES_PER_ELEMENT"), "8");
    assert_eq!(text("new BigUint64Array(2).byteLength"), "16");
    assert_eq!(
        text("BigInt64Array.name + BigUint64Array.name"),
        "BigInt64ArrayBigUint64Array"
    );
    assert_eq!(
        text("Object.prototype.toString.call(new BigInt64Array(1))"),
        "[object BigInt64Array]"
    );
    assert_eq!(
        text("const a = new BigInt64Array(2); a[0] = 5n; a[1] = -3n; a[0] + a[1] === 2n"),
        "true"
    );
    assert_eq!(
        text("const a = new BigInt64Array(2); a.fill(7n); a.join()"),
        "7,7"
    );
    assert_eq!(
        text("new BigInt64Array(new BigInt64Array([4n, 5n])).join()"),
        "4,5"
    );
    assert_eq!(
        text("new BigInt64Array([3n, 1n, 2n]).sort().join()"),
        "1,2,3"
    );
    assert_eq!(
        text("new BigInt64Array([1n, 2n, 3n]).map(x => x * 2n).join()"),
        "2,4,6"
    );
    assert_eq!(text("[...new BigInt64Array([1n, 2n])].join()"), "1,2");
    assert_eq!(text("new BigInt64Array([1n, 2n]).subarray(1).length"), "1");
    assert_eq!(
        text("const b = new ArrayBuffer(16); new BigUint64Array(b)[1] = 2n ** 64n - 1n; new Uint8Array(b)[15]"),
        "255"
    );
    assert!(failure("new BigInt64Array([1])").contains("BigInt"));
    assert!(failure("const a = new BigInt64Array(1); a[0] = 1").contains("BigInt"));
    assert!(failure("const a = new Int8Array(1); a[0] = 1n").contains("BigInt"));
    assert!(failure("new BigInt64Array(new Int8Array(1))").contains("BigInt"));
    assert_eq!(
        text("const a = new BigInt64Array(1); a[0] = '12'; a[0] === 12n"),
        "true"
    );
}

#[test]
fn data_view_reads_and_writes_bigints() {
    assert_eq!(
        text("const v = new DataView(new ArrayBuffer(8)); v.setBigInt64(0, -2n); String(v.getBigInt64(0))"),
        "-2"
    );
    assert_eq!(
        text("const v = new DataView(new ArrayBuffer(8)); v.setBigUint64(0, 2n ** 64n - 1n); String(v.getBigUint64(0))"),
        "18446744073709551615"
    );
    assert_eq!(
        text("const v = new DataView(new ArrayBuffer(8)); v.setBigUint64(0, 1n, true); v.getUint8(0) + ',' + v.getUint8(7)"),
        "1,0"
    );
    assert_eq!(
        text("const v = new DataView(new ArrayBuffer(8)); v.setBigUint64(0, 1n); v.getUint8(0) + ',' + v.getUint8(7)"),
        "0,1"
    );
    assert_eq!(
        text("const v = new DataView(new ArrayBuffer(8)); v.setBigInt64(0, 2n ** 63n); String(v.getBigInt64(0))"),
        "-9223372036854775808"
    );
    assert!(failure("new DataView(new ArrayBuffer(8)).setBigInt64(0, 1)").contains("BigInt"));
    assert!(failure("new DataView(new ArrayBuffer(4)).getBigInt64(0)").contains("Offset"));
    assert!(failure("new DataView(new ArrayBuffer(8)).setInt8(0, 1n)").contains("BigInt"));
}
