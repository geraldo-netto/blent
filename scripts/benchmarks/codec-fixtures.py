#!/usr/bin/env python3
"""T400: export a completed codec search when every selected encoder and scene has a quality match."""
import codec_artifacts as ARTIFACTS
import argparse
import json
from pathlib import Path
from codec_fixtures import (
    MIMES,
    annex_frames,
    config_for,
    elementary,
    ivf_frames,
    write_fixture,
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--selection', type=Path, required=True)
    parser.add_argument('--corpus', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    selections = ARTIFACTS.completed_selections(json.loads(args.selection.read_text()))
    if not selections:
        raise ValueError('No eligible quality matches in codec selection')
    for selected in selections:
        ARTIFACTS.require_quality_match(selected)
    meta = json.loads((args.corpus / 'metadata.json').read_text())
    args.output.mkdir()
    results = []
    for selected in selections:
        row, source, _ = ARTIFACTS.selection(selected, args.corpus, meta)
        codec = row['stream']['codec_name']
        base = args.output / f'{row["scene"]}-{row["encoder"]}'
        raw = base.with_suffix('.' + (codec if codec in ['h264', 'hevc'] else 'ivf'))
        command = elementary(source, codec, raw)
        ARTIFACTS.verify_file(source, row['sha256'], row['encoded_bytes'])
        frames = annex_frames(raw) if codec in ['h264', 'hevc'] else ivf_frames(raw)
        fixture = base.with_suffix('.bin')
        config = config_for(frames[0], codec)
        write_fixture(fixture, MIMES[codec], meta, config, frames)
        results.append(dict(scene=row['scene'], encoder=row['encoder'], codec=codec, mime=MIMES[codec],
            fixture=fixture.name, fixture_sha256=ARTIFACTS.digest(fixture),
            source_sha256=ARTIFACTS.digest(source), command=command,
            quality=row['quality'], config_bytes=len(config), frames=len(frames), wire_payload_bytes=sum(map(len, frames))))
    (args.output / 'metadata.json').write_text(json.dumps(dict(corpus=meta, fixtures=results), indent=2) + '\n')


if __name__ == '__main__':
    main()
