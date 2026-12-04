#!/usr/bin/env python3
"""Start the supplied release helper and query it from the supplied CLI."""

import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


class LocalConnection(http.client.HTTPConnection):
    def __init__(self, socket_path):
        super().__init__("localhost", timeout=1)
        self.socket_path = socket_path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(os.fspath(self.socket_path))


def health(process, socket_path):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"Bundled core exited before readiness ({process.returncode})")
        connection = LocalConnection(socket_path)
        try:
            connection.request("GET", "/health")
            response = connection.getresponse()
            if response.status != 200:
                raise RuntimeError(f"Bundled core health returned HTTP {response.status}")
            return json.load(response)
        except (FileNotFoundError, ConnectionRefusedError, TimeoutError):
            time.sleep(0.1)
        finally:
            connection.close()
    raise RuntimeError("Bundled core did not become ready within 30 seconds")


def cli(executable, env, *args):
    result = subprocess.run(
        [executable, *args], env=env, capture_output=True, text=True, timeout=15,
    )
    if result.returncode:
        raise RuntimeError(f"Packaged CLI {args[0]} failed: {result.stderr.strip()}")
    return result.stdout


def expect(value, expected, field):
    if value != expected:
        raise RuntimeError(f"Unexpected {field}: {value!r}, expected {expected!r}")


def smoke(helper, standalone, version):
    # Give both processes a fresh profile and run directory.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="candid-pkg-") as scratch:
        work = Path(scratch)
        root, run = work / "timeline", work / "run"
        socket_path = run / "core.sock"
        env = {
            "HOME": scratch,
            "CFFIXED_USER_HOME": scratch,
            "PATH": "/usr/bin:/bin",
            "TMPDIR": scratch,
            "CANDID_RUN_DIR": str(run),
            "CANDID_PROXY": "direct",
        }
        expect(cli(standalone, env, "--version").strip(), f"candid {version}", "CLI version")

        with (work / "core.log").open("w+") as log:
            with subprocess.Popen(
                [helper, "serve", "--root", root, "--run-dir", run, "--socket", socket_path,
                 "--parent-pid", str(os.getpid()), "--power", "battery"],
                env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            ) as process:
                try:
                    ready = health(process, socket_path)
                    for field, value in {
                        "ok": True, "version": version, "pid": process.pid,
                        "parent_pid": os.getpid(), "root": str(root), "socket": str(socket_path),
                    }.items():
                        expect(ready.get(field), value, f"core health {field}")
                    status = json.loads(cli(standalone, env, "status"))
                    expect(status["store"]["store_id"], ready["store_id"], "CLI library identity")
                    expect(status["store"]["events"], 0, "empty library event count")
                except Exception:
                    log.seek(0)
                    print(log.read(), file=sys.stderr, end="")
                    raise
                finally:
                    if process.poll() is None:
                        process.terminate()
                        try:
                            process.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                            raise RuntimeError("Bundled core did not shut down within 10 seconds")
                expect(process.returncode, 0, "bundled core exit")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(f"Usage: {sys.argv[0]} <bundled core> <standalone CLI> <version>")
    smoke(*sys.argv[1:])
    print("Packaged core started, answered the extracted CLI, and shut down cleanly.")
