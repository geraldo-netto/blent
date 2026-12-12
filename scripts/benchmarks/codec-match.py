#!/usr/bin/env python3
"""T400: refine quantizers against three objective H.264 quality floors."""
import codec_artifacts
import codec_host as HOST
import argparse
import json
import math
from pathlib import Path


def acceptable(row, reference, tolerance):
    # A zero-MSE/null-PSNR result is lossless, not a missing observation.
    for key, threshold in reference['psnr_db'].items():
        measured = row['psnr_db'][key]
        if measured is not None and (threshold is None or measured < threshold - tolerance):
            return False
    return True


def measure(args, meta, scene, encoder, quantizer):
    name = f'{scene["scene"]}-{encoder}-q{quantizer}'
    original = args.sweep / name / 'result.json'
    result = original if original.exists() else args.output / name / 'result.json'
    if not result.exists():
        HOST.trial(args, meta, scene, encoder, quantizer)
    row = json.loads(result.read_text())
    if row['returncode'] != 0:
        raise RuntimeError(f'encoder failed: {result}')
    codec_artifacts.identity(row, scene['scene'], encoder, quantizer)
    codec_artifacts.measurement(row, result, args.corpus, meta, scene)
    return row, str(result)


def select(args, meta, scene, encoder, reference):
    low, high = 0, 51 if encoder in HOST.ENCODERS[:4] else 63
    observations = {}
    while low <= high:
        quantizer = (low + high) // 2
        row, path = measure(args, meta, scene, encoder, quantizer)
        passed = acceptable(row, reference, args.tolerance)
        observations[quantizer] = dict(path=path, passed=passed, result=row)
        if passed:
            low = quantizer + 1
        else:
            high = quantizer - 1
    passing = [q for q, item in observations.items() if item['passed']]
    chosen = max(passing) if passing else None
    return dict(scene=scene['scene'], encoder=encoder, selected_quantizer=chosen,
                selection=observations.get(chosen), observations=observations)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path, required=True)
    parser.add_argument('--sweep', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--tolerance', type=float, default=0.5)
    parser.add_argument('--vaapi-device', default='/dev/dri/renderD128')
    args = parser.parse_args()
    if not math.isfinite(args.tolerance) or args.tolerance < 0:
        parser.error('--tolerance must be finite and nonnegative')
    args.output.mkdir()
    meta = json.loads((args.corpus / 'metadata.json').read_text())
    result = dict(tolerance_db=args.tolerance, baseline='h264_vaapi q18',
                  method='Binary refinement; highest tested passing quantizer. Assumes approximate monotonicity, '
                         'not a proof of globally optimal quantizer or perceptual equivalence.', selections=[])
    for scene in meta['scenes']:
        reference, _ = measure(args, meta, scene, 'h264_vaapi', 18)
        for encoder in HOST.ENCODERS:
            selected = select(args, meta, scene, encoder, reference)
            result['selections'].append(selected)
            (args.output / 'selection.json').write_text(json.dumps(result, indent=2) + '\n')
            print('SELECTED', scene['scene'], encoder, selected['selected_quantizer'], flush=True)


if __name__ == '__main__':
    main()
