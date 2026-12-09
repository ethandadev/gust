#!/usr/bin/env python3
"""Run a bounded Test262 profile against the Gust command line.

The runner executes each selected test file as a script (and again as a
"use strict" script when the engine supports strict mode) through
`gust js`. Tests that need hosts or features Gust does not provide are reported
as unsupported rather than failed.
"""

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
ASSERTIONS = ROOT / "tests/test262/assertions.js"
FRONTMATTER = re.compile(r"/\*---(.*?)---\*/", re.DOTALL)
DIRECTIVE = re.compile(r"""(["'])use strict\1(?:\s|;|$)""")


def has_strict_prologue(source):
    """True when the first statement is a "use strict" directive (comments skipped)."""
    position = 0
    length = len(source)
    while position < length:
        if source[position].isspace():
            position += 1
        elif source.startswith("//", position):
            end = source.find("\n", position)
            position = length if end < 0 else end + 1
        elif source.startswith("/*", position):
            end = source.find("*/", position + 2)
            if end < 0:
                return False
            position = end + 2
        else:
            break
    return DIRECTIVE.match(source, position) is not None


PARSE_ERROR = re.compile(r"^gust: (SyntaxError) at byte (\d+):", re.MULTILINE)
RUNTIME_ERROR = re.compile(
    r"^gust: (?:Uncaught )?([A-Za-z0-9_$]*Error)\b",
    re.MULTILINE,
)
HOST_HOOK = re.compile(r"(?<![\w$])\$262(?![\w$])")
UNAVAILABLE_HOST_HOOK = re.compile(r"\$262\s*\.\s*(createRealm|agent|detachArrayBuffer|IsHTMLDDA|AbstractModuleSource)")
ASSERTION_FAILURE = "Gust Test262 assertion failure"
ASYNC_COMPLETE = "Test262:AsyncTestComplete"
SUPPORTED_FLAGS = {"generated", "noStrict", "onlyStrict", "raw", "async"}
# A small $262 host object for tests that only need the global object, indirect
# evaluation, or a no-op collector.
HOST_SHIM = """var $262 = { global: this, gc: function () {}, evalScript: function (source) { return (0, eval)(source); },
  agent: {}, };
"""
YAML_READER = """
input = JSON.parse(STDIN.read)
puts JSON.generate(input.map do |name, text|
  begin
    [name, YAML.safe_load(text, aliases: false), nil]
  rescue Psych::Exception => e
    [name, nil, e.message]
  end
end)
"""


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, required=True, help="path to the Test262 Git checkout")
    parser.add_argument("--revision", required=True, help="expected full Test262 commit SHA")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--list", type=Path, help="file of selected test paths, one per line")
    parser.add_argument("--feature", action="append", default=[], help="allow a Test262 feature tag")
    parser.add_argument("--include", action="append", default=[], help="allow an upstream harness include")
    parser.add_argument("--all-includes", action="store_true",
                        help="allow every upstream harness include that initializes in Gust")
    parser.add_argument("--all-features", action="store_true",
                        help="run tests regardless of feature tags (failures are expected for missing features)")
    parser.add_argument("--max-files", type=int, default=100, help="maximum selected test files")
    parser.add_argument("--timeout", type=float, default=3.0, help="maximum seconds per test variant")
    parser.add_argument("--jobs", type=int, default=8, help="parallel test processes")
    parser.add_argument("--harness", choices=["auto", "local", "real"], default="auto",
                        help="assertions: upstream assert.js/sta.js, the small local override, or the best available")
    parser.add_argument("--output", type=Path, help="write detailed results as JSON")
    parser.add_argument("--summary", type=int, default=0, metavar="DEPTH",
                        help="print totals grouped by the first DEPTH path components under test/")
    parser.add_argument("--quiet", action="store_true", help="print only failures and totals")
    parser.add_argument("paths", nargs="*", help="explicit paths or directories inside Test262 test/")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.revision):
        parser.error("--revision must be the full 40-character lowercase Git SHA")
    if args.max_files < 1 or not math.isfinite(args.timeout) or args.timeout <= 0 or args.jobs < 1:
        parser.error("--max-files, --jobs and --timeout must be positive")
    if not args.list and not args.paths:
        parser.error("select test paths with --list or path arguments")
    return args


