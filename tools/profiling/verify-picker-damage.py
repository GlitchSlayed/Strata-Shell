"""Compare nested picker edits with full composition on a private Weston test seat."""
import csv
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time

from PIL import Image, ImageChops


def run(shell, client, dest, scale, full):
    dest.mkdir(parents=True)
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    config = dest / "config" / "strata-shell" / "settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps(dict(output_scale=scale, import_clocks=False, shortcuts={"overview": ["F8"]})))
    trace = dest / "frames.csv"
    log = dest / "shell.log"
    env = dict(os.environ, XDG_CONFIG_HOME=str(config.parents[1]), XDG_STATE_HOME=str(dest / "state"),
               STRATA_PROFILE_FRAMES=str(trace), STRATA_PROFILE_FULL_COMPOSITION=str(int(full)))
    with log.open("w") as stream:
        proc = subprocess.Popen([shell, "--fullscreen"], env=env, stdout=stream, stderr=stream)
    app = None
    try:
        for _ in range(200):
            line = next((s for s in log.read_text().splitlines() if s.startswith("Strata app environment: ")), None)
            if line:
                break
            time.sleep(.05)
        else:
            raise RuntimeError(log)
        exports = Path(line.split(": ", 1)[1]).read_text().splitlines()
        session = dict(shlex.split(s)[1].split("=", 1) for s in exports if s.startswith("export "))
        app = subprocess.Popen([client, "--floating"], env={**env, **session}, text=True,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        assert app.stdout.readline().startswith("paint ")
        time.sleep(1)
        for key in (66, 15):
            with (runtime / "input.pipe").open("wb", buffering=0) as seat:
                seat.write(bytes([key, 1, key, 0]))
            time.sleep(1)

        def submissions():
            with trace.open() as f:
                return [r for r in csv.DictReader(f) if r["submitted"] == "1"]

        images = []
        for name, title in [("long", "Quarterly report 1001"), ("short", "Edit"),
                            ("restore", "Quarterly report 1001"), ("client", None)]:
            before = len(submissions())
            app.stdin.write(("t" + title if title else "") + "\n")
            app.stdin.flush()
            assert app.stdout.readline().startswith("title updated" if title else "paint ")
            time.sleep(.55)
            rows = submissions()[before:]
            print(dest.name, name, [(r["view"], r["stage_pixels"]) for r in rows], flush=True)
            with tempfile.TemporaryDirectory(dir=runtime) as tmp:
                subprocess.run(["weston-screenshooter"], cwd=tmp, check=True, timeout=5, stdout=subprocess.DEVNULL)
                path, = Path(tmp).glob("wayland-screenshot*.png")
                image = Image.open(path).convert("RGB")
                image.save(dest / (name + ".png"))
                images.append(image)
            assert rows and all(r["view"] == "overview" for r in rows)
            assert all(float(r["output_scale"]) == scale for r in rows)
            area = image.width * image.height
            assert all((int(r["stage_pixels"]) == area if full else 0 < int(r["stage_pixels"]) < area)
                       for r in rows), rows
        caption = ImageChops.difference(images[0], images[1]).getbbox()
        assert not ImageChops.difference(images[0], images[2]).getbbox()
        preview = ImageChops.difference(images[2], images[3]).getbbox()
        assert caption and preview and preview[3] <= caption[1], (caption, preview)
        assert caption[0] < images[0].width // 2 < caption[2], caption
        assert "Nested Vulkan presentation on " in log.read_text()
        assert "Validation Error" not in log.read_text()
        return images
    finally:
        for child in (app, proc):
            if child:
                child.terminate()
                child.wait(timeout=5)


if __name__ == "__main__":
    shell, client, output, scale = sys.argv[1:]
    # Keep the panel clock identical across the two full-output comparisons.
    if time.localtime().tm_sec >= 40:
        time.sleep(61 - time.localtime().tm_sec)
    runs = [run(shell, client, Path(output).resolve() / name, float(scale), full)
            for name, full in [("partial", False), ("full", True)]]
    for a, b in zip(*runs):
        assert a.size == b.size
        assert not ImageChops.difference(a, b).getbbox()
