#!/usr/bin/env python3
"""T400: refine quantizers against three objective H.264 quality floors."""
import codec_artifacts
import codec_host as HOST
import argparse
import json
import math
from pathlib import Path


def quality_metrics(row):
    metrics = row.get('psnr_db')
    if not isinstance(metrics, dict) or set(metrics) != {'all', 'luma', 'text_crop'}:
        raise ValueError('missing or unexpected PSNR channels')
    for key, value in metrics.items():
        if value is None:
            mse = row.get('mse', {}).get(key)
            if type(mse) not in (int, float) or mse != 0:
                raise ValueError(f'lossless {key} requires measured zero MSE')
        elif type(value) not in (int, float) or not math.isfinite(value):
            raise ValueError(f'invalid {key} PSNR')
    return metrics


def acceptable(row, reference, tolerance):
    scores = quality_metrics(row)
    for key, threshold in quality_metrics(reference).items():
        measured = scores[key]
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
    result['completed'] = False
    for scene in meta['scenes']:
        reference, _ = measure(args, meta, scene, 'h264_vaapi', 18)
        for encoder in HOST.ENCODERS:
            selected = select(args, meta, scene, encoder, reference)
            result['selections'].append(selected)
            with codec_artifacts.fixture_output(args.output / 'selection.progress.json', exclusive=False) as progress:
                progress.write(json.dumps(result).encode())
            quantizer = selected['selected_quantizer']
            if quantizer is None:
                print('NO QUALITY MATCH', scene['scene'], encoder, '(no tested quantizer met the quality floor)', flush=True)
            else:
                print('SELECTED', scene['scene'], encoder, quantizer, flush=True)

    result['completed'] = True
    with codec_artifacts.fixture_output(args.output / 'selection.json', exclusive=True) as output:
        output.write((json.dumps(result, indent=2) + '\n').encode())
    (args.output / 'selection.progress.json').unlink(missing_ok=True)


if __name__ == '__main__':
    main()
