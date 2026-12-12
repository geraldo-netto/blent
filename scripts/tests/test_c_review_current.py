"""T1723: measure the working inputs and retain each native measurement."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "benchmarks"))
import profile_usb_pipeline as pipeline

review = pipeline.module("c-review-performance")


class CurrentSources(unittest.TestCase):
    def test_t1723_build_uses_working_source_without_git_history(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "checkout"
            for name in ("host/evdi/conversion.c", "scripts/benchmarks/c-review-conversion.c",
                         "scripts/benchmarks/checked_arguments.h"):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("working content of " + name)
            with patch.object(review, "ROOT", root):
                snapshot = review.snapshot(Path(temp) / "output")
                self.assertEqual((snapshot / "host/evdi/conversion.c").read_bytes(),
                                 (root / "host/evdi/conversion.c").read_bytes())

    def test_t1723_current_pixel_oracle_and_obsolete_prototype_rejection(self):
        with tempfile.TemporaryDirectory() as temp:
            binary = Path(temp) / "conversion"
            subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-pthread",
                            str(review.ROOT / "scripts/benchmarks/c-review-conversion.c"),
                            "-o", str(binary)], check=True)
            for scale, variant in [(1, 0), (2, 1)]:
                run = subprocess.run([binary, str(scale), "1", "1", str(variant)],
                                     capture_output=True, text=True, check=True)
                self.assertEqual(json.loads(run.stdout.splitlines()[0])["samples"], 96)
            old = subprocess.run([binary, "1", "2", "4", "2"], capture_output=True)
            self.assertEqual(old.returncode, 2)
