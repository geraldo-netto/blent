#!/usr/bin/env python3
"""Measure one camera or generated-pattern case with the separate trial APK installed."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import time
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from android_device import Device

PACKAGE = "com.blent.scaletrial"


def active(device):
    return b"ServiceRecord{" in device.capture("shell", "dumpsys", "activity", "services", PACKAGE, text=False)


def receive(device, case):
    while True:
        running = active(device)
        # The shell protocol reports cat's exit status when publication is pending.
        report = device.read_json(PACKAGE, "files/result.json", transport=("shell", "-T"))
        if report is not None and report.get("case") == case:
            return report
        if not running:
            raise RuntimeError("Trial service retired without publishing its result")
        time.sleep(0.25)


def parse_options():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["serial", "camera", "input", "output"]:
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--scaled", action="store_true")
    parser.add_argument("--pattern", action="store_true")
    parser.add_argument("--burst", action="store_true", help="Direct 120 FPS Camera2 burst with a 60 FPS encoder cap")
    parser.add_argument("--delay", type=int, help="Camera render delay in milliseconds (default: 0)")
    parser.add_argument("--seconds", type=int, help="Camera trial duration in seconds (default: 10)")
    args = parser.parse_args()
    validate_options(parser, args)
    return args


def validate_options(parser, args):
    if args.burst and (args.pattern or args.scaled or args.input != args.output):
        parser.error("--burst requires direct camera input and matching sizes")
    validate_pattern(parser, args)


def validate_pattern(parser, args):
    if args.pattern and (args.delay is not None or args.seconds is not None):
        parser.error("--delay and --seconds are camera timing options. Use them only for camera trials.")
    if args.pattern and not args.scaled:
        # T1951: the generated pattern always renders through CameraScale.
        parser.error("--pattern renders through the scaler. Add --scaled so the result labels that path.")


def timing_extras(args):
    if args.pattern:
        return []
    delay = args.delay if args.delay is not None else 0
    seconds = args.seconds if args.seconds is not None else 10
    return ["--ei", "render_delay_ms", str(delay), "--ei", "seconds", str(seconds)]


def outputs(args):
    """Result and, for a pattern, its distinct sibling recording (T1949)."""
    paths = [args.result]
    if args.pattern:
        paths.append(args.result.with_suffix(".h264"))
        if paths[0] == paths[1]:
            raise ValueError("--result must not end in .h264 for a pattern run")
    return paths


def reserve(paths):
    """Exclusively create every output before ADB; never truncate existing evidence."""
    created = []
    try:
        for path in paths:
            path.open("xb").close()
            created.append(path)
    except BaseException:
        release(created)
        raise
    return created


def release(paths):
    for path in paths:
        path.unlink(missing_ok=True)


def admit(device):
    if active(device):
        raise RuntimeError("An existing trial is running")
    clients = device.capture("shell", "dumpsys", "media.camera", text=False).partition(b"Active Camera Clients:")[2]
    if not clients.lstrip().startswith(b"[]"):
        raise RuntimeError("Camera is busy or idle state unavailable")


def recording(device, case, report):
    """Retrieve, verify and remove the clip bound to this case (T1950)."""
    name = f"pattern-{case}.h264"
    digest = report.get("recording_sha256", "")
    path = "files/" + name
    try:
        data = device.capture("exec-out", "run-as", PACKAGE, "cat", path, text=False)
    finally:
        device.capture("shell", "run-as", PACKAGE, "rm", "-f", path)
    valid = report.get("recording") == name and re.fullmatch("[0-9a-f]{64}", digest)
    if not valid or hashlib.sha256(data).hexdigest() != digest:
        raise RuntimeError("Pattern recording is not bound to this case")
    return data


def run_case(device, args, case):
    device.capture("shell", "am", "start-foreground-service", "-n", PACKAGE + "/.ScaleTrial",
        "--es", "case", case, "--es", "camera", args.camera, "--es", "input", args.input,
        "--es", "output", args.output, "--ez", "scale", str(args.scaled).lower(),
        "--ez", "pattern", str(args.pattern).lower(), "--ez", "burst", str(args.burst).lower(),
        *timing_extras(args))
    report = receive(device, case)
    while active(device):
        time.sleep(0.25)
    return report


def main():
    args = parse_options()
    paths = reserve(outputs(args))
    device = Device(args.serial)
    try:
        admit(device)
        case = str(uuid4())
        report = run_case(device, args, case)
    except BaseException:
        release(paths)
        raise
    args.result.write_text(json.dumps(report) + "\n")
    try:
        if "error" in report:
            raise RuntimeError(report["error"])
        if args.pattern:
            paths[1].write_bytes(recording(device, case, report))
    except BaseException:
        release(paths[1:])
        raise


if __name__ == "__main__":
    main()
