use super::*;

#[test]
fn sanitizes_path_traversal_and_separators() {
    for (input, expected) in [
        ("report.pdf", "report.pdf"),
        ("../../etc/passwd", "passwd"),
        ("..\\..\\Windows\\evil.exe", "evil.exe"),
        ("/absolute/path/file.txt", "file.txt"),
        ("dir/sub/", "sub"),
        ("a:b*c?d\"e<f>g|h.txt", "a_b_c_d_e_f_g_h.txt"),
        ("..", "download"),
        (".", "download"),
        ("", "download"),
        ("   ", "download"),
        ("/", "download"),
        ("...hidden", "hidden"),
        (".bashrc", "bashrc"),
        ("name.txt. . ", "name.txt"),
        ("tab\tand\nnewline\u{1}.txt", "tabandnewline.txt"),
        ("nul\0byte.txt", "nul"),
    ] {
        assert_eq!(sanitize_filename(input), expected, "input {input:?}");
    }
}

#[test]
fn strips_bidirectional_overrides_that_spoof_extensions() {
    // U+202E (right-to-left override) makes "exe.txt" display like "txt.exe" and vice versa.
    assert_eq!(
        sanitize_filename("invoice\u{202E}txt.exe"),
        "invoicetxt.exe"
    );
    assert!(is_dangerous(&sanitize_filename("photo\u{202E}gpj.exe"), ""));
    assert_eq!(sanitize_filename("a\u{200B}b\u{FEFF}c.txt"), "abc.txt");
}

#[test]
fn truncates_long_names_on_character_boundaries_and_keeps_the_extension() {
    let long = format!("{}.pdf", "あ".repeat(300));
    let result = sanitize_filename(&long);
    assert!(result.len() <= 200, "{} bytes", result.len());
    assert!(result.ends_with(".pdf"));
    assert!(result.starts_with('あ'));

    let plain = sanitize_filename(&"x".repeat(1000));
    assert_eq!(plain.len(), 200);
}

#[test]
fn normalizes_unicode_to_composed_form() {
    assert_eq!(sanitize_filename("cafe\u{301}.txt"), "caf\u{e9}.txt");
}

