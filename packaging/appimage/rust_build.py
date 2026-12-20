"""One locked Cargo selection for native Linux builds and their notices."""
from pathlib import Path
import subprocess
import sys

TARGET = 'x86_64-unknown-linux-gnu'
ROOTS = {'blent': 'host/Cargo.toml', 'blent-gui': 'gui/Cargo.toml',
         'blent-audio': 'host/audio/Cargo.toml'}
FEATURES = ['--features', 'blent/accessory-transport']


def build_options():
    packages = [arg for name in ROOTS for arg in ('-p', name)]
    return [*packages, *FEATURES]


def build_release(repo, cargo='cargo'):
    subprocess.run([cargo, 'build', '--release', '--locked', *build_options()],
                   cwd=repo, check=True, close_fds=False)


if __name__ == '__main__':
    build_release(Path(__file__).resolve().parents[2], *sys.argv[1:])
