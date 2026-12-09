#!/usr/bin/env python3
"""Drive the packaged Gust.app through a real download from a local HTTPS fixture.

It starts tests/support/download_fixture.py (a loopback HTTPS server with a throwaway CA), launches
Gust with GUST_TEST_FIXTURE_ROOT (trust for that CA, loopback hosts only; only an app built with
the test hooks honors it) and GUST_DOWNLOAD_DIR (a
temporary folder), then types an attachment URL into the address bar with real key events, and:

  * screenshots the window with the downloads popover while the file is still arriving,
  * pauses and resumes it with the popover's buttons, then lets it finish and screenshots the toast,
  * checks the file's bytes, that no .download file is left, and the com.apple.quarantine xattr,
  * toggles the popover with Cmd-Shift-J and Cmd-J,
  * Option-clicks a link on the fixture page to download it, cancels, retries and removes it,
  * downloads an executable-like file (warning styling, the confirmation before opening it),
  * quits with Cmd-Q in the middle of a download, relaunches, and resumes it with a Range request.

Needs a logged-in desktop, Screen Recording permission (screencapture) and permission to post
keyboard and mouse events, like tools/test/capture_window.py. Build and sign the app first with
./tools/package/package.sh --test-hooks (or pass --package). An ordinary release app ignores
GUST_TEST_FIXTURE_ROOT, so this check needs the test-hooks app at target/test-hooks/release/Gust.app.
Screenshots go to --output-dir (default target/downloads-app).
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
# The app-driving scripts need the test-only trust hooks, which release builds compile out.
TEST_HOOKS_APP = ROOT / 'target/test-hooks/release/Gust.app'


def package_test_hooks_app():
    """Builds and signs the app with the `test-hooks` feature (a separate target directory)."""
    subprocess.run([str(ROOT / 'tools/package/package.sh'), '--test-hooks'], check=True)

SWIFT = r'''import AppKit
import Carbon.HIToolbox
import CoreGraphics
import Foundation

let pid = pid_t(CommandLine.arguments[1])!
guard CGPreflightPostEventAccess() else {
    FileHandle.standardError.write(Data("Grant permission to post keyboard events and retry.\n".utf8))
    exit(1)
}
let source = CGEventSource(stateID: .hidSystemState)
let codes: [String: Int] = [
    "a": kVK_ANSI_A, "d": kVK_ANSI_D, "j": kVK_ANSI_J, "l": kVK_ANSI_L, "t": kVK_ANSI_T,
    "w": kVK_ANSI_W, "q": kVK_ANSI_Q, "return": kVK_Return, "escape": kVK_Escape, "tab": kVK_Tab,
]

func key(_ code: Int, flags: CGEventFlags = [], character: UInt16? = nil) {
    for down in [true, false] {
        let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(code), keyDown: down)!
        event.flags = flags
        if var value = character {
            event.keyboardSetUnicodeString(stringLength: 1, unicodeString: &value)
        }
        event.postToPid(pid)
    }
}

// One line per on-screen window of the process: id x y width height layer title.
func windowInfo() -> String {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                             kCGNullWindowID) as? [[String: Any]] ?? []
    var lines: [String] = []
    for window in windows {
        if (window[kCGWindowOwnerPID as String] as? Int) == Int(pid),
           let number = window[kCGWindowNumber as String] as? Int,
           let bounds = window[kCGWindowBounds as String] as? [String: Double] {
            let layer = window[kCGWindowLayer as String] as? Int ?? 0
            lines.append("\(number) \(Int(bounds["X"]!)) \(Int(bounds["Y"]!)) \(Int(bounds["Width"]!)) \(Int(bounds["Height"]!)) \(layer) \(window[kCGWindowName as String] as? String ?? "")")
        }
    }
    return lines.joined(separator: "\n")
}

// Events posted to a pid skip the window server's hit test, so name the window under the pointer
// (the frontmost window of the process that contains the point) or AppKit drops the click.
func windowUnder(_ point: CGPoint) -> Int64 {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                             kCGNullWindowID) as? [[String: Any]] ?? []
    for window in windows {
        if (window[kCGWindowOwnerPID as String] as? Int) == Int(pid),
           let number = window[kCGWindowNumber as String] as? Int,
           let b = window[kCGWindowBounds as String] as? [String: Double],
           point.x >= b["X"]!, point.x < b["X"]! + b["Width"]!,
           point.y >= b["Y"]!, point.y < b["Y"]! + b["Height"]! {
            return Int64(number)
        }
    }
    return 0
}

func mouse(_ type: CGEventType, _ point: CGPoint, flags: CGEventFlags) {
    let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: .left)!
    event.flags = flags
    event.setIntegerValueField(.mouseEventClickState, value: 1)
    let number = windowUnder(point)
    event.setIntegerValueField(CGEventField(rawValue: 91)!, value: number)  // window under pointer
    event.setIntegerValueField(CGEventField(rawValue: 92)!, value: number)  // ...that can handle it
    event.post(tap: .cghidEventTap)
    usleep(30_000)
}

NSRunningApplication(processIdentifier: pid)?.activate(options: [])
while let line = readLine() {
    let parts = line.split(separator: " ", maxSplits: 1).map(String.init)
    switch parts[0] {
    case "window":
        print(windowInfo())
    case "type":
        for character in parts[1].utf16 { key(kVK_ANSI_A, character: character) }
    case "key":
        var flags: CGEventFlags = []
        var code = 0
        for piece in parts[1].split(separator: "+").map(String.init) {
            switch piece {
            case "cmd": flags.insert(.maskCommand)
            case "shift": flags.insert(.maskShift)
            case "option": flags.insert(.maskAlternate)
            default: code = codes[piece] ?? 0
            }
        }
        key(code, flags: flags)
    case "click", "optionclick":
        let numbers = parts[1].split(separator: " ").compactMap { Double($0) }
        let point = CGPoint(x: numbers[0], y: numbers[1])
        let flags: CGEventFlags = parts[0] == "optionclick" ? .maskAlternate : []
        mouse(.mouseMoved, point, flags: flags)
        mouse(.leftMouseDown, point, flags: flags)
        mouse(.leftMouseUp, point, flags: flags)
    default:
        exit(2)
    }
    print("OK")
    fflush(stdout)
}
'''


class Helper:
    def __init__(self, directory, pid):
        source = Path(directory) / 'helper.swift'
        source.write_text(SWIFT)
        binary = Path(directory) / 'helper'
        subprocess.run(['swiftc', '-O', str(source), '-o', str(binary)], check=True)
        self.process = subprocess.Popen(
            [str(binary), str(pid)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        )

    def send(self, line):
        self.process.stdin.write(line + '\n')
        self.process.stdin.flush()
        reply = []
        while True:
            text = self.process.stdout.readline()
            if not text:
                raise RuntimeError(f'helper stopped while handling {line!r}')
            if text.strip() == 'OK':
                return '\n'.join(reply)
            reply.append(text.rstrip('\n'))

    def windows(self):
        found = []
        for line in self.send('window').splitlines():
            info = line.split(' ', 6)
            if len(info) >= 6:
                found.append({'id': info[0], 'x': int(info[1]), 'y': int(info[2]), 'w': int(info[3]),
                              'h': int(info[4]), 'layer': int(info[5]),
                              'title': info[6] if len(info) > 6 else ''})
        return found

    def window(self):
        """The main window: the largest one the process has on screen."""
        found = self.windows()
        return max(found, key=lambda w: w['w'] * w['h']) if found else None

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=5)


@contextmanager
def fixture():
    process = subprocess.Popen(
        [sys.executable, str(ROOT / 'tests/support/download_fixture.py')],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    )
    try:
        port = int(process.stdout.readline())
        directory = Path(process.stdout.readline().strip())
        yield port, directory
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()


def expected_bytes(size):
    return bytes((i * 131 + 17) & 0xFF for i in range(size))


def shot(helper, path):
    """Capture the main window by its own id, so overlapping system dialogs and other apps never end
    up in the picture. The downloads popover and the toast are part of that capture."""
    path.parent.mkdir(parents=True, exist_ok=True)
    windows = helper.windows()
    if not windows:
        raise RuntimeError('no Gust window on screen')
    main = max(windows, key=lambda w: w['w'] * w['h'])
    subprocess.run(['screencapture', '-x', '-o', '-l' + main['id'], str(path)], check=True)
    if not path.is_file() or path.stat().st_size == 0:
        raise RuntimeError('screencapture produced nothing. Check Screen Recording permission.')
    print(f'  screenshot: {path}', flush=True)


def wait_for(description, predicate, timeout=30, interval=0.1):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(interval)
    raise RuntimeError(f'timed out waiting for {description}')


def quarantine(path):
    result = subprocess.run(['xattr', '-p', 'com.apple.quarantine', str(path)],
                            capture_output=True, text=True)
    return result.stdout.strip() if result.returncode == 0 else None


class Session:
    """One launch of Gust against the fixture, with a helper that types, clicks and captures."""

    def __init__(self, binary, env, url, scratch, name):
        self.log = open(scratch / f'{name}.log', 'w')
        self.process = subprocess.Popen([str(binary), 'browse', url], env=env,
                                        stdout=subprocess.DEVNULL, stderr=self.log)
        self.helper = Helper(scratch, self.process.pid)

    # Geometry of the downloads popover, measured from a capture: the popover is its own window,
    # and its rows are 56 points tall, newest first.
    def popover(self):
        windows = self.helper.windows()
        if len(windows) < 2:
            return None
        main = max(windows, key=lambda w: w['w'] * w['h'])
        others = [w for w in windows if w is not main and w['layer'] == 0]
        return max(others, key=lambda w: w['w'] * w['h']) if others else None

    def click_row(self, row, which):
        pop = self.popover()
        if pop is None:
            raise RuntimeError('the downloads popover is not open')
        x = pop['x'] + pop['w'] - {'primary': 43.5, 'secondary': 75.5}[which]
        y = pop['y'] + 87.5 + 56 * row
        self.helper.send(f'click {x} {y}')

    def click_clear(self):
        pop = self.popover()
        self.helper.send(f"click {pop['x'] + pop['w'] - 43} {pop['y'] + 35}")

    def click_row_body(self, row):
        pop = self.popover()
        self.helper.send(f"click {pop['x'] + 140} {pop['y'] + 87.5 + 56 * row}")

    def navigate(self, url):
        self.helper.send('key cmd+l')
        time.sleep(0.2)
        self.helper.send('type ' + url)
        self.helper.send('key return')

    def quit(self):
        """Quit through the menu's key equivalent so applicationWillTerminate runs."""
        self.helper.send('key cmd+q')
        try:
            code = self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            code = None
        return code

    def kill(self):
        try:
            self.helper.close()
        except Exception:
            pass
        if self.process.poll() is None:
            self.process.terminate()
        try:
            self.process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            self.process.kill()
        self.log.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, default=TEST_HOOKS_APP)
    parser.add_argument('--package', action='store_true', help='build the test-hooks app first')
    parser.add_argument('--output-dir', type=Path, default=ROOT / 'target/downloads-app')
    args = parser.parse_args()
    if args.package:
        package_test_hooks_app()
    binary = args.app / 'Contents/MacOS/Gust'
    if not binary.is_file():
        parser.error(f'{binary} not found. Run ./tools/package/package.sh --test-hooks first (or pass --package).')
    out = args.output_dir.resolve()
    checks = []

    def check(name, ok, detail=''):
        checks.append((name, ok))
        print(f"{'PASS' if ok else 'FAIL'}  {name}{('  ' + detail) if detail else ''}", flush=True)

    slow = 'chunk=32768&delay=60'  # 6 MB takes about 11 seconds
    with fixture() as (port, certs), tempfile.TemporaryDirectory(prefix='gust-app-') as scratch:
        scratch = Path(scratch)
        downloads = scratch / 'Downloads'
        state = scratch / 'downloads.json'
        env = os.environ.copy()
        env.update({
            'GUST_TEST_FIXTURE_ROOT': str(certs / 'ca.der'),
            'GUST_DOWNLOAD_DIR': str(downloads),
            'GUST_DOWNLOAD_STATE': str(state),
        })
        base = f'https://localhost:{port}'
        session = Session(binary, env, f'{base}/page', scratch, 'first')
        helper = session.helper
        try:
            wait_for('the Gust window', helper.window)
            time.sleep(2.5)  # first page render
            main_window = helper.window()
            shot(helper, out / '01-fixture-page.png')

            print('1. Navigate to an attachment through the address bar', flush=True)
            session.navigate(f'{base}/file/6000000?cd=attachment%3B%20filename%3D%22navigated.bin%22&{slow}')
            partial = wait_for('a partial file', lambda: next(downloads.glob('navigated.bin.download'), None)
                               if downloads.is_dir() else None)
            wait_for('the popover to open by itself', session.popover, timeout=5)
            check('popover opened by itself when the download started', True)
            time.sleep(1.5)
            shot(helper, out / '02-popover-mid-download.png')
            size_mid = partial.stat().st_size
            check('partial file is growing while the popover shows it', 0 < size_mid < 6000000, f'{size_mid} bytes')
            title = helper.window()['title']
            check('tab went back to the fixture page', 'Download fixture' in title, repr(title))

            print('2. Pause, then resume, from the popover buttons', flush=True)
            session.click_row(0, 'secondary')
            time.sleep(1.0)
            paused_a = partial.stat().st_size
            time.sleep(1.5)
            paused_b = partial.stat().st_size
            shot(helper, out / '03-paused.png')
            check('pause stops the transfer', paused_a == paused_b and paused_a > size_mid, f'{paused_a} -> {paused_b}')
            session.click_row(0, 'secondary')
            time.sleep(1.5)
            resumed = partial.stat().st_size
            check('resume continues from the partial file', resumed > paused_b, f'{paused_b} -> {resumed}')

            print('3. Close the popover and let the file finish', flush=True)
            helper.send('key escape')
            final = downloads / 'navigated.bin'
            wait_for('the finished file', final.exists, timeout=60)
            time.sleep(1.0)
            shot(helper, out / '04-finished-toast.png')
            data = final.read_bytes()
            check('file bytes match the fixture', data == expected_bytes(6000000), f'{len(data)} bytes')
            check('no .download left behind', not list(downloads.glob('*.download')))
            q = quarantine(final)
            check('com.apple.quarantine xattr is set', q is not None, q or '')

            print('4. Toggle the popover from the keyboard', flush=True)
            time.sleep(5)  # let the toast go
            check('popover is closed', session.popover() is None)
            helper.send('key cmd+shift+j')
            time.sleep(0.7)
            check('Cmd-Shift-J opens the popover', session.popover() is not None)
            shot(helper, out / '05-popover-finished.png')
            helper.send('key cmd+shift+j')
            time.sleep(0.7)
            check('Cmd-Shift-J closes it', session.popover() is None)
            helper.send('key cmd+j')
            time.sleep(0.7)
            check('Cmd-J opens the popover', session.popover() is not None)
            helper.send('key cmd+j')
            time.sleep(0.7)
            check('Cmd-J closes it', session.popover() is None)

            print('5. Option-click a link, cancel it, retry it, remove it', flush=True)
            link_x = main_window['x'] + 200
            link_y = main_window['y'] + 211  # "report.bin" on the fixture page
            for attempt in range(3):  # the first click can only bring the window forward
                helper.send(f'optionclick {link_x} {link_y}')
                time.sleep(2)
                if (downloads / 'report.bin.download').exists():
                    break
            wait_for('report.bin.download', lambda: (downloads / 'report.bin.download').exists(), timeout=5)
            wait_for('the popover', session.popover, timeout=5)
            time.sleep(1.0)
            shot(helper, out / '06-option-click-download.png')
            check('Option-click on a link starts a download', True)
            session.click_row(0, 'primary')  # cancel
            time.sleep(1.0)
            check('cancel deletes the partial file', not (downloads / 'report.bin.download').exists())
            shot(helper, out / '07-cancelled.png')
            session.click_row(0, 'primary')  # retry
            time.sleep(1.5)
            check('retry starts the file again', (downloads / 'report.bin.download').exists())
            session.click_row(0, 'primary')  # cancel again
            time.sleep(1.0)
            session.click_row(0, 'secondary')  # remove from list
            time.sleep(0.7)
            shot(helper, out / '08-after-remove.png')

            print('6. Executable-like attachment, and the open confirmation', flush=True)
            session.navigate(f'{base}/file/200000?cd=attachment%3B%20filename%3D%22install.command%22')
            wait_for('install.command', (downloads / 'install.command').exists, timeout=20)
            time.sleep(1.2)
            shot(helper, out / '09-dangerous-row.png')
            check('executable-like file is quarantined', quarantine(downloads / 'install.command') is not None)
            session.click_row_body(0)  # a click on a finished row asks to open it
            time.sleep(1.2)
            shot(helper, out / '10-open-confirmation.png')
            helper.send('key escape')  # Cancel is the default answer; never "Open Anyway"
            time.sleep(0.5)

            print('7. Clear finished downloads', flush=True)
            if session.popover() is None:
                helper.send('key cmd+shift+j')
                time.sleep(0.7)
            session.click_clear()
            time.sleep(0.8)
            shot(helper, out / '11-cleared.png')

            print('8. Quit in the middle of a download, relaunch, resume', flush=True)
            session.navigate(f'{base}/file/6000000?cd=attachment%3B%20filename%3D%22interrupted.bin%22&{slow}')
            interrupted = wait_for('interrupted.bin.download', lambda: next(downloads.glob('interrupted.bin.download'), None))
            time.sleep(3)
            code = session.quit()
            check('Cmd-Q quits the app', code == 0, f'exit status {code}')
            kept = interrupted.stat().st_size if interrupted.exists() else 0
            check('partial file survives the quit', 0 < kept < 6000000, f'{kept} bytes')
            saved = json.loads(state.read_text()) if state.is_file() else None
            listed = saved if isinstance(saved, list) else (saved or {}).get('downloads', [])
            check('download list was written at quit', bool(listed), f'{len(listed)} entries')
        finally:
            session.kill()

        second = Session(binary, env, f'{base}/page', scratch, 'second')
        try:
            wait_for('the second window', second.helper.window)
            time.sleep(3)
            shot(second.helper, out / '12-relaunch-paused.png')
            check('interrupted download comes back paused without opening the popover',
                  second.popover() is None)
            second.helper.send('key cmd+shift+j')
            time.sleep(0.8)
            check('its row is in the popover', second.popover() is not None)
            shot(second.helper, out / '13-relaunch-popover.png')
            before = interrupted.stat().st_size
            second.click_row(0, 'secondary')  # resume
            wait_for('interrupted.bin', (downloads / 'interrupted.bin').exists, timeout=60)
            data = (downloads / 'interrupted.bin').read_bytes()
            check('resumed file is complete and correct', data == expected_bytes(6000000), f'{before} bytes kept, {len(data)} total')
            log = certs / 'requests.log'
            ranges = [line for line in log.read_text().splitlines() if 'interrupted.bin' in line and 'range=bytes=' in line]
            check('resume sent a Range request', bool(ranges), ranges[-1] if ranges else '')
        finally:
            second.kill()

        (out / 'downloads-folder.txt').write_text(
            '\n'.join(sorted(p.name for p in downloads.iterdir())) + '\n')

    failed = [name for name, ok in checks if not ok]
    print(f'{len(checks) - len(failed)}/{len(checks)} checks passed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
