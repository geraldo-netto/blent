#!/usr/bin/env python3
"""Decode the generated target and check ordered motion, both axes and coded dimensions."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import profile_process as owned


EXPECTED_FRAMES = 30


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


def pattern_problem(source, width, height):
    # Buffered stdout fills the same grayscale frame until it reaches EOF.
    frame = memoryview(bytearray(width * height))
    problem = None
    for index in range(EXPECTED_FRAMES):
        if source.readinto(frame) != len(frame):
            return "Expected 30 distinct encoded frames"
        if problem is None:
            try:
                check_frame(frame, width, height, index)
            except ValueError as error:
                problem = str(error)
    if source.readinto(frame):
        if source.read(1):
            raise ValueError("Decoder output exceeds the 31-frame limit")
        return "Expected 30 distinct encoded frames"
    return problem


def decode_pattern(video, width, height):
    command = ["ffmpeg", "-nostdin", "-v", "error", "-i", str(video), "-frames:v", str(EXPECTED_FRAMES + 1),
               "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"]
    child = owned.start(command, stdout=subprocess.PIPE)
    try:
        problem = pattern_problem(child.stdout, width, height)
        status = owned.wait(child)
        if status:
            raise subprocess.CalledProcessError(status, command)
        return problem
    finally:
        owned.close(child)


def verify(path):
    report = json.loads(path.read_text())
    width, height = map(int, report["output"].split("x"))
    if width <= 0 or height <= 0:
        raise ValueError("Wrong encoded geometry")
    video = path.with_suffix(".h264")
    with video.open('rb') as recording:
        if hashlib.file_digest(recording, 'sha256').hexdigest() != report["recording_sha256"]:
            raise ValueError("Recording does not match its case report")
    geometry(video, width, height)
    problem = decode_pattern(video, width, height)
    if report["pattern_frames"] != EXPECTED_FRAMES:
        raise ValueError("Expected 30 distinct encoded frames")
    if problem is not None:
        raise ValueError(problem)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", nargs="+", type=Path)
    for result in parser.parse_args().results:
        verify(result)
        print(result.name, "30/30")
