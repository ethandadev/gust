//! The minimal en-US `Intl` and the locale-sensitive methods built on it.

use super::{failure, text};

#[test]
fn intl_namespace_and_constructors() {
    assert_eq!(text("typeof Intl"), "object");
    assert_eq!(
        text("Object.prototype.toString.call(Intl)"),
        "[object Intl]"
    );
    assert_eq!(
        text("Object.prototype.toString.call(new Intl.NumberFormat())"),
        "[object Intl.NumberFormat]"
    );
    // Callable without `new`, like the real constructors.
    assert_eq!(text("typeof Intl.NumberFormat('en')"), "object");
    assert_eq!(text("typeof Intl.DateTimeFormat('en')"), "object");
    assert_eq!(
        text("Intl.getCanonicalLocales(['EN-us', 'fr']).join()"),
        "en-US,fr"
    );
    assert_eq!(
        text("Intl.NumberFormat.supportedLocalesOf(['en-US', 'de']).join()"),
        "en-US"
    );
    assert_eq!(text("String(new Intl.Locale('en-US'))"), "en-US");
    assert_eq!(
        failure("new Intl.NumberFormat('en', { style: 'currency' })"),
        "Uncaught TypeError: Currency code is required with currency style."
    );
    assert!(failure("Intl.getCanonicalLocales('not a locale!')").contains("RangeError"));
}

#[test]
fn number_format_en_us() {
    let format = |options: &str, value: &str| {
        text(&format!(
            "new Intl.NumberFormat('en-US', {options}).format({value})"
        ))
    };
    assert_eq!(format("undefined", "1234567.891"), "1,234,567.891");
    assert_eq!(
        format("{ style: 'currency', currency: 'USD' }", "1234.5"),
        "$1,234.50"
    );
    assert_eq!(
        format("{ style: 'currency', currency: 'EUR' }", "-5"),
        "-\u{20ac}5.00"
    );
    assert_eq!(
        format("{ style: 'currency', currency: 'JPY' }", "1234"),
        "\u{a5}1,234"
    );
    assert_eq!(format("{ style: 'percent' }", "0.256"), "26%");
    assert_eq!(format("{ notation: 'compact' }", "1234567"), "1.2M");
    assert_eq!(format("{ notation: 'compact' }", "1500"), "1.5K");
    assert_eq!(format("{ notation: 'compact' }", "999"), "999");
    assert_eq!(format("{ maximumFractionDigits: 0 }", "2.5"), "3");
    assert_eq!(format("{ minimumFractionDigits: 2 }", "3"), "3.00");
    assert_eq!(
        format("{ maximumSignificantDigits: 3 }", "123456"),
        "123,000"
    );
    assert_eq!(format("{ useGrouping: false }", "1234567"), "1234567");
    assert_eq!(format("{ minimumIntegerDigits: 3 }", "5"), "005");
    assert_eq!(
        format("{ style: 'unit', unit: 'kilometer' }", "12"),
        "12 km"
    );
    assert_eq!(format("{ signDisplay: 'always' }", "7"), "+7");
    assert_eq!(format("undefined", "NaN"), "NaN");
    assert_eq!(format("undefined", "-Infinity"), "-\u{221e}");
    assert_eq!(
        format("undefined", "12345678901234567890n"),
        "12,345,678,901,234,567,890"
    );
    assert_eq!(format("undefined", "'42.5'"), "42.5");
    assert_eq!(
        text("new Intl.NumberFormat('en-US').formatToParts(-1234.5).map(p => p.type + ':' + p.value).join('|')"),
        "minusSign:-|integer:1|group:,|integer:234|decimal:.|fraction:5"
    );
    // `format` is a bound getter: it can be detached.
    assert_eq!(
        text("const f = new Intl.NumberFormat().format; [1, 2000].map(f).join()"),
        "1,2,000"
    );
    assert_eq!(
        text("JSON.stringify(new Intl.NumberFormat('en-US').resolvedOptions())"),
        "{\"locale\":\"en-US\",\"numberingSystem\":\"latn\",\"style\":\"decimal\",\"minimumIntegerDigits\":1,\"minimumFractionDigits\":0,\"maximumFractionDigits\":3,\"useGrouping\":\"auto\",\"notation\":\"standard\",\"signDisplay\":\"auto\",\"roundingIncrement\":1,\"roundingMode\":\"halfExpand\",\"roundingPriority\":\"auto\",\"trailingZeroDisplay\":\"auto\"}"
    );
}

#[test]
fn number_and_bigint_to_locale_string() {
    assert_eq!(text("(1234.5).toLocaleString()"), "1,234.5");
    assert_eq!(
        text("(0.5).toLocaleString('en-US', { style: 'percent' })"),
        "50%"
    );
    assert_eq!(
        text("(12345678901234567890n).toLocaleString()"),
        "12,345,678,901,234,567,890"
    );
    assert_eq!(text("[1000, 2000].toLocaleString()"), "1,000,2,000");
}