def read_tests(args):
    suite = args.suite.resolve(strict=True)
    binary = args.binary.resolve(strict=True)
    tree = suite / "test"
    if not tree.is_dir() or not (suite / "harness").is_dir():
        raise ValueError("Test262 checkout must have test/ and harness/ directories")
    revision = subprocess.run(
        ["/usr/bin/git", "-C", str(suite), "rev-parse", "HEAD"],
        text=True,
        capture_output=True,
        check=True,
        timeout=10,
    ).stdout.strip()
    if revision != args.revision:
        raise ValueError(f"Test262 checkout is {revision}, expected {args.revision}")

    changes = subprocess.run(
        ["/usr/bin/git", "-C", str(suite), "status", "--porcelain", "--", "test", "harness"],
        text=True,
        capture_output=True,
        check=True,
        timeout=10,
    ).stdout
    if changes:
        raise ValueError("Test262 checkout has uncommitted changes in test/ or harness/")

    selection = list(args.paths)
    if args.list:
        selection.extend(
            line for line in (line.strip() for line in args.list.read_text().splitlines())
            if line and not line.startswith("#")
        )

    paths = set()
    for name in selection:
        root = suite if name == "test" or name.startswith("test/") else tree
        selected = (root / name).resolve(strict=True)
        if tree != selected and tree not in selected.parents:
            raise ValueError(f"test path escapes the checkout's test directory: {name}")
        candidates = selected.rglob("*.js") if selected.is_dir() else [selected]
        for candidate in candidates:
            if candidate.suffix != ".js" or candidate.name.endswith("_FIXTURE.js"):
                continue
            path = candidate.resolve(strict=True)
            if tree not in path.parents:
                raise ValueError(f"test file escapes the checkout's test directory: {candidate}")
            paths.add(path)
            if len(paths) > args.max_files:
                raise ValueError(f"selection exceeds --max-files ({args.max_files}); select a smaller subset")
    if not paths:
        raise ValueError("no Test262 test files selected")

    sources = {str(path.relative_to(suite)): path.read_bytes().decode("utf-8", errors="replace")
               for path in sorted(paths)}
    frontmatters = [[name, match[1]] for name, source in sources.items()
                    if (match := FRONTMATTER.search(source))]
    result = subprocess.run(
        ["/usr/bin/ruby", "-ryaml", "-rjson", "-e", YAML_READER],
        input=json.dumps(frontmatters),
        text=True,
        capture_output=True,
        check=True,
        timeout=120,
    )
    metadata = {name: (data, error) for name, data, error in json.loads(result.stdout)}
    return suite, binary, sources, metadata


def metadata_list(metadata, key):
    values = metadata.get(key, [])
    if not isinstance(values, list) or any(not isinstance(value, str) for value in values):
        raise ValueError(f"expected an array of strings for {key}")
    return values


def checks_for(name, source, metadata, args):
    flags = set(metadata_list(metadata, "flags"))
    unsupported_flags = flags - SUPPORTED_FLAGS
    if unsupported_flags:
        return [], f"unsupported flags: {', '.join(sorted(unsupported_flags))}"
    if {"noStrict", "onlyStrict"} <= flags:
        raise ValueError("conflicting noStrict and onlyStrict flags")
    features = set(metadata_list(metadata, "features"))
    if not args.all_features:
        features -= set(args.feature)
        if features:
            return [], f"unsupported features: {', '.join(sorted(features))}"
    if name.startswith(("test/intl402/", "test/staging/intl402/")) or metadata.get("locale"):
        return [], "Intl and locale-dependent tests are unavailable"
    if UNAVAILABLE_HOST_HOOK.search(source):
        return [], "the $262 host API is unavailable"
    includes = metadata_list(metadata, "includes")
    if not args.all_includes:
        blocked_includes = set(includes) - set(args.include)
        if blocked_includes and "raw" not in flags:
            return [], f"unsupported harness includes: {', '.join(sorted(blocked_includes))}"

    negative = metadata.get("negative")
    expected = None
    if negative is not None:
        if not isinstance(negative, dict):
            raise ValueError("expected negative metadata with phase and type")
        phase, error_type = negative.get("phase"), negative.get("type")
        if phase not in ("parse", "runtime", "resolution") or not isinstance(error_type, str):
            raise ValueError("invalid negative phase or error type")
        if phase == "resolution":
            return [], "module resolution is unavailable"
        expected = (phase, error_type)

    variants = ["sloppy", "strict"]
    if flags & {"raw", "noStrict"}:
        variants = ["raw" if "raw" in flags else "sloppy"]
    elif "onlyStrict" in flags:
        variants = ["strict"]
    if has_strict_prologue(source) and "raw" not in flags:
        # The source supplies its own directive: run it once, as written.
        variants = ["strict-as-written"]
    return [(variant, includes, expected, "async" in flags, bool(HOST_HOOK.search(source)))
            for variant in variants], None


