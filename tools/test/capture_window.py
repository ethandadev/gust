#!/usr/bin/env python3
"""Capture Gust's native window, including its AppKit title bar when available.

Full-window capture requires a logged-in macOS desktop and Screen Recording
permission for the calling terminal. A capture without keyboard exercises
falls back to Gust's native content-view PNG, which omits the AppKit title bar.
Tab and scroll exercises also require permission to post keyboard events.
Build and sign the app first with ./tools/package/package.sh.

The --scroll check posts Down Arrow events directly to Gust's process.
Use it with a long page such as https://www.rfc-editor.org/rfc/rfc1034.html.
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
FRAME = re.compile(r'"navigation_to_(?:draw|present)_ns"')
SWIFT = '''import AppKit
import Carbon.HIToolbox
import CoreGraphics
import Foundation

let pid = pid_t(CommandLine.arguments[1])!
let action = CommandLine.arguments[2]
if action == "window" {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                             kCGNullWindowID) as? [[String: Any]] ?? []
    for window in windows {
        if (window[kCGWindowOwnerPID as String] as? Int) == Int(pid),
           (window[kCGWindowLayer as String] as? Int) == 0,
           let number = window[kCGWindowNumber as String] as? Int {
            print(number)
            print(window[kCGWindowName as String] as? String ?? "")
            break
        }
    }
    exit(0)
}

guard CGPreflightPostEventAccess() else {
    FileHandle.standardError.write(Data("Grant permission to post keyboard events and retry.\\n".utf8))
    exit(1)
}
NSRunningApplication(processIdentifier: pid)?.activate(options: [])
let source = CGEventSource(stateID: .hidSystemState)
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
while let action = readLine() {
    switch action {
    case "open":
        key(kVK_ANSI_T, flags: .maskCommand)
    case "navigate":
        for character in CommandLine.arguments[3].utf16 {
            key(kVK_ANSI_A, character: character)
        }
        key(kVK_Return)
    case "previous":
        key(kVK_LeftArrow, flags: [.maskCommand, .maskAlternate])
    case "next":
        key(kVK_RightArrow, flags: [.maskCommand, .maskAlternate])
    case "reload":
        key(kVK_ANSI_R, flags: .maskCommand)
    case "close":
        key(kVK_ANSI_W, flags: .maskCommand)
    case "scroll":
        let start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        for index in 0..<240 {
            key(kVK_DownArrow)
            if index < 239 {
                Thread.sleep(forTimeInterval: 0.002)
            }
        }
        let end = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        FileHandle.standardOutput.write(Data("\\(start) \\(end)\\n".utf8))
    default:
        exit(2)
    }
    FileHandle.standardOutput.write(Data("OK\\n".utf8))
}
'''


def send_key(keyboard, action):
    keyboard.stdin.write(action + '\n')
    keyboard.stdin.flush()
    if keyboard.stdout.readline().strip() != 'OK':
        raise RuntimeError(f'Could not send keyboard action {action}')


def read_log(log):
    # The child shares the stderr file offset. Read without moving it.
    size = os.fstat(log.fileno()).st_size
    return os.pread(log.fileno(), size, 0).decode(errors='replace')


def wait_for_window(process, helper, log, description, *, frames=0, title=None,
                    window_grace=None):
    deadline = time.monotonic() + 30
    messages = ''
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f'Gust exited early with status {process.returncode}')
        messages = read_log(log)
        window = subprocess.run(
            [str(helper), str(process.pid), 'window'], check=True, capture_output=True, text=True,
        ).stdout.splitlines()
        if len(FRAME.findall(messages)) >= frames:
            if window:
                window_id, current_title = window
                if title is None or current_title == title:
                    return window_id, current_title
            if window_grace is not None:
                deadline = min(deadline, time.monotonic() + window_grace)
                window_grace = None
        time.sleep(0.25)
    raise RuntimeError(f'Timed out waiting for {description}. Gust log:\n{messages}')


def capture(window, path):
    path = path.resolve()
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as directory:
        image = Path(directory) / path.name
        subprocess.run(['screencapture', '-x', '-o', '-l' + window, str(image)], check=True)
        if not image.is_file() or image.stat().st_size == 0:
            raise RuntimeError('Window capture failed. Check Screen Recording permission.')
        image.replace(path)
    print(f'Captured full native window with AppKit title bar to {path} (window {window})', flush=True)


@contextmanager
def launch(binary, url, env, log):
    with subprocess.Popen(
        [str(binary), 'browse', url], env=env, stdout=subprocess.DEVNULL, stderr=log,
    ) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def capture_content_view(binary, url, env, output):
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as directory, tempfile.TemporaryFile() as log:
        snapshot = Path(directory) / 'content-view.png'
        with launch(binary, url, dict(env, GUST_SNAPSHOT_PATH=str(snapshot)), log) as process:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                if snapshot.is_file() and snapshot.stat().st_size > 0:
                    snapshot.replace(output)
                    print(f'Captured native content-view PNG to {output} (AppKit title bar omitted)', flush=True)
                    return
                if process.poll() is not None:
                    break
                time.sleep(0.05)
            raise RuntimeError(f'Gust did not save a native content-view snapshot. Gust log:\n{read_log(log)}')


def exercise_tabs(process, helper, log, first_title, second_url, output):
    if not first_title:
        raise RuntimeError('Window titles are unavailable. Check Screen Recording permission.')
    with subprocess.Popen(
        ['swift', '-e', SWIFT, str(process.pid), 'keyboard', second_url],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as keyboard:
        try:
            send_key(keyboard, 'open')
            wait_for_window(process, helper, log, 'new tab', title='Gust')
            send_key(keyboard, 'navigate')
            window, second_title = wait_for_window(process, helper, log, 'second tab to render', frames=2)
            capture(window, output.with_name(f'{output.stem}-two-tabs{output.suffix}'))

            send_key(keyboard, 'reload')
            wait_for_window(process, helper, log, 'second tab to reload', frames=3, title=second_title)
            send_key(keyboard, 'previous')
            wait_for_window(process, helper, log, 'first tab to render after switching', frames=4, title=first_title)
            send_key(keyboard, 'next')
            wait_for_window(process, helper, log, 'second tab to render after switching', frames=5, title=second_title)
            send_key(keyboard, 'close')
            window, _ = wait_for_window(process, helper, log, 'first tab to render after closing second', frames=6, title=first_title)
            capture(window, output.with_name(f'{output.stem}-after-close{output.suffix}'))
        finally:
            keyboard.stdin.close()
    print('Verified opening, loading, reloading, switching, and closing tabs.', flush=True)


def exercise_scroll(process, helper, log):
    with subprocess.Popen(
        [str(helper), str(process.pid), 'keyboard'],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as keyboard:
        keyboard.stdin.write('scroll\n')
        keyboard.stdin.flush()
        timestamps = keyboard.stdout.readline().split()
        if len(timestamps) != 2 or keyboard.stdout.readline().strip() != 'OK':
            raise RuntimeError('Could not post the scroll key burst')
        start, end = map(int, timestamps)
        keyboard.stdin.close()

    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        messages = read_log(log)
        frames = [
            json.loads(line.removeprefix('GUST_TIMING '))
            for line in messages.splitlines()
            if line.startswith('GUST_TIMING ') and line.endswith('}')
        ]
        draws = [
            frame for frame in frames
            if frame.get('scroll_draw_ns', 0) >= start
        ]
        if draws and draws[-1]['scroll_offset_css_px'] == 9600:
            during = {
                frame['scroll_offset_css_px'] for frame in draws
                if frame['scroll_draw_ns'] < end
            }
            if len(during) < 10:
                raise RuntimeError(f'Only {len(during)} distinct scroll positions drawn during input')
            print(
                f'Verified {len(during)} positions drawn during the key burst and a final offset of 9600 CSS px.',
                flush=True,
            )
            return
        time.sleep(0.05)
    raise RuntimeError(f'Expected a final scroll offset of 9600 CSS px. Use a page with at least 9600 CSS px of vertical scroll. Gust log:\n{messages}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, default=ROOT / 'target/release/Gust.app')
    parser.add_argument('--output', type=Path, default=ROOT / 'target/gust-window.png')
    parser.add_argument('--url', default='https://example.com/')
    parser.add_argument('--second-url', help='Exercise native tab shortcuts with this second page and save additional captures')
    parser.add_argument('--scroll', action='store_true', help='Exercise scrolling with PID-targeted Down Arrow events on a page with at least 9600 CSS px of vertical scroll')
    args = parser.parse_args()
    binary = args.app / 'Contents/MacOS/Gust'
    if not binary.is_file():
        parser.error(f'{binary} not found. Run ./tools/package/package.sh first.')
    env = os.environ.copy()
    env['GUST_TIMING'] = '1'
    env.pop('GUST_SNAPSHOT_PATH', None)
    keyboard_exercise = args.scroll or args.second_url is not None
    try:
        with tempfile.TemporaryDirectory() as directory, tempfile.TemporaryFile() as log:
            source = Path(directory) / 'window.swift'
            source.write_text(SWIFT)
            helper = Path(directory) / 'window'
            subprocess.run(['swiftc', str(source), '-o', str(helper)], check=True)
            with launch(binary, args.url, env, log) as process:
                window, first_title = wait_for_window(
                    process, helper, log, 'first rendered page', frames=1,
                    window_grace=None if keyboard_exercise else 2,
                )
                capture(window, args.output)
                if args.scroll:
                    exercise_scroll(process, helper, log)
                if args.second_url:
                    exercise_tabs(process, helper, log, first_title, args.second_url, args.output)
    except (RuntimeError, OSError, subprocess.SubprocessError) as error:
        if keyboard_exercise:
            raise
        print(f'Full-window capture unavailable. {str(error).splitlines()[0]}', file=sys.stderr)
        capture_content_view(binary, args.url, env, args.output)


if __name__ == '__main__':
    main()
