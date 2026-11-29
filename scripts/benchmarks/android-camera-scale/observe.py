#!/usr/bin/env python3
"""Measure one camera or generated-pattern case with the separate trial APK installed."""
import argparse
import json
from pathlib import Path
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
        result = subprocess.run(["adb", "-s", serial, "exec-out", "run-as", PACKAGE,
                                 "cat", "files/result.json"], capture_output=True)
        if result.returncode == 0:
            report = json.loads(result.stdout)
            if report.get("case") == case:
                return report
        if not active(serial):
            raise RuntimeError("Trial service retired without publishing its result")
        time.sleep(0.25)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["serial", "camera", "input", "output"]:
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--scaled", action="store_true")
    parser.add_argument("--pattern", action="store_true")
    parser.add_argument("--delay", type=int, default=0)
    parser.add_argument("--seconds", type=int, default=10)
    args = parser.parse_args()
    if args.result.exists():
        raise FileExistsError(args.result)
    if active(args.serial):
        raise RuntimeError("An existing trial is running")
    clients = adb(args.serial, "shell", "dumpsys", "media.camera").partition(b"Active Camera Clients:")[2]
    if not clients.lstrip().startswith(b"[]"):
        raise RuntimeError("Camera is busy or idle state unavailable")
    case = str(uuid4())
    adb(args.serial, "shell", "am", "start-foreground-service", "-n", PACKAGE + "/.ScaleTrial",
        "--es", "case", case, "--es", "camera", args.camera, "--es", "input", args.input,
        "--es", "output", args.output, "--ez", "scale", str(args.scaled).lower(),
        "--ez", "pattern", str(args.pattern).lower(), "--ei", "render_delay_ms", str(args.delay),
        "--ei", "seconds", str(args.seconds))
    report = receive(args.serial, case)
    while active(args.serial):
        time.sleep(0.25)
    args.result.write_text(json.dumps(report) + "\n")
    if "error" in report:
        raise RuntimeError(report["error"])
    if args.pattern:
        args.result.with_suffix(".h264").write_bytes(adb(args.serial, "exec-out", "run-as",
                                                         PACKAGE, "cat", "files/pattern.h264"))


if __name__ == "__main__":
    main()