#[test]
fn parses_content_disposition_filenames() {
    let cases: &[(&str, Option<&str>, bool)] = &[
        (
            "attachment; filename=\"report.pdf\"",
            Some("report.pdf"),
            true,
        ),
        ("attachment; filename=report.pdf", Some("report.pdf"), true),
        (
            "ATTACHMENT; FILENAME=\"Report.PDF\"",
            Some("Report.PDF"),
            true,
        ),
        ("inline; filename=\"page.html\"", Some("page.html"), false),
        ("attachment", None, true),
        ("inline", None, false),
        ("", None, false),
        // quoted semicolons and escaped quotes
        (r#"attachment; filename="a;b.txt""#, Some("a;b.txt"), true),
        (
            r#"attachment; filename="say \"hi\".txt""#,
            Some("say \"hi\".txt"),
            true,
        ),
        // traversal is returned raw; sanitizing is a separate, mandatory step
        (
            "attachment; filename=\"../../etc/passwd\"",
            Some("../../etc/passwd"),
            true,
        ),
        // RFC 5987 extended value wins over the plain fallback, in either order
        (
            "attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E2%82%AC%20rates.txt",
            Some("\u{20ac} rates.txt"),
            true,
        ),
        (
            "attachment; filename*=UTF-8''%E2%82%AC%20rates.txt; filename=\"fallback.txt\"",
            Some("\u{20ac} rates.txt"),
            true,
        ),
        (
            "attachment; filename*=iso-8859-1'en'%A3%20rates",
            Some("\u{a3} rates"),
            true,
        ),
        (
            "attachment; filename*=UTF-8'en'na%C3%AFve.txt",
            Some("na\u{ef}ve.txt"),
            true,
        ),
        // unsupported charset or malformed escapes fall back to the plain filename
        (
            "attachment; filename=\"plain.txt\"; filename*=koi8-r''abc",
            Some("plain.txt"),
            true,
        ),
        (
            "attachment; filename=\"plain.txt\"; filename*=UTF-8''%ZZ",
            Some("plain.txt"),
            true,
        ),
        (
            "attachment; filename=\"plain.txt\"; filename*=UTF-8''%E2%82",
            Some("plain.txt"),
            true,
        ),
        ("attachment; filename*=UTF-8''%E2%82", None, true),
        // RFC 2047 encoded word and raw UTF-8 read as Latin-1
        (
            "attachment; filename=\"=?UTF-8?B?5pel5pys6KqeLnR4dA==?=\"",
            Some("\u{65e5}\u{672c}\u{8a9e}.txt"),
            true,
        ),
        (
            "attachment; filename=\"=?UTF-8?Q?caf=C3=A9_menu.txt?=\"",
            Some("caf\u{e9} menu.txt"),
            true,
        ),
        (
            "attachment; filename=\"caf\u{c3}\u{a9}.txt\"",
            Some("caf\u{e9}.txt"),
            true,
        ),
        // unquoted values with spaces, extra whitespace, duplicate parameters
        (
            "attachment;   filename=my file.txt ",
            Some("my file.txt"),
            true,
        ),
        (
            "attachment; filename=\"first.txt\"; filename=\"second.txt\"",
            Some("first.txt"),
            true,
        ),
    ];
    for (header, name, attachment) in cases {
        let (parsed, is_attachment) = parse_content_disposition(header);
        assert_eq!(parsed.as_deref(), *name, "header {header:?}");
        assert_eq!(is_attachment, *attachment, "header {header:?}");
    }
}

#[test]
fn flags_dangerous_extensions_and_types() {
    for name in [
        "setup.exe",
        "Setup.EXE",
        "Install.pkg",
        "disk.dmg",
        "run.command",
        "x.sh",
        "evil.app",
        "macro.docm",
        "a.b.jar",
        "script.js",
        "x.scpt",
        "photo.jpg.app",
    ] {
        assert!(is_dangerous(name, ""), "{name} should be flagged");
    }
    for name in [
        "photo.jpg",
        "doc.pdf",
        "archive.zip",
        "notes.txt",
        "noextension",
        "app",
        "x.app.txt",
        "x.json",
    ] {
        assert!(!is_dangerous(name, ""), "{name} should not be flagged");
    }
    assert!(is_dangerous("download", "application/x-msdownload"));
    assert!(is_dangerous("download", "Application/X-Sh; charset=utf-8"));
    assert!(!is_dangerous("download", "application/pdf"));
    // Traversal and trailing-dot tricks cannot hide an extension.
    assert!(is_dangerous("../evil.exe", ""));
    assert!(is_dangerous("evil.exe.", ""));
    assert!(is_dangerous("evil.exe  ", ""));
}

#[test]
fn decides_which_navigation_responses_become_downloads() {
    for (content_type, disposition, expected) in [
        ("text/html; charset=utf-8", "", false),
        ("text/plain", "", false),
        ("image/png", "", false),
        ("image/svg+xml", "", false),
        ("application/json", "", false),
        ("application/xhtml+xml", "", false),
        ("", "", false),
        ("application/octet-stream", "", true),
        ("application/zip", "", true),
        ("application/pdf", "", true),
        ("application/x-apple-diskimage", "", true),
        ("text/html", "attachment; filename=\"page.html\"", true),
        ("text/html", "inline; filename=\"page.html\"", false),
        ("", "attachment", true),
    ] {
        assert_eq!(
            should_handle_response(content_type, disposition),
            expected,
            "{content_type:?} / {disposition:?}"
        );
    }
}

#[test]
fn speed_meter_reports_steady_rate_and_eta() {
    let mut meter = SpeedMeter::new();
    assert_eq!(meter.bytes_per_second(0.0), 0.0);
    assert_eq!(meter.eta_seconds(0.0, 100), None);
    // 1 MB/s delivered in 10 ms chunks for 8 seconds.
    let mut total = 0u64;
    for step in 0u32..=800 {
        let now = f64::from(step) * 0.01;
        total = (now * 1_000_000.0) as u64;
        meter.record(now, total);
    }
    let rate = meter.bytes_per_second(8.0);
    assert!((rate - 1_000_000.0).abs() < 50_000.0, "rate {rate}");
    let eta = meter.eta_seconds(8.0, 10_000_000).expect("eta");
    assert!((eta - 10.0).abs() < 0.6, "eta {eta}");
    assert!(total > 0);
}

#[test]
fn speed_meter_follows_changes_and_reads_zero_when_stalled() {
    let mut meter = SpeedMeter::new();
    let mut total = 0u64;
    // 2 MB/s for 5 s, then 200 KB/s for 10 s: the window forgets the fast part.
    for step in 0u32..=500 {
        total = u64::from(step) * 20_000;
        meter.record(f64::from(step) * 0.01, total);
    }
    for step in 1u32..=1000 {
        total += 2_000;
        meter.record(5.0 + f64::from(step) * 0.01, total);
    }
    let slow = meter.bytes_per_second(15.0);
    assert!((slow - 200_000.0).abs() < 20_000.0, "slow {slow}");

    // No data for longer than the window: speed is zero and ETA is unknown.
    assert_eq!(meter.bytes_per_second(25.0), 0.0);
    assert_eq!(meter.eta_seconds(25.0, 1000), None);
    // A short pause only lowers the rate.
    let paused = meter.bytes_per_second(17.5);
    assert!(paused > 0.0 && paused < slow, "paused {paused}");
}

#[test]
fn speed_meter_ignores_a_backwards_clock_and_tiny_spans() {
    let mut meter = SpeedMeter::new();
    meter.record(10.0, 0);
    meter.record(9.0, 500);
    // Two samples almost at once must not produce an absurd spike.
    meter.record(10.001, 1000);
    let rate = meter.bytes_per_second(10.001);
    assert!(
        rate.is_finite() && rate <= 1000.0 / 0.25 + 1.0,
        "rate {rate}"
    );
}
