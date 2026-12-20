"""T1611: the production EVDI recipe preserves strict flags and all modules."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[2]
MODULES = {
    'evdi_helper.c', 'device.c', 'edid.c', 'options.c', 'conversion.c', 'frame_exchange.c', 'fifo_writer.c',
    'capture.c', 'capture_cadence.c', 'capture_activity.c', 'capture_control.c', 'cursor_overlay.c',
    'capture_stats.c',
    'raw_ring.c', 'writer.c', 'idle_control.c',
}


def copy_helper(root):
    (root / 'host').mkdir(exist_ok=True, parents=True)
    shutil.copy(REPO / 'host/native.mk', root / 'host')
    shutil.copytree(REPO / 'host/evdi', root / 'host/evdi',
                    ignore=shutil.ignore_patterns('.native', 'evdi_helper', '*.gc*'))


def copy_accessory(root):
    source = REPO / 'host/accessory'
    shutil.copytree(source, root / 'host/accessory', ignore=shutil.ignore_patterns('.native', 'blent-usb-io', '*.gc*'))


# Test toolchain convention shared by portable and Arch build recorders.
EMIT_OUTPUT = """while [ "$1" != -o ]; do shift; done
printf 'fixture' > "$2"
chmod +x "$2"
"""


def compiler_spy(root):
    compiler = root / 'compiler'
    compiler.write_text(r"""#!/usr/bin/python3
import json, os, sys
from pathlib import Path
if 'T1611_ARGS' in os.environ:
    with open(os.environ['T1611_ARGS'], 'a') as out:
        print(json.dumps(sys.argv[1:]), file=out)
output = Path(sys.argv[sys.argv.index('-o') + 1])
output.write_text('fixture')
output.chmod(0o700)
""")
    compiler.chmod(0o700)
    return compiler


class EvdiBuildTest(unittest.TestCase):
    def test_t1611_local_build_uses_strict_shared_recipe(self):
        with tempfile.TemporaryDirectory(prefix='blent-t1611-') as directory:
            root = Path(directory)
            shutil.copy(REPO / 'Makefile', root / 'Makefile')
            copy_helper(root)
            (root/'packaging').mkdir()
            shutil.copy(REPO/'packaging/linux-payload.conf', root/'packaging')
            compiler = compiler_spy(root)
            env = dict(os.environ, T1611_ARGS=str(root / 'arguments'))
            result = subprocess.run(['make', 'build-helper', f'CC={compiler}'],
                                    cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = [json.loads(line) for line in (root / 'arguments').read_text().splitlines()]
            args = calls[-1]
            sources = []
            for compile_args in (call for call in calls if '-c' in call):
                for flag in ['-std=c11', '-Wall', '-Wextra', '-Werror', '-O3']:
                    self.assertIn(flag, compile_args, f'T1611: missing required compiler flag {flag}')
                snapshot = Path(compile_args[compile_args.index('-c') + 1])
                sources.append(snapshot.name.removesuffix('.o.i') + '.c')
            linked = [Path(arg).with_suffix('.c').name for arg in args if arg.endswith('.o')]
            inputs = [call[call.index('-E') + 1] for call in calls if '-E' in call]
            self.assertCountEqual(inputs, sources)
            self.assertCountEqual(linked, sources)
            self.assertEqual(set(sources), MODULES)
            self.assertEqual(len(sources), len(MODULES))
            self.assertIn('-levdi', args)
            self.assertIn('-lpthread', args)
            self.assertIn('-Wl,-rpath,$ORIGIN', args)

    def test_t1611_shared_recipe_preserves_literal_output_and_library_paths(self):
        with tempfile.TemporaryDirectory(prefix='blent-t1611-paths-') as directory:
            root = Path(directory)
            copy_helper(root)
            compiler = compiler_spy(root)
            output = root / "output 'space' $(touch INJECTED)`touch INJECTED`/helper"
            library = root / "library 'space' $(touch INJECTED)`touch INJECTED`"
            env = dict(os.environ, T1611_ARGS=str(root / 'arguments'),
                       OUTPUT=str(output), EVDI_LIBRARY_DIR=str(library))
            result = subprocess.run(['make', '-C', 'host/evdi', f'CC={compiler}'],
                                    cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            args = json.loads((root / 'arguments').read_text().splitlines()[-1])
            self.assertEqual(Path(args[args.index('-o') + 1]).parent.parent, output.parent)
            self.assertEqual(output.read_text(), 'fixture')
            self.assertIn('-L' + str(library), args)
            self.assertTrue(output.parent.is_dir())
            self.assertEqual(list(root.rglob('INJECTED')), [])
