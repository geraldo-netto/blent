#!/usr/bin/env python3
"""Run separate baseline/candidate decoder APKs; never replace the Blent APK."""
import argparse
from pathlib import Path
from decoder_device import INPUT_VARIANTS, VARIANTS, run


def main():
    import probe_install
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--motion', type=Path, required=True)
    parser.add_argument('--static', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--seconds', type=int, default=30)
    parser.add_argument('--warmup', type=int, default=5)
    parser.add_argument('--trials', type=int, default=3)
    parser.add_argument('--variant', action='append', choices=[f'{variant}/{profile}' for variant, profile in VARIANTS + INPUT_VARIANTS])
    parser.add_argument('--baseline-apk', type=Path)
    parser.add_argument('--candidate-apk', type=Path)
    args = parser.parse_args()
    if not 1 <= args.seconds <= 600 or not 0 <= args.warmup <= 60 or args.trials < 1:
        parser.error('invalid replay duration/trial count')
    args.variants = [tuple(item.split('/')) for item in args.variant] if args.variant else VARIANTS
    from contextlib import ExitStack
    with probe_install.interruptible(), ExitStack() as installs:
        for variant in sorted({variant for variant, _ in args.variants}):
            apk = getattr(args, variant + '_apk')
            if apk is None:
                parser.error(f'--{variant}-apk required for selected variants')
            installs.enter_context(probe_install.probe(args.serial, f'com.blent.decoderbench.{variant}', apk))
        run(args)


if __name__ == '__main__':
    main()
