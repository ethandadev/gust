# Gust real-world compatibility report

Generated 2026-12-09 06:39 UTC by `tools/compat/compat_corpus.py` (source revision `3e1cb40`, Gust binary sha256 `1f7dab387d46`).
Regenerate with `python3 tools/compat/compat_corpus.py` (see docs/TESTING.md). This file is generated; edit `docs/compat-sites.txt` or the script instead.

## Result

- **Pass rate: 102/116 = 87.9%** of all listed sites (fetched, rendered without crash/timeout/error, and the screenshot is not blank).
- **Pass rate of reachable sites: 95.3%** (excludes sites Gust could not fetch, so network blocks and bot walls do not count against the renderer).
- Fetched 107/116; of those, rendered without error 107/107 (100.0%).
- Pages that surfaced at least one JavaScript error: 73 of 107 rendered.
- Render time (process wall, includes PNG encode): median 0.04 s, p95 0.14 s, max 1.17 s. Peak render RSS 92.2 MB.
- Chrome comparison on 104 pages: median similarity 0.29 (0 to 1; see Method).

### Outcomes

| Outcome | Sites |
| --- | ---: |
| pass | 102 |
| rendered but blank | 5 |
| not fetched (network, TLS, HTTP error, timeout) | 5 |
| skipped (robots.txt) | 4 |

### By category

| Category | Sites | Reachable | Passed | Pass rate of reachable |
| --- | ---: | ---: | ---: | ---: |
| app | 25 | 21 | 19 | 90.5% |
| blog | 11 | 11 | 11 | 100.0% |
| commerce | 7 | 6 | 6 | 100.0% |
| docs | 22 | 22 | 22 | 100.0% |
| gov | 9 | 9 | 9 | 100.0% |
| minimal | 6 | 5 | 5 | 100.0% |
| news | 12 | 10 | 10 | 100.0% |
| reference | 16 | 16 | 14 | 87.5% |
| search | 4 | 4 | 3 | 75.0% |
| text | 3 | 2 | 2 | 100.0% |
| text-large | 1 | 1 | 1 | 100.0% |

## Per-site results

Sim. is the Chrome similarity score (blank when `--chrome` was not used). Fetch and render times are whole-process wall seconds.