#[test]
fn date_time_format_and_date_locale_methods() {
    let at = "new Date(Date.UTC(2020, 0, 15, 13, 5, 9))";
    let format = |options: &str| {
        text(&format!(
            "new Intl.DateTimeFormat('en-US', {options}).format({at})"
        ))
    };
    assert_eq!(format("{ timeZone: 'UTC' }"), "1/15/2020");
    assert_eq!(
        format("{ timeZone: 'UTC', dateStyle: 'long' }"),
        "January 15, 2020"
    );
    assert_eq!(
        format("{ timeZone: 'UTC', dateStyle: 'full', timeStyle: 'short' }"),
        "Wednesday, January 15, 2020 at 1:05 PM"
    );
    assert_eq!(
        format("{ timeZone: 'UTC', hour: 'numeric', minute: '2-digit' }"),
        "1:05 PM"
    );
    assert_eq!(
        format("{ timeZone: 'UTC', hour: '2-digit', minute: '2-digit', hour12: false }"),
        "13:05"
    );
    assert_eq!(
        format("{ timeZone: '+05:30', hour: 'numeric', minute: 'numeric' }"),
        "6:35 PM"
    );
    assert_eq!(
        format("{ timeZone: 'UTC', month: 'short', day: 'numeric', year: 'numeric' }"),
        "Jan 15, 2020"
    );
    assert_eq!(format("{ timeZone: 'UTC', weekday: 'long' }"), "Wednesday");
    assert_eq!(
        format("{ timeZone: 'UTC', timeZoneName: 'short', hour: 'numeric' }"),
        "1 PM UTC"
    );
    assert_eq!(
        text("new Intl.DateTimeFormat('en-US', { timeZone: 'UTC' }).formatToParts(new Date(0)).map(p => p.type + ':' + p.value).join('|')"),
        "month:1|literal:/|day:1|literal:/|year:1970"
    );
    assert_eq!(
        text("new Intl.DateTimeFormat('en-US', { timeZone: 'UTC' }).resolvedOptions().timeZone"),
        "UTC"
    );
    assert_eq!(
        text("typeof new Intl.DateTimeFormat().resolvedOptions().timeZone"),
        "string"
    );
    assert!(
        failure("new Intl.DateTimeFormat('en', { timeZone: 'not a zone!' })")
            .contains("RangeError")
    );
    assert!(failure("new Intl.DateTimeFormat().format(NaN)").contains("RangeError"));
    // Date.prototype.toLocale* methods.
    assert_eq!(
        text("new Date(Date.UTC(2020, 5, 7, 12)).toLocaleDateString('en-US', { timeZone: 'UTC', month: 'short', day: 'numeric', year: 'numeric' })"),
        "Jun 7, 2020"
    );
    assert_eq!(
        text("new Date(Date.UTC(2020, 5, 7, 15, 4, 5)).toLocaleTimeString('en-US', { timeZone: 'UTC' })"),
        "3:04:05 PM"
    );
    assert_eq!(
        text(
            "new Date(Date.UTC(2020, 5, 7, 15, 4, 5)).toLocaleString('en-US', { timeZone: 'UTC' })"
        ),
        "6/7/2020, 3:04:05 PM"
    );
    assert_eq!(text("new Date(NaN).toLocaleString()"), "Invalid Date");
}

#[test]
fn collator_and_locale_compare() {
    assert_eq!(
        text("['b', 'a', 'C', 'A'].sort(new Intl.Collator('en').compare).join()"),
        "a,A,b,C"
    );
    assert_eq!(
        text("['a10', 'a9', 'a2'].sort(new Intl.Collator('en', { numeric: true }).compare).join()"),
        "a2,a9,a10"
    );
    assert_eq!(
        text("new Intl.Collator('en', { sensitivity: 'base' }).compare('a', 'A')"),
        "0"
    );
    assert_eq!(
        text("new Intl.Collator('en', { sensitivity: 'base' }).compare('a', '\u{e1}')"),
        "0"
    );
    assert_eq!(
        text("new Intl.Collator('en', { sensitivity: 'accent' }).compare('a', '\u{e1}')"),
        "-1"
    );
    assert_eq!(text("'a'.localeCompare('b')"), "-1");
    assert_eq!(text("'b'.localeCompare('a')"), "1");
    assert_eq!(text("'a'.localeCompare('a')"), "0");
    assert_eq!(
        text("['z', 'e', '\u{e9}', 'a'].sort((x, y) => x.localeCompare(y)).join()"),
        "a,e,\u{e9},z"
    );
    assert_eq!(
        text("new Intl.Collator().resolvedOptions().sensitivity"),
        "variant"
    );
}

#[test]
fn plural_rules_list_format_relative_time_and_segmenter() {
    assert_eq!(
        text("[0, 1, 2].map(n => new Intl.PluralRules('en').select(n)).join()"),
        "other,one,other"
    );
    assert_eq!(
        text("[1, 2, 3, 4, 11, 21].map(n => new Intl.PluralRules('en', { type: 'ordinal' }).select(n)).join()"),
        "one,two,few,other,other,one"
    );
    assert_eq!(
        text("new Intl.ListFormat('en', { type: 'conjunction' }).format(['a', 'b', 'c'])"),
        "a, b, and c"
    );
    assert_eq!(
        text("new Intl.ListFormat('en', { type: 'disjunction' }).format(['a', 'b'])"),
        "a or b"
    );
    assert_eq!(
        text("[new Intl.RelativeTimeFormat('en').format(-1, 'day'), new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(-1, 'day'), new Intl.RelativeTimeFormat('en').format(3, 'hours')].join()"),
        "1 day ago,yesterday,in 3 hours"
    );
    assert_eq!(
        text("[...new Intl.Segmenter('en', { granularity: 'word' }).segment('Hello, world')].map(s => s.segment).join('|')"),
        "Hello|,| |world"
    );
    assert_eq!(
        text("[...new Intl.Segmenter('en').segment('ab')].length"),
        "2"
    );
}

#[test]
fn intl_internals_do_not_leak() {
    assert_eq!(
        text("typeof __gustTimeZone + typeof __gustZoneAbbr"),
        "undefinedundefined"
    );
    assert_eq!(text("Object.keys(globalThis).includes('Intl')"), "false");
}