def invoke(binary, script, source, timeout):
    script.write_bytes(source.encode("utf-8"))
    return subprocess.run(
        [str(binary), "js", str(script)],
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
        timeout=timeout,
    )


def preflight(binary, script, assertions, timeout):
    good = invoke(
        binary,
        script,
        assertions + '\nassert.sameValue(2 + 3, 5); assert.notSameValue(-0, 0); print("Gust Test262 ready");\n',
        timeout,
    )
    bad = invoke(binary, script, assertions + "\nassert.sameValue(1, 2);\n", timeout)
    if good.returncode or good.stdout.strip() != "Gust Test262 ready":
        raise ValueError(f"the assertion harness could not initialize: {good.stderr.strip()}")
    if bad.returncode == 0 and ASSERTION_FAILURE not in bad.stdout.splitlines():
        raise ValueError("the assertion harness did not report a failed assertion")


def strict_supported(binary, script, timeout):
    probe = invoke(
        binary,
        script,
        '"use strict";\nif ((function () { return this; })() !== undefined) throw 1;\n'
        'try { undeclaredStrictProbe = 1; throw 2; } catch (e) { if (e === 2) throw 3; }\nprint("strict ok");\n',
        timeout,
    )
    return probe.returncode == 0 and probe.stdout.strip() == "strict ok"


def outcome(result, expected, prefix_size, is_async=False):
    detail = result.stderr.strip()
    if ASSERTION_FAILURE in result.stdout.splitlines():
        return "fail", result.stdout.strip()
    if result.returncode == 0:
        if expected is not None:
            return "fail", f"expected {' '.join(expected)}"
        if is_async and ASYNC_COMPLETE not in result.stdout:
            return "fail", "async test did not complete: " + result.stdout.strip()[:200]
        return "pass", ""
    if result.returncode != 1 or expected is None:
        return "fail", detail or f"process exited with status {result.returncode}"
    parse = PARSE_ERROR.search(detail)
    runtime = RUNTIME_ERROR.search(detail)
    if parse and int(parse[2]) >= prefix_size:
        actual = ("parse", parse[1])
    elif runtime:
        actual = ("runtime", runtime[1])
    else:
        actual = None
    if actual == expected:
        return "pass", ""
    return "fail", f"expected {' '.join(expected)}; got {detail or 'an unidentified error'}"


def read_includes(suite, includes):
    files = []
    root = (suite / "harness").resolve(strict=True)
    for include in includes:
        path = (root / include).resolve(strict=True)
        if root not in path.parents or path.suffix != ".js":
            raise ValueError(f"invalid harness include: {include}")
        files.append(path.read_bytes().decode("utf-8"))
    return files


