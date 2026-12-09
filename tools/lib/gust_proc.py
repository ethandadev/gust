#!/usr/bin/env python3
"""Shared helpers for the Gust test tooling (compat_corpus, wpt_runner, fuzz_smoke).

Not a command. It runs a child process with a hard wall-clock timeout and an
optional resident-memory ceiling, and reports exactly how it ended: normal
exit, killed by a signal (a crash), timed out (a hang), or killed for using too
much memory. It also reports the child's peak resident set size via wait4(2).
"""

import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_GUST = ROOT / "target/release/gust"

# ru_maxrss is bytes on macOS and kilobytes on Linux.
_RSS_UNIT = 1 if sys.platform == "darwin" else 1024


def _current_rss_bytes(pid):
    result = subprocess.run(
        ["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True, check=False
    )
    try:
        return int(result.stdout.strip()) * 1024
    except ValueError:
        return 0


def run_limited(command, timeout, env=None, stdin_bytes=None, stdout_path=None,
                mem_limit_mb=None, cwd=None, capture_limit=4 * 1024 * 1024):
    """Run `command` and return a dict describing how it ended.

    Keys: returncode (None if killed by us), signal (name or None), crashed,
    timed_out, mem_exceeded, elapsed_s, maxrss_bytes, stdout (bytes, truncated
    to capture_limit unless stdout_path is given, in which case it is written
    to that file and stdout is b""), stderr (bytes, truncated).
    """
    with tempfile.TemporaryFile() as err, tempfile.TemporaryFile() as inp:
        out_file = open(stdout_path, "wb") if stdout_path else tempfile.TemporaryFile()
        try:
            if stdin_bytes is not None:
                inp.write(stdin_bytes)
                inp.flush()
            inp.seek(0)
            started = time.perf_counter()
            proc = subprocess.Popen(
                command, stdin=inp if stdin_bytes is not None else subprocess.DEVNULL,
                stdout=out_file, stderr=err, env=env, cwd=cwd, start_new_session=True,
            )
            deadline = started + timeout
            timed_out = mem_exceeded = False
            next_mem_check = started + 0.2
            delay = 0.001
            status = rusage = None
            while True:
                pid, status, rusage = os.wait4(proc.pid, os.WNOHANG)
                if pid:
                    break
                now = time.perf_counter()
                if now >= deadline:
                    timed_out = True
                elif mem_limit_mb and now >= next_mem_check:
                    next_mem_check = now + 0.2
                    if _current_rss_bytes(proc.pid) > mem_limit_mb * 1024 * 1024:
                        mem_exceeded = True
                if timed_out or mem_exceeded:
                    try:
                        os.killpg(proc.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    _, status, rusage = os.wait4(proc.pid, 0)
                    break
                time.sleep(delay)
                delay = min(delay * 2, 0.02)
            elapsed = time.perf_counter() - started
            proc.returncode = 0  # reaped via wait4; keep Popen quiet
            # Reap anything the child left behind in its process group.
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass

            code = os.waitstatus_to_exitcode(status)
            sig = None
            if code < 0:
                try:
                    sig = signal.Signals(-code).name
                except ValueError:
                    sig = f"signal {-code}"
            killed_by_us = timed_out or mem_exceeded
            out_file.flush()
            if stdout_path:
                stdout = b""
            else:
                out_file.seek(0)
                stdout = out_file.read(capture_limit)
            err.seek(0)
            stderr = err.read(capture_limit)
            return {
                "returncode": None if killed_by_us else (code if code >= 0 else None),
                "signal": None if killed_by_us else sig,
                "crashed": sig is not None and not killed_by_us,
                "timed_out": timed_out,
                "mem_exceeded": mem_exceeded,
                "elapsed_s": elapsed,
                "maxrss_bytes": rusage.ru_maxrss * _RSS_UNIT,
                "stdout": stdout,
                "stderr": stderr,
            }
        finally:
            out_file.close()


def find_gust(path=None):
    binary = Path(path) if path else DEFAULT_GUST
    if not os.access(binary, os.X_OK):
        raise SystemExit(
            f"Gust binary not found at {binary}. Build it with `cargo build --release --locked`."
        )
    return binary.resolve()


def text(data):
    return data.decode("utf-8", errors="replace")
