"""T1722: finite native evidence and ownership of the private X server."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import gpu_check


class GpuExerciseTest(unittest.TestCase):
    def exercise(self, directory, name, program):
        def compile_fixture(_compiler, args, _profile, _root):
            executable = Path(args[args.index("-o") + 1])
            executable.write_text("#!/bin/sh\n" + program)
            executable.chmod(0o700)
            return 0

        with patch.object(gpu_check, "compile_with_profile", compile_fixture):
            gpu_check.exercise(directory, "cc", name, [], [], 0)

    def test_t1722_stall_overrides_success_exit(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            with self.assertRaisesRegex(ValueError, "missing fence"):
                self.exercise(directory, "options", "echo BLENT_STALLED missing fence >&2\n")
            self.assertIn("missing fence", (directory / "options.log").read_text())

    def test_t1722_early_success_is_incomplete(self):
        with tempfile.TemporaryDirectory() as temp:
            with self.assertRaisesRegex(ValueError, "incomplete"):
                self.exercise(Path(temp), "options", "echo BLENT_PROGRESS 1 >&2\n")

    def test_t1722_native_private_server_settles_after_success(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            script = ("set -eu\nxdpyinfo >/dev/null\n"
                      "echo \"$DISPLAY\" > " + str(directory / "display") + "\n"
                      "echo BLENT_PROGRESS 3 >&2\n")
            self.exercise(directory, "native", script)
            number = (directory / "display").read_text().strip().removeprefix(":")
            self.assertFalse(os.path.exists("/tmp/.X11-unix/X" + number))
            result = json.loads((directory / "native.json").read_text())
            self.assertEqual(result["progress"]["completed"], 3)

    def test_t1722_cancel_reaps_original_server_and_removes_cookie(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            def interrupt(_command, _cwd, environment, _log, _interval):
                nonlocal authority, display
                authority = Path(environment["XAUTHORITY"])
                display = Path("/tmp/.X11-unix/X" + environment["DISPLAY"][1:])
                self.assertTrue(authority.is_file() and display.is_socket())
                raise KeyboardInterrupt()

            authority = display = None
            with patch.object(gpu_check, "supervise", side_effect=interrupt):
                with self.assertRaises(KeyboardInterrupt):
                    self.exercise(directory, "lifecycle", "exit 0")
            self.assertFalse(authority.exists())
            self.assertFalse(display.exists())
            self.assertEqual(json.loads((directory/"lifecycle.json").read_text())["status"], "cancelled")
