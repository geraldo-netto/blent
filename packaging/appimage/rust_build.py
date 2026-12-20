"""One locked Cargo selection for native Linux builds and their notices."""
import argparse
from pathlib import Path
import subprocess

TARGET = 'x86_64-unknown-linux-gnu'
ROOTS = {'blent': 'host/Cargo.toml', 'blent-gui': 'gui/Cargo.toml',
         'blent-audio': 'host/audio/Cargo.toml'}
FEATURES = ['--features', 'blent/accessory-transport']


def release_roots(audio):
    return {name: path for name, path in ROOTS.items() if audio or name != 'blent-audio'}


def build_options(audio=False):
    packages = [arg for name in release_roots(audio) for arg in ('-p', name)]
    return [*packages, *FEATURES]


def build_release(repo, cargo='cargo', *, audio=False):
    subprocess.run([cargo, 'build', '--release', '--locked', *build_options(audio)],
                   cwd=repo, check=True, close_fds=False)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('cargo', nargs='?', default='cargo')
    parser.add_argument('--audio', action='store_true')
    args = parser.parse_args()
    build_release(Path(__file__).resolve().parents[2], args.cargo, audio=args.audio)