def run_suite(args):
    suite, binary, sources, metadata = read_tests(args)
    local_assertions = ASSERTIONS.read_text(encoding="utf-8")
    real_assertions = "\n".join(
        (suite / "harness" / name).read_text(encoding="utf-8") for name in ("assert.js", "sta.js"))
    done_print = (suite / "harness/doneprintHandle.js").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="gust-test262-") as temporary:
        script = Path(temporary) / "preflight.js"
        assertions, harness = None, None
        for candidate, text in (("real", real_assertions), ("local", local_assertions)):
            if args.harness not in ("auto", candidate):
                continue
            try:
                preflight(binary, script, text, args.timeout)
                assertions, harness = text, candidate
                break
            except (ValueError, subprocess.SubprocessError):
                continue
        if assertions is None:
            raise ValueError("no assertion harness could initialize")
        strict_ok = strict_supported(binary, script, args.timeout)
        prefixes = {}
        records = []
        jobs = []
        for name, source in sources.items():
            data, error = metadata.get(name, (None, "missing Test262 frontmatter"))
            if error or not isinstance(data, dict):
                records.append({"path": name, "variant": "script", "status": "unsupported",
                                "detail": error or "frontmatter is not a mapping"})
                continue
            variants, reason = checks_for(name, source, data, args)
            if reason:
                records.append({"path": name, "variant": "script", "status": "unsupported", "detail": reason})
            for variant, includes, expected, is_async, uses_host in variants:
                if variant == "strict" and not strict_ok:
                    records.append({"path": name, "variant": variant, "status": "unsupported",
                                    "detail": "strict script execution is unavailable"})
                    continue
                jobs.append((name, source, variant, includes, expected, is_async, uses_host))

        def prefix_for(variant, includes, is_async, uses_host):
            if variant == "raw":
                return ""
            key = (tuple(includes), is_async, uses_host)
            if key not in prefixes:
                parts = [assertions]
                if is_async:
                    parts.append(done_print)
                parts.extend(read_includes(suite, includes))
                if uses_host:
                    parts.append(HOST_SHIM)
                combined = "\n\n".join(parts) + "\n\n"
                with tempfile.TemporaryDirectory(prefix="gust-test262-probe-") as probe_dir:
                    probe_script = Path(probe_dir) / "probe.js"
                    try:
                        probe = invoke(binary, probe_script, combined, args.timeout)
                        passed, _ = outcome(probe, None, 0)
                        prefixes[key] = combined if passed == "pass" else None
                    except subprocess.TimeoutExpired:
                        prefixes[key] = None
            return prefixes[key]

        def run_job(job):
            name, source, variant, includes, expected, is_async, uses_host = job
            prefix = prefix_for(variant, includes, is_async, uses_host)
            if prefix is None:
                return {"path": name, "variant": variant, "status": "unsupported",
                        "detail": "harness includes could not initialize"}
            body = source
            if variant == "strict":
                prefix += '"use strict";\n'
            text = prefix + body
            with tempfile.TemporaryDirectory(prefix="gust-test262-") as run_dir:
                try:
                    result = invoke(binary, Path(run_dir) / "test.js", text, args.timeout)
                    status, detail = outcome(result, expected, len(prefix.encode("utf-8")), is_async)
                except subprocess.TimeoutExpired:
                    status, detail = "fail", f"timed out after {args.timeout:g} s"
            return {"path": name, "variant": variant, "status": status, "detail": detail}

        # Prime the harness caches serially so workers do not race on probes.
        for job in jobs:
            prefix_for(job[2], job[3], job[5], job[6])
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            records.extend(pool.map(run_job, jobs))

    records.sort(key=lambda record: (record["path"], record["variant"]))
    counts = Counter(record["status"] for record in records)
    return {
        "revision": args.revision,
        "files": len(sources),
        "profile": f"Gust Test262 profile with the {harness} assertion harness"
                   + (" and strict variants" if strict_ok else ""),
        "counts": {status: counts[status] for status in ("pass", "fail", "unsupported")},
        "results": records,
    }


def summarize(report, depth):
    groups = defaultdict(Counter)
    for record in report["results"]:
        parts = record["path"].split("/")[1:1 + depth]
        groups["/".join(parts)][record["status"]] += 1
    for group in sorted(groups):
        counts = groups[group]
        print(f"{group:<48} pass {counts['pass']:>6}  fail {counts['fail']:>6}  unsupported {counts['unsupported']:>6}")


def main():
    args = parse_args()
    try:
        report = run_suite(args)
        if args.output:
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Gust Test262 could not run: {error}", file=sys.stderr)
        return 2

    for record in report["results"]:
        if args.quiet and record["status"] != "fail":
            continue
        print(f"{record['status']:<11} {record['path']} [{record['variant']}]")
        if record["detail"]:
            print(f"            {record['detail'][:300]}")
    if args.summary:
        summarize(report, args.summary)
    counts = report["counts"]
    print(
        f"Gust Test262 subset at {report['revision']} ({report['files']} files): "
        f"{counts['pass']} pass, {counts['fail']} fail, {counts['unsupported']} unsupported variants"
    )
    if counts["fail"]:
        return 1
    return 0 if counts["pass"] else 2


if __name__ == "__main__":
    sys.exit(main())
