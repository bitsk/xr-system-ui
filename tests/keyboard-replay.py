#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the applied keyboard scene and both eyes in an isolated Lumen replay seat."""
import argparse
import math
import os
from pathlib import Path
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--motion-tools", type=Path, required=True, help="xr-debug-console/tools")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    sys.path.insert(0, str(args.motion_tools.resolve()))
    from dynamic_motion import pose, request, shell
    from immersive_motion import capture_panel, layout, wait_for

    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    rd = runtime / "xr-debug-replay"
    if runtime.name != "xr-isolated-runtime" or not (rd / "control.sock").is_socket():
        parser.error("an isolated replay seat with a focused disposable application is required")
    if not shell(rd)["focus_applied"]:
        parser.error("focus a disposable application before running the test")
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    request("pose", pose(0))
    shell(rd, "ComponentIntent", {"endpoint": "system_ui", "panel": "keyboard", "intent": "show"})

    def keys():
        return {n["id"].split(":")[-1]: n for n in layout(rd) if "keyboard_legend" in n}

    def tap(name):
        sample = pose(0)
        hand = sample["hands"][1]
        centre = keys()[name]["position_m"]
        delta = [x - y for x, y in zip(centre, hand["origin"])]
        hand["direction"] = [x / math.hypot(*delta) for x in delta]
        for down in (False, True, False):
            hand["trigger"] = down
            request("pose", sample)
            time.sleep(.14)

    def legends(upper, locked):
        nodes = keys()
        letters = "abcdefghijklmnopqrstuvwxyz"
        return (all(nodes.get("key-" + c, {}).get("keyboard_legend") ==
                    (c.upper() if upper else c) for c in letters) and
                nodes["key-caps"]["keyboard_active"] == locked)

    wait_for("lowercase legends", lambda: legends(False, False))
    tap("key-caps")
    wait_for("locked uppercase legends", lambda: legends(True, True))
    tap("key-shift")
    wait_for("Shift with Caps", lambda: legends(False, True))
    tap("key-a")
    wait_for("one-shot Shift released", lambda: legends(True, True))
    tap("key-caps")
    wait_for("Caps released", lambda: legends(False, False))
    # Capture helper renames both files inside the private replay filesystem.
    # Move only complete captures across mount points.
    import shutil
    import tempfile
    with tempfile.TemporaryDirectory(dir=rd) as temp:
        staging = Path(temp)
        for preset in ("qingkong", "xingye"):
            shell(rd, "SetAetherPreset", preset)
            time.sleep(4)
            capture_panel(rd, staging, preset)
            for path in staging.iterdir():
                shutil.move(str(path), args.output / path.name)
    print("26 keyboard legends, Caps indicator, one-shot Shift and two stereo readbacks passed")


if __name__ == "__main__":
    main()
