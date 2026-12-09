# React compatibility probe

Run `cargo build --release --locked` and then `python3 tools/test/react_compat.py`.
The script requires Node/npm, Chrome (or `--chrome PATH`), and macOS `sips`.
It uses `npm ci` with the checked-in lockfile and installs exclusively under
`target/react-compat`; npm needs network access on a cold cache. The production
bundle is generated from `app.tsx` using official pinned packages and has no
runtime npm dependency. The verifier returns nonzero on a failed check.

Chromium checks the rendered counter and a DOM click update. Gust uses its
headless session, paints the counter, sends a click, and checks the counter's
background color before and after. These are deliberately narrow checks, not a
claim of general React compatibility. `regex-repro.js` isolates the first
parser failure found in the bundle and can be run with `gust js`.
