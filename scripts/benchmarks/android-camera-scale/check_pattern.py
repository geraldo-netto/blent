#!/usr/bin/env python3
"""Decode the generated target and check ordered motion, both axes and coded dimensions."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess


def geometry(path, width, height):
    result = subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "stream=width,height",
                                      "-of", "json", str(path)])
    if json.loads(result)["streams"] != [{"width": width, "height": height}]:
        raise ValueError("Wrong encoded geometry")


def check_frame(frame, width, height, sequence):
    for quadrant, expected in enumerate([32, 92, 152, 212]):
        y = (1 + 2 * (quadrant // 2)) * height // 4
        x = (1 + 2 * (quadrant % 2)) * width // 4
        if abs(frame[y * width + x] - expected) > 6:
            raise ValueError(f"Wrong gray quadrant {quadrant} in frame {sequence}")
    line = frame[(height // 2) * width:(height // 2 + 1) * width]
    stripe = [x for x, value in enumerate(line) if value > 239]
    expected = width * (sequence + 1) / 32
    if not stripe or abs(stripe[0] - expected) > 3 or abs(len(stripe) - width / 32) > 4:
        raise ValueError(f"Wrong stripe position or width in frame {sequence}")


def verify(path):
    report = json.loads(path.read_text())
    width, height = map(int, report["output"].split("x"))
    video = path.with_suffix(".h264")
    if hashlib.sha256(video.read_bytes()).hexdigest() != report["recording_sha256"]:
        raise ValueError("Recording does not match its case report")
    geometry(video, width, height)
    raw = subprocess.check_output(["ffmpeg", "-v", "error", "-i", str(video), "-frames:v", "31",
                                   "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"])
    size = width * height
    if len(raw) != size * 30 or report["pattern_frames"] != 30:
        raise ValueError("Expected 30 distinct encoded frames")
    for index in range(30):
        check_frame(memoryview(raw)[index * size:(index + 1) * size], width, height, index)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", nargs="+", type=Path)
    for result in parser.parse_args().results:
        verify(result)
        print(result.name, "30/30")
