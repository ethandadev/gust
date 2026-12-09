# Gust Web Platform Tests subset

Generated 2026-12-09 06:27 UTC by `tools/test/wpt_runner.py` against WPT `8a337612f8df` (source revision `5264f22`).
This is a bounded, synchronous subset run through a custom harness shim, not a conformant WPT run. Read docs/TESTING.md before quoting these numbers.

| Directory | Files run | Files fully passing | File pass rate | Subtests | Passed | Failed | Not run | Subtest pass rate | Files skipped |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| url | 33 | 0 | 0.0% | 1058 | 0 | 979 | 79 | 0.0% | 1 |
| dom/nodes | 267 | 14 | 5.2% | 1796 | 76 | 1350 | 370 | 4.2% | 14 |
| dom/events | 91 | 0 | 0.0% | 204 | 2 | 195 | 7 | 1.0% | 16 |
| dom/collections | 12 | 0 | 0.0% | 45 | 0 | 45 | 0 | 0.0% | 1 |
| dom/lists | 5 | 0 | 0.0% | 14 | 0 | 14 | 0 | 0.0% | 0 |
| dom/traversal | 18 | 0 | 0.0% | 39 | 1 | 37 | 1 | 2.6% | 0 |
| dom/ranges | 49 | 0 | 0.0% | 762 | 0 | 760 | 2 | 0.0% | 4 |
| css/selectors | 80 | 1 | 1.2% | 266 | 1 | 265 | 0 | 0.4% | 299 |
| encoding | 35 | 0 | 0.0% | 622 | 0 | 254 | 368 | 0.0% | 9 |
| **all** | 590 | 15 | 2.5% | 4806 | 80 | | | 1.7% | 344 |

A file is fully passing only if it registered at least one subtest and every subtest passed with no script errors. Subtests are counted only if the test script got far enough to register them, so files that die at top level add no subtests and show up as non-passing files.

## Most common failure reasons

- **url**: URL is not defined (646); assert_throws_js: expected undefined but got ReferenceError: URL is no (250); promise_test is not supported by the synchronous shim (79); URLSearchParams is not defined (78); (script) SyntaxError at byte N: expected an identifier (7); (script) SyntaxError at byte N: expected RightParen (3)
- **dom/nodes**: TypeError: value is not callable (576); did not complete (asynchronous test) (362); TypeError: cannot read createHTMLDocument from undefined (103); assert_throws_dom (88); assert_equals (88); assert_true (84)
- **dom/events**: TypeError: value is not callable (88); MouseEvent is not defined (28); Event is not defined (26); EventTarget is not defined (17); (script) SyntaxError at byte N: expected RightParen (8); (script) SyntaxError at byte N: expected an identifier (8)
- **dom/collections**: TypeError: value is not callable (29); TypeError: cannot convert null or undefined to object (7); TypeError: cannot read appendChild from null (2); TypeError: cannot read N from undefined (2); TypeError: cannot read foo from undefined (2); (script) SyntaxError at byte N: expected ';' or a line break (2)
- **dom/lists**: TypeError: right operand of in must be an object (5); TypeError: value is not iterable (2); TypeError: cannot read values from undefined (2); String is not defined (2); (script) TypeError: value is not callable (1); TypeError: cannot read keys from undefined (1)
- **dom/traversal**: NodeFilter is not defined (25); TypeError: value is not callable (11); (script) SyntaxError at byte N: expected an identifier (3); (script) TypeError: cannot read insertBefore from null (3); (script) TypeError: cannot read length from undefined (2); (script) SyntaxError at byte N: expected RightBrace (2)
- **dom/ranges**: TypeError: cannot read insertBefore from null (698); TypeError: value is not callable (44); (script) TypeError: cannot read insertBefore from null (24); (script) addEventListener is not defined (10); (script) TypeError: cannot read removeChild from null (5); (script) TypeError: cannot read length from undefined (5)
- **css/selectors**: TypeError: value is not callable (156); getComputedStyle is not defined (47); HostError: Invalid or unsupported CSS selector (19); TypeError: cannot read expected from undefined (18); (script) TypeError: value is not callable (8); (script) test_valid_selector is not defined (4)
- **encoding**: did not complete (asynchronous test) (342); TextDecoder is not defined (135); assert_throws_js: expected undefined but got ReferenceError: TextDecod (46); TextEncoder is not defined (43); promise_test is not supported by the synchronous shim (26); TypeError: cannot read substr from undefined (25)

## Skipped files by reason

- reftest (visual comparison, not scriptable): 140
- not a testharness test: 124
- needs testdriver: 70
- needs WPT server substitution or headers: 7
- needs idlharness/WebIDL: 2
- worker-only test: 1
