#!/usr/bin/env python3
"""Verify that a mode preview expires and publishes its rollback with both monitors unplugged."""
from contextlib import ExitStack
import csv
import importlib
import json
import os
from pathlib import Path
import re
import select
import subprocess

fixture = importlib.import_module("vkms-mode-disconnect")


def run():
    out = fixture.RESULTS / "mode"
    out.mkdir(parents=True)
    cables = [Path(f"/sys/kernel/config/vkms/dual/connectors/d{i}/status") for i in (1, 0)]
    with ExitStack() as stack:
        stack.enter_context(fixture.initial_mode("Virtual-2", 800, 600, 60))
        stack.enter_context(fixture.initial_mode("Virtual-1", 800, 600, 56))
        (out / "before").write_text(fixture.STATE.read_text())
        log = stack.enter_context((out / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/strata-shell", "--kms", fixture.CARD, "Virtual-2", "--extend",
                                  "Virtual-1", "--allow-software-rendering", "--shared-session-bus"],
                                 env=dict(os.environ, STRATA_PROFILE_FRAMES=str(out / "frames.csv")),
                                 stdout=log, stderr=log)
        preview = None
        try:
            display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                   (out / "shell.log").read_text(), re.M), "startup", 120)[1]
            env = dict(os.environ, WAYLAND_DISPLAY=display)
            def heads():
                observation = json.loads(subprocess.check_output(["/bin/native-arrangement"], env=env, timeout=30))
                status = Path(env["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json")
                for i, head in enumerate(observation):
                    path = Path(str(status) + (f".{i}" if i else ""))
                    head["disconnected"] = json.loads(path.read_text()).get("disconnected", [])
                with (out / "observations.jsonl").open("a") as log:
                    print(json.dumps([[h["pixels"], h["disconnected"]] for h in observation]), file=log)
                return observation
            def save(stage, observation):
                (out / (stage + ".json")).write_text(json.dumps(observation, indent=2))
                (out / (stage + ".drm")).write_text(fixture.STATE.read_text())
            def secondary_at(size, offline):
                obs = heads()
                if (all(bool(h.get("disconnected")) == offline for h in obs)
                        and obs[1]["pixels"] == size):
                    return obs
            def presented(filename):
                path = out / filename
                if not path.exists():
                    return False
                with path.open() as frames:
                    return any(r["submitted"] == "1" for r in csv.DictReader(line for line in frames if line.endswith("\n")))
            for filename in ("frames.csv", "frames.csv.1"):
                fixture.wait(lambda: presented(filename), "initial desktop presentation", 120)
            initial = heads()
            save("initial", initial)
            trial = next(m for m in initial[1]["modes"] if [m["width"], m["height"]] == [640, 480])
            error_log = stack.enter_context((out / "preview.log").open("w"))
            preview = subprocess.Popen(["/bin/native-arrangement", "preview", "Virtual-1",
                                        *map(str, (trial["width"], trial["height"], trial["refresh_mhz"]))],
                                       env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=error_log)
            assert select.select([preview.stdout], [], [], 45)[0] and preview.stdout.readline().startswith(b"Preview active"), (out / "preview.log").read_text()
            save("live-preview", heads())
            for cable in cables:
                cable.write_text("2")
            save("parked-preview", fixture.wait(lambda: secondary_at([640, 480], True), "offline preview"))
            # No confirmation, surface commits or settings writes while the worker's timeout runs.
            save("parked-expiry", fixture.wait(lambda: secondary_at([800, 600], True), "offline rollback", 60))
            preview.communicate(b"keep\n", timeout=20)
            err = (out / "preview.log").read_bytes()
            assert preview.returncode != 0 and b"expired" in err, err
            (out / "keep-error").write_bytes(err)
            # Change only the offline secondary. This exercises the ordinary
            # inotify/config-worker reply while the session timer is suspended.
            original_config = fixture.CONFIG.read_bytes()
            config = json.loads(original_config)
            config.setdefault("native_scales", {})['["Virtual-1"]'] = 150
            def config_change(raw, size):
                replacement = fixture.CONFIG.with_suffix(".tmp")
                replacement.write_bytes(raw)
                replacement.replace(fixture.CONFIG)
                def applied():
                    obs = secondary_at([800, 600], True)
                    return obs if obs and obs[1]["size"] == size else None
                return fixture.wait(applied, "offline fractional scale")
            save("parked-scale", config_change(json.dumps(config).encode(), [640, 480]))
            save("parked-scale-reset", config_change(original_config, [800, 600]))
            for cable in cables:
                cable.write_text("1")
            save("reconnected", fixture.wait(lambda: secondary_at([800, 600], False), "reconnect"))
        finally:
            if preview is not None and preview.poll() is None:
                preview.kill()
                preview.wait()
            for cable in cables:
                cable.write_text("1")
            shell.terminate()
            assert shell.wait(timeout=60) == 0
        (out / "restored").write_text(fixture.STATE.read_text())


if __name__ == "__main__":
    run()
