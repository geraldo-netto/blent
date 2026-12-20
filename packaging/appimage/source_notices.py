"""Generate offline notices for the Linux source installer (T2771)."""
import json
from pathlib import Path
import re
import sys

from crate_notices import copy_notice
from crate_supplements import prepared_source
from elf import run
from rust_graph import release_packages
from sources import crate_records
from tools import digest
from notice_page import write_page


def crate_entry(selection, folder):
    package = selection['package']
    key = f"{package['name']}-{package['version']}"
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.+-]*', key):
        raise ValueError('invalid crate output name')
    with prepared_source(package) as (source, provenance):
        records = crate_records(package, source, folder / key, provenance)
    return dict(name=package['name'], version=package['version'], license=package['license'],
                source=package['source'], notices=records, build_manifests=selection['build_manifests'])


def collect(repo, staged, folder):
    folder.mkdir()
    files = {path.name: digest(path) for path in sorted(staged.iterdir())}
    project = {name: copy_notice(repo / name, folder / name)
               for name in ('LICENSE', 'COPYRIGHT.md', 'THIRD_PARTY_LICENSES.md')}
    crates = [crate_entry(item, folder) for item in release_packages(repo, run, audio='blent-audio' in files)]
    manifest = dict(kind='source', files=files, project=project, rust=crates,
                    dependencies='Rust normal and build graph. External commands and system libraries '
                                 'are host dependencies, excluded from shipped files.')
    (folder / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    write_page(folder, 'Source install · system dependencies excluded')
    (folder / '.blent-source').touch()


if __name__ == '__main__':
    collect(Path(__file__).resolve().parents[2], Path(sys.argv[1]), Path(sys.argv[2]))
