#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the production WM, rasterizer and system UI on a private Direct fixture."""
import contextlib
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

target = Path(sys.argv[1]).resolve()


@contextlib.contextmanager
def child(*args, **kwargs):
    p = subprocess.Popen(args, **kwargs)
    try:
        yield p
    finally:
        p.terminate()
        p.wait(5)


with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
    wm_socket = Path(tmp) / "shell.sock"
    wm = stack.enter_context(
        child(
            target / "examples/cognitive_fixture",
            wm_socket,
            "direct-panels",
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            bufsize=0,
        )
    )

    def state():
        wm.stdin.write(b"state\n")
        while line := wm.stdout.readline():
            if line.startswith(b"{"):
                return json.loads(line)
        raise RuntimeError("WM exited")

    for _ in range(200):
        if wm_socket.exists():
            break
        if wm.poll() is not None:
            raise RuntimeError("WM exited before binding")
        time.sleep(0.01)
    else:
        raise RuntimeError("WM socket not ready")
    system = stack.enter_context(
        child(
            target / "xr-system-ui",
            "run",
            "--socket",
            wm_socket,
            stdout=subprocess.DEVNULL,
            env={
                **os.environ,
                "XR_SYSTEM_UI_PREFERENCES_FILE": str(Path(tmp) / "preferences.json"),
            },
        )
    )

    def current():
        m = state()
        out = subprocess.run(
            [target / "xr-shellctl", "--socket", wm_socket, "--request", "GetSnapshot"],
            capture_output=True,
            text=True,
            check=True,
        )
        peer = next(
            (
                p
                for p in json.loads(out.stdout)["payload"]["components"]
                if p["endpoint"] == "system_ui"
            ),
            {},
        )
        marker = m.get("selection_marker")
        if marker:
            prefix = f"aether-selection:shell-panel:component:{peer['component_id']}:control-space:"
            assert marker.startswith(prefix), marker
            marker = marker[len(prefix):]
        return (
            marker,
            m["selection_raster_changes"],
            peer.get("scene_revision"),
        )

    for i in range(100):
        old = current()
        if old[0] == "theme-qingkong" and old[1]:
            break
        time.sleep(0.08)
    else:
        raise RuntimeError(("initial marker missing", old))
    time.sleep(0.3)
    base = current()
    assert int(base[2]) > 0
    for preset in ("liuxia", "xingye", "lingtou", "qingkong"):
        subprocess.run(
            [
                target / "xr-shellctl",
                "--socket",
                wm_socket,
                "--request",
                "SetAetherPreset",
                "--payload",
                json.dumps(preset),
            ],
            capture_output=True,
            check=True,
        )
        time.sleep(0.65)
        sample = current()
        print(preset, sample, flush=True)
        assert sample == (f"theme-{preset}", base[1], base[2])
    print("initial", base, "unchanged raster and UI scene across all transitions")
    subprocess.run(
        [target / "xr-shellctl", "--socket", wm_socket, "--request", "SetAetherPreset",
         "--payload", json.dumps("xingye")],
        capture_output=True, check=True,
    )
    wm.stdin.write(b"settle\n")
    for _ in range(100):
        settled = current()
        if settled == ("theme-xingye", base[1] + 1, base[2]):
            break
        time.sleep(0.025)
    else:
        raise RuntimeError(("settled palette did not repaint once", settled, base))
    base = settled
    subprocess.run(
        [
            target / "xr-shellctl",
            "--socket",
            wm_socket,
            "--request",
            "ComponentIntent",
            "--payload",
            json.dumps({"endpoint": "system_ui", "panel": "details", "intent": "show"}),
        ],
        capture_output=True,
        check=True,
    )
    for _ in range(100):
        content = current()
        if content[1] > base[1] and int(content[2]) > int(base[2]):
            break
        time.sleep(0.025)
    else:
        raise RuntimeError("real panel content did not update")
    print("content update", content)

    def control(sample):
        roots = [row for row in sample["managed"] if row[0].endswith(":control-space")]
        assert len(roots) <= 1, roots
        return roots[0] if roots else None

    def wait_for(predicate):
        for _ in range(100):
            sample = state()
            if predicate(sample):
                return sample
            time.sleep(0.025)
        raise RuntimeError(("navigation did not settle", sample))

    details = control(state())
    assert details
    wm.stdin.write(b"esc-down\n")
    home = wait_for(lambda sample: sample["selection_marker"])
    assert control(home) == details
    wm.stdin.write(b"esc-down\n")
    time.sleep(0.15)
    assert control(state()) == details
    wm.stdin.write(b"esc-up\nback\n")
    wait_for(lambda sample: not control(sample))
    print("details -> home retained the frame, held Esc did not repeat, controller closed home")