| Site | Category | Fetch | Fetch s | KB | Render | Render s | JS errs | Blank | Sim. | Verdict |
| --- | --- | --- | ---: | ---: | --- | ---: | ---: | --- | ---: | --- |
| example.com | minimal | ok | 0.94 | 0 | ok | 0.02 | 0 | no | 0.68 | pass |
| example.org | minimal | ok | 1.09 | 0 | ok | 0.02 | 0 | no | 0.68 | pass |
| www.iana.org | minimal | ok | 0.89 | 4 | ok | 0.04 | 1 | no | 0.44 | pass |
| httpbin.org/html | minimal | ok | 1.57 | 3 | ok | 0.04 | 0 | no | 0.56 | pass |
| text.npr.org | minimal | ok | 2.19 | 5 | ok | 0.04 | 0 | no | 0.46 | pass |
| lite.cnn.com | minimal | robots |  |  |  |  |  |  |  | robots |
| news.ycombinator.com | text | ok | 1.28 | 31 | ok | 0.04 | 0 | no | 0.38 | pass |
| lobste.rs | text | robots |  |  |  |  |  |  |  | robots |
| www.gutenberg.org | text | ok | 0.37 | 29 | ok | 0.04 | 0 | no | 0.18 | pass |
| www.gutenberg.org/files/1342/1342-h/1342-h.htm | text-large | ok | 0.88 | 787 | ok | 0.15 | 0 | no | 0.37 | pass |
| en.wikipedia.org/wiki/Main_Page | reference | ok | 0.76 | 259 | ok | 0.13 | 3 | no | 0.25 | pass |
| en.wikipedia.org/wiki/Web_browser | reference | ok | 0.76 | 411 | ok | 0.09 | 3 | no | 0.34 | pass |
| en.wikipedia.org/wiki/Rust_(programming_langu… | reference | ok | 0.86 | 1058 | ok | 0.16 | 3 | no | 0.35 | pass |
| www.wikipedia.org | reference | ok | 0.65 | 116 | ok | 0.09 | 2 | no | 0.19 | pass |
| www.wikidata.org/wiki/Wikidata:Main_Page | reference | ok | 0.71 | 208 | ok | 0.06 | 3 | no | 0.28 | pass |
| developer.mozilla.org/en-US/docs/Web/HTML | reference | ok | 0.47 | 182 | ok | 0.04 | 0 | no | 0.27 | pass |
| developer.mozilla.org/en-US/docs/Web/CSS | reference | ok | 0.90 | 319 | ok | 0.06 | 0 | no | 0.27 | pass |
| www.w3.org | reference | ok | 0.40 | 47 | ok | 0.04 | 1 | no | 0.39 | pass |
| dom.spec.whatwg.org | reference | ok | 2.73 | 2657 | ok | 0.06 | 5 | yes | 0.18 | blank |
| datatracker.ietf.org/doc/html/rfc2616 | reference | ok | 1.23 | 551 | ok | 0.14 | 1 | no | 0.26 | pass |
| www.rfc-editor.org/rfc/rfc9110.html | reference | ok | 1.58 | 1159 | ok | 0.59 | 0 | no | 0.22 | pass |
| man7.org/linux/man-pages/man1/ls.1.html | reference | ok | 1.61 | 16 | ok | 0.04 | 1 | no | 0.32 | pass |
| caniuse.com | reference | ok | 1.63 | 18 | ok | 0.04 | 4 | no | 0.19 | pass |
| www.w3schools.com | reference | ok | 0.62 | 371 | ok | 0.09 | 9 | no | 0.21 | pass |
| web.dev | reference | ok | 1.33 | 130 | ok | 0.06 | 1 | no | 0.30 | pass |
| wpt.fyi | reference | ok | 2.67 | 2 | ok | 0.02 | 1 | yes | 0.17 | blank |
| doc.rust-lang.org/book/ | docs | ok | 0.36 | 21 | ok | 0.04 | 3 | no | 0.37 | pass |
| doc.rust-lang.org/std/ | docs | ok | 0.45 | 56 | ok | 0.04 | 1 | no | 0.32 | pass |
| docs.python.org/3/ | docs | ok | 0.62 | 19 | ok | 0.04 | 0 | no | 0.34 | pass |
| docs.python.org/3/tutorial/index.html | docs | ok | 0.61 | 36 | ok | 0.04 | 0 | no | 0.29 | pass |
| go.dev/doc/ | docs | ok | 1.08 | 46 | ok | 0.07 | 2 | no | 0.32 | pass |
| nodejs.org/en | docs | ok | 0.72 | 500 | ok | 0.04 | 2 | no | 0.38 | pass |
| www.typescriptlang.org | docs | ok | 0.85 | 255 | ok | 0.07 | 1 | no | 0.43 | pass |
| react.dev | docs | ok | 0.65 | 246 | ok | 0.04 | 2 | no | 0.35 | pass |
| vuejs.org | docs | ok | 0.57 | 81 | ok | 0.04 | 5 | no | 0.41 | pass |
| svelte.dev | docs | ok | 0.63 | 89 | ok | 0.04 | 3 | no | 0.31 | pass |
| angular.dev | docs | ok | 0.69 | 100 | ok | 0.04 | 4 | no | 0.37 | pass |
| tailwindcss.com | docs | ok | 1.54 | 857 | ok | 0.07 | 1 | no | 0.40 | pass |
| getbootstrap.com | docs | ok | 0.69 | 47 | ok | 0.04 | 2 | no | 0.27 | pass |
| jquery.com | docs | ok | 0.40 | 25 | ok | 0.04 | 0 | no | 0.13 | pass |
| www.sqlite.org/index.html | docs | ok | 1.58 | 8 | ok | 0.04 | 2 | no | 0.41 | pass |
| www.postgresql.org | docs | ok | 2.13 | 24 | ok | 0.03 | 0 | no | 0.35 | pass |
| curl.se | docs | ok | 1.08 | 13 | ok | 0.04 | 0 | no | 0.28 | pass |
| www.php.net | docs | ok | 0.68 | 68 | ok | 0.04 | 1 | no | 0.29 | pass |
| www.ruby-lang.org/en/ | docs | ok | 0.67 | 89 | ok | 0.04 | 2 | no | 0.30 | pass |
| www.gnu.org | docs | ok | 1.41 | 31 | ok | 0.04 | 0 | no | 0.26 | pass |
| www.kernel.org | docs | ok | 0.71 | 18 | ok | 0.04 | 0 | no | 0.26 | pass |
| www.debian.org | docs | ok | 1.54 | 15 | ok | 0.04 | 0 | no | 0.26 | pass |
| www.bbc.com/news | news | ok | 0.58 | 365 | ok | 0.06 | 0 | no | 0.31 | pass |
| www.theguardian.com/international | news | ok | 2.29 | 1392 | ok | 0.11 | 2 | no | 0.28 | pass |
| apnews.com | news | ok | 1.06 | 3197 | ok | 0.14 | 25 | no |  | pass |
| www.npr.org | news | ok | 0.86 | 946 | ok | 0.09 | 7 | no |  | pass |
| www.aljazeera.com | news | ok | 0.72 | 429 | ok | 0.04 | 4 | no | 0.22 | pass |
| www.cnn.com | news | ok | 2.85 | 6430 | ok | 1.17 | 6 | no | 0.19 | pass |
| www.nytimes.com | news | error 403 | 0.61 |  |  |  |  |  |  | unreachable |
| arstechnica.com | news | ok | 1.61 | 354 | ok | 0.04 | 8 | no | 0.27 | pass |
| www.theverge.com | news | ok | 0.86 | 895 | ok | 0.04 | 0 | no | 0.26 | pass |
| www.wired.com | news | ok | 1.08 | 1788 | ok | 0.11 | 6 | no | 0.41 | pass |
| techcrunch.com | news | ok | 0.69 | 411 | ok | 0.06 | 9 | no | 0.26 | pass |
| www.economist.com | news | error 403 | 0.95 |  |  |  |  |  |  | unreachable |
| danluu.com | blog | ok | 0.37 | 22 | ok | 0.04 | 0 | no | 0.47 | pass |
| www.paulgraham.com/articles.html | blog | ok | 1.28 | 116 | ok | 0.04 | 3 | no | 0.54 | pass |
| daringfireball.net | blog | ok | 0.76 | 120 | ok | 0.06 | 1 | no | 0.18 | pass |
| www.joelonsoftware.com | blog | ok | 0.58 | 87 | ok | 0.04 | 10 | no | 0.34 | pass |
| jvns.ca | blog | ok | 0.61 | 143 | ok | 0.09 | 1 | no | 0.23 | pass |
| martinfowler.com | blog | ok | 1.17 | 34 | ok | 0.07 | 1 | no | 0.31 | pass |
| css-tricks.com | blog | ok | 0.82 | 170 | ok | 0.04 | 6 | no | 0.24 | pass |
| www.smashingmagazine.com | blog | ok | 0.97 | 305 | ok | 0.07 | 2 | no | 0.31 | pass |
| blog.rust-lang.org | blog | ok | 0.71 | 97 | ok | 0.06 | 0 | no | 0.74 | pass |
| blog.cloudflare.com | blog | ok | 0.55 | 214 | ok | 0.04 | 3 | no | 0.28 | pass |
| medium.com | blog | ok | 0.49 | 51 | ok | 0.04 | 5 | no |  | pass |
| www.nasa.gov | gov | ok | 0.71 | 340 | ok | 0.04 | 5 | no | 0.31 | pass |
| www.noaa.gov | gov | ok | 0.93 | 46 | ok | 0.04 | 0 | no | 0.31 | pass |
| www.weather.gov | gov | ok | 1.01 | 121 | ok | 0.04 | 2 | no | 0.43 | pass |
| www.usa.gov | gov | ok | 0.99 | 45 | ok | 0.04 | 4 | no | 0.23 | pass |
| www.gov.uk | gov | ok | 1.67 | 83 | ok | 0.04 | 1 | no | 0.29 | pass |
| european-union.europa.eu/index_en | gov | ok | 1.13 | 97 | ok | 0.04 | 0 | no | 0.34 | pass |
| www.who.int | gov | ok | 0.68 | 233 | ok | 0.06 | 4 | no | 0.20 | pass |
| www.un.org/en/ | gov | ok | 1.43 | 162 | ok | 0.04 | 6 | no | 0.24 | pass |
| archive.org | gov | ok | 0.99 | 2 | ok | 0.04 | 0 | no | 0.24 | pass |
| github.com | app | ok | 1.09 | 527 | ok | 0.06 | 0 | no | 0.42 | pass |
| github.com/rust-lang/rust | app | ok | 1.34 | 313 | ok | 0.06 | 0 | no | 0.31 | pass |
| gitlab.com | app | ok | 2.31 | 222 | ok | 0.10 | 1 | no | 0.38 | pass |
| www.npmjs.com | app | ok | 0.85 | 31 | ok | 0.04 | 0 | no | 0.35 | pass |
| crates.io | app | error 404 | 1.52 |  |  |  |  |  |  | unreachable |
| pypi.org | app | ok | 0.60 | 27 | ok | 0.04 | 0 | no | 0.26 | pass |
| hub.docker.com | app | ok | 1.27 | 475 | ok | 0.04 | 8 | no | 0.21 | pass |
| stackoverflow.com | app | error 403 | 0.78 |  |  |  |  |  |  | unreachable |
| www.reddit.com | app | robots |  |  |  |  |  |  |  | robots |
| www.youtube.com | app | ok | 1.64 | 349 | ok | 0.02 | 4 | no | 0.11 | pass |
| www.twitch.tv | app | ok | 1.45 | 203 | ok | 0.02 | 7 | yes | 0.28 | blank |
| www.spotify.com | app | ok | 1.43 | 326 | ok | 0.07 | 0 | no | 0.24 | pass |
| www.netflix.com | app | robots |  |  |  |  |  |  |  | robots |
| www.figma.com | app | ok | 1.39 | 2080 | ok | 0.07 | 1 | no | 0.23 | pass |
| www.notion.so | app | ok | 1.47 | 211 | ok | 0.06 | 2 | no | 0.23 | pass |
| trello.com | app | ok | 0.86 | 499 | ok | 0.09 | 1 | no | 0.29 | pass |
| slack.com | app | ok | 2.08 | 249 | ok | 0.06 | 7 | no | 0.25 | pass |
| discord.com | app | ok | 0.59 | 158 | ok | 0.04 | 4 | yes | 0.27 | blank |
| vercel.com | app | ok | 2.84 | 594 | ok | 0.04 | 10 | no | 0.35 | pass |
| www.netlify.com | app | ok | 0.86 | 193 | ok | 0.04 | 9 | no | 0.29 | pass |
| stripe.com | app | ok | 1.59 | 720 | ok | 0.04 | 0 | no | 0.22 | pass |
| www.cloudflare.com | app | ok | 1.08 | 1326 | ok | 0.04 | 11 | no | 0.18 | pass |
| openai.com | app | ok | 1.01 | 452 | ok | 0.04 | 0 | no | 0.34 | pass |
| www.anthropic.com | app | ok | 0.58 | 176 | ok | 0.06 | 1 | no | 0.33 | pass |
| www.openstreetmap.org | app | ok | 1.06 | 31 | ok | 0.04 | 0 | no | 0.17 | pass |
| duckduckgo.com | search | ok | 0.77 | 251 | ok | 0.02 | 9 | yes | 0.08 | blank |
| www.bing.com | search | ok | 0.90 | 200 | ok | 0.04 | 3 | no | 0.30 | pass |
| www.google.com | search | ok | 0.97 | 87 | ok | 0.04 | 7 | no | 0.44 | pass |
| search.brave.com | search | ok | 1.02 | 810 | ok | 0.04 | 3 | no | 0.26 | pass |
| www.amazon.com | commerce | ok | 2.34 | 859 | ok | 0.07 | 48 | no | 0.28 | pass |
| www.ebay.com | commerce | ok | 1.36 | 533 | ok | 0.04 | 11 | no | 0.37 | pass |
| www.etsy.com | commerce | error 403 | 0.45 |  |  |  |  |  |  | unreachable |
| www.shopify.com | commerce | ok | 0.79 | 683 | ok | 0.07 | 2 | no | 0.28 | pass |
| www.apple.com | commerce | ok | 0.60 | 252 | ok | 0.04 | 1 | no | 0.20 | pass |
| www.microsoft.com | commerce | ok | 0.56 | 213 | ok | 0.04 | 1 | no | 0.62 | pass |
| www.mozilla.org/en-US/ | commerce | ok | 1.06 | 110 | ok | 0.06 | 0 | no | 0.17 | pass |

## Gust failures (needs investigation)

- `https://dom.spec.whatwg.org/`: blank (blank screenshot)
- `https://wpt.fyi/`: blank (blank screenshot)
- `https://www.twitch.tv/`: blank (blank screenshot)
- `https://discord.com/`: blank (blank screenshot)
- `https://duckduckgo.com/`: blank (blank screenshot)

## Not fetched

- `https://www.nytimes.com/`: gust: HTTP 403 from https://www.nytimes.com/
- `https://www.economist.com/`: gust: HTTP 403 from https://www.economist.com/
- `https://crates.io/`: gust: HTTP 404 from https://crates.io/
- `https://stackoverflow.com/`: gust: HTTP 403 from https://stackoverflow.com/questions
- `https://www.etsy.com/`: gust: HTTP 403 from https://www.etsy.com/

## Skipped (robots.txt disallows the URL)

- `https://lite.cnn.com/`
- `https://lobste.rs/`
- `https://www.reddit.com/`
- `https://www.netflix.com/`

## JavaScript errors surfaced (first per page, top 15 pages)

- `www.amazon.com` (48): TypeError: value is not a constructor
- `apnews.com` (25): TypeError: value is not callable
- `www.cloudflare.com` (11): TypeError: cannot read hostname from undefined
- `www.ebay.com` (11): TypeError: Date construction is not supported
- `www.joelonsoftware.com` (10): TypeError: value is not a constructor
- `vercel.com` (10): SyntaxError at byte 257: expected an expression
- `www.w3schools.com` (9): TypeError: cannot read __tcfapiLocator from undefined
- `techcrunch.com` (9): SyntaxError: unsupported or invalid regular expression
- `www.netlify.com` (9): ReferenceError: dataLayer is not defined
- `duckduckgo.com` (9): SyntaxError at byte 171: expected RightParen
- `arstechnica.com` (8): ReferenceError: URLSearchParams is not defined
- `hub.docker.com` (8): ReferenceError: JSON is not defined
- `www.npr.org` (7): ReferenceError: dataLayer is not defined
- `www.twitch.tv` (7): ReferenceError: performance is not defined
- `slack.com` (7): ReferenceError: top is not defined

## Method and caveats

- Host: macOS-26.6.2-arm64-arm-64bit-Mach-O (arm64). Viewport 800x600, scale 1. Timeouts: fetch 30.0 s, render 60.0 s.
- `gust fetch <url>` gets the main document (HTTPS only, redirects followed by the native loader). `gust screenshot <file> <png>` then renders that single file: **sub-resources (external CSS, scripts, images, fonts) are not fetched in headless mode**, so heavily styled sites render without their stylesheets. Inline scripts do run, which is where the JS errors come from.
- A site passes when the fetch succeeds, the render exits 0 within the timeout without a signal or panic, and the screenshot is not blank (fewer than 0.05% of sampled pixels differ from the dominant colour).
- Pass rate of reachable sites is the number to watch for regressions; the overall rate also moves with site availability and bot protection.
- Chrome similarity (optional) compares 64x48 luminance grids of Gust's headless screenshot of the fetched HTML against Chrome's screenshot of the live URL (which does load sub-resources and run all scripts): score = mean of an average-hash match and the clipped normalised cross-correlation. As a rough guide, above 0.8 is visually close, 0.5 to 0.8 partially similar, below 0.5 divergent. It is a smoke signal, not a visual diff.
- Fetch timing and success depend on the network and the site at the moment of the run; sites change constantly, so treat single-site flips as noise and look at aggregate movement.
- The native loader sets its own User-Agent, which this script cannot change. Robots.txt is fetched with `GustCompatSmokeTest/1.0 (automated; low rate; one request per site per run)`; requests are spaced at least 0.75 s apart globally and 5.0 s per host.
