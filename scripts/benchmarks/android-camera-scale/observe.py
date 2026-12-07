#!/usr/bin/env python3
"""Measure one camera or generated-pattern case with the separate trial APK installed."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time
from uuid import uuid4

PACKAGE = "com.blent.scaletrial"


def adb(serial, *args):
    return subprocess.run(["adb", "-s", serial, *args], check=True, capture_output=True).stdout


def active(serial):
    return b"ServiceRecord{" in adb(serial, "shell", "dumpsys", "activity", "services", PACKAGE)


def receive(serial, case):
    while True:
        running = active(serial)
        # The shell protocol reports cat's exit status when publication is pending.
        result = subprocess.run(["adb", "-s", serial, "shell", "-T", "run-as", PACKAGE,
                                 "cat", "files/result.json"], capture_output=True)
        if result.returncode == 0:
            report = json.loads(result.stdout)
            if report.get("case") == case:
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
    parser.add_argument("--delay", type=int, help="Camera render delay in milliseconds (default: 0)")
    parser.add_argument("--seconds", type=int, help="Camera trial duration in seconds (default: 10)")
    args = parser.parse_args()
    if args.pattern and (args.delay is not None or args.seconds is not None):
        parser.error("--delay and --seconds are camera timing options. Use them only for camera trials.")
    if args.pattern and not args.scaled:
        # T1951: the generated pattern always renders through CameraScale.
        parser.error("--pattern renders through the scaler. Add --scaled so the result labels that path.")
    return args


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


def admit(serial):
    if active(serial):
        raise RuntimeError("An existing trial is running")
    clients = adb(serial, "shell", "dumpsys", "media.camera").partition(b"Active Camera Clients:")[2]
    if not clients.lstrip().startswith(b"[]"):
        raise RuntimeError("Camera is busy or idle state unavailable")


def recording(serial, case, report):
    """Retrieve, verify and remove the clip bound to this case (T1950)."""
    name = f"pattern-{case}.h264"
    digest = report.get("recording_sha256", "")
    path = "files/" + name
    try:
        data = adb(serial, "exec-out", "run-as", PACKAGE, "cat", path)
    finally:
        adb(serial, "shell", "run-as", PACKAGE, "rm", "-f", path)
    valid = report.get("recording") == name and re.fullmatch("[0-9a-f]{64}", digest)
    if not valid or hashlib.sha256(data).hexdigest() != digest:
        raise RuntimeError("Pattern recording is not bound to this case")
    return data


def run_case(args, case):
    adb(args.serial, "shell", "am", "start-foreground-service", "-n", PACKAGE + "/.ScaleTrial",
        "--es", "case", case, "--es", "camera", args.camera, "--es", "input", args.input,
        "--es", "output", args.output, "--ez", "scale", str(args.scaled).lower(),
        "--ez", "pattern", str(args.pattern).lower(), *timing_extras(args))
    report = receive(args.serial, case)
    while active(args.serial):
        time.sleep(0.25)
    return report


def main():
    args = parse_options()
    paths = reserve(outputs(args))
    try:
        admit(args.serial)
        case = str(uuid4())
        report = run_case(args, case)
    except BaseException:
        release(paths)
        raise
    args.result.write_text(json.dumps(report) + "\n")
    try:
        if "error" in report:
            raise RuntimeError(report["error"])
        if args.pattern:
            paths[1].write_bytes(recording(args.serial, case, report))
    except BaseException:
        release(paths[1:])
        raise


if __name__ == "__main__":
    main()
