#!/usr/bin/env python3
"""Check every shipped ELF's glibc floor and the replaceable helper library."""
from pathlib import Path
import re
import subprocess
import sys

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'packaging/appimage'))
from linux_payload import Payload
import elf


def report_abi(binary, *, require_version):
    required = elf.verify_abi(binary, require_version=require_version)
    evidence = 'no glibc version requirements' if required is None else 'glibc ' + '.'.join(map(str, required))
    print(f'{binary.name}: {evidence}')


def verify_bundle(folder):
    payload = Payload(REPO / 'packaging/linux-payload.conf')
    for name in payload.programs:
        report_abi(folder / name, require_version=True)
    report_abi(folder / payload.library, require_version=False)
    if (folder / payload.soname).resolve() != folder / payload.library:
        raise ValueError('missing or incorrect bundled libevdi SONAME link')
    dynamic = subprocess.check_output(['readelf', '-d', str(folder / payload.helper)], text=True)
    if not re.search(r'\((?:RUNPATH|RPATH)\).*\[\$ORIGIN\]', dynamic):
        raise ValueError('helper must load replaceable libevdi beside itself')
    if not re.search(rf'\(NEEDED\).*\[{re.escape(payload.soname)}\]', dynamic):
        raise ValueError('helper does not link the bundled libevdi SONAME')


if __name__ == '__main__':
    verify_bundle(Path(sys.argv[1]).resolve())
