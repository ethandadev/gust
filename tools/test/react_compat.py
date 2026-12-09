#!/usr/bin/env python3
"""Build and check a real production React app in Chromium and Gust.

Requires npm, Node, Chrome, macOS sips, and a built Gust binary. All installed
packages and generated files live under target/react-compat. Exit 1 on failure.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bench"))
from compare_chromium import find_chrome, validate_snapshot  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "fixtures/react-compat"
OUT = ROOT / "target/react-compat"
TIMEOUT = 60


def run(command, **kwargs):
    return subprocess.run(command, check=True, timeout=TIMEOUT, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--chrome", type=Path)
    args = parser.parse_args()
    chrome = args.chrome or find_chrome()
    if not chrome:
        parser.error("Chrome not found; pass --chrome")
    OUT.mkdir(parents=True, exist_ok=True)
    for name in ("package.json", "package-lock.json", "app.tsx"):
        shutil.copyfile(FIXTURE / name, OUT / name)
    run(["npm", "ci", "--no-audit", "--no-fund"], cwd=OUT)
    bundle = OUT / "app.js"
    run([str(OUT / "node_modules/.bin/esbuild"), str(OUT / "app.tsx"), "--bundle", "--minify", "--platform=browser", "--target=es2020", '--define:process.env.NODE_ENV="production"', "--outfile=" + str(bundle)])
    html = OUT / "index.html"
    script = bundle.read_text().replace("</script", "<\\/script")
    html.write_text('<!doctype html><html><head><meta charset="utf-8"><title>React compatibility</title></head><body><div id="root"></div><script>' + script + '</script></body></html>')
    # Chromium exercises the same bundle and checks both the initial render and
    # the update via a DOM click. No network is needed after npm ci.
    chrome_html = OUT / "chromium-check.html"
    chrome_html.write_text(html.read_text().replace('</body>', '''<script>
let attempts = 0;
function checkReact() {
  const button = document.getElementById('counter');
  if (!button && attempts++ < 100) return setTimeout(checkReact, 10);
  if (!button || button.textContent !== 'Count: 0') { document.body.dataset.result = 'mount-failed'; return; }
  button.click();
  setTimeout(() => { document.body.dataset.result = button.textContent === 'Count: 1' ? 'pass' : 'update-failed'; }, 100);
}
setTimeout(checkReact, 10);
</script></body>'''))
    result = run([str(chrome), "--headless", "--disable-gpu", "--no-first-run", "--no-default-browser-check", "--no-proxy-server", "--user-data-dir=" + str(OUT / "chrome-profile"), "--virtual-time-budget=3000", "--dump-dom", chrome_html.as_uri()], capture_output=True, text=True)
    (OUT / "chromium-dom.html").write_text(result.stdout)
    if 'data-result="pass"' not in result.stdout:
        raise RuntimeError("Chromium mount/update failed; DOM saved to chromium-dom.html")
    print("Chromium: React mount and counter update passed", flush=True)
    # session is strict about script errors, unlike the screenshot command.
    proc = subprocess.Popen([str(args.gust), "session", str(html), "800", "600", "1"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        commands = f"paint {OUT / 'gust-initial.png'}\nclick 40 100 {OUT / 'gust-click.png'}\nquit\n"
        stdout, stderr = proc.communicate(commands, timeout=TIMEOUT)
    except subprocess.TimeoutExpired:
        proc.kill(); proc.communicate()
        raise RuntimeError("Gust session timed out")
    if proc.returncode or stdout.splitlines() != ["READY", "OK", "OK"]:
        raise RuntimeError("Gust session failed: " + (stderr.strip() or stdout.strip() or f"exit {proc.returncode}"))
    for filename, color in [("gust-initial.png", (40, 80, 200)), ("gust-click.png", (20, 180, 60))]:
        validate_snapshot(OUT / filename, {"colors": [((30, 100), color)], "text_regions": []}, TIMEOUT)
    print("Gust: React mount and counter update passed")


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        print(f"React compatibility FAILED: {error}", file=sys.stderr)
        sys.exit(1)
