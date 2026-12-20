#!/usr/bin/env python3
"""T817: local stock FFmpeg camera decode/readback replay; no camera devices.
Usage: camera-decode.py OUTPUT [--frames 60] [--pairs 3]
Synthetic sources and evidence stay under OUTPUT. No downloads or installation.
"""
import argparse
import json
import profile_process as owned
from pathlib import Path
from camera_decode import modes_for, replay, source


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--frames', type=int, default=60)
    parser.add_argument('--pairs', type=int, default=3)
    parser.add_argument('--fps', type=int, choices=[30, 60], default=30)
    parser.add_argument('--only-720p', action='store_true')
    args = parser.parse_args()
    if not 4 <= args.frames <= 300 or not 1 <= args.pairs <= 9:
        parser.error('frames 4..300; pairs 1..9')
    return args


def main():
    args = options()
    args.output.mkdir(parents=True, exist_ok=False)
    rows = []
    for width,height in ([(1280,720)] if args.only_720p else [(1280,720),(1920,1080)]):
        packets = source(args.output,width,height,args.frames,args.fps)
        for rotation in [False,True]:
            modes = modes_for(rotation)
            for pair in range(args.pairs):
                for mode in modes if pair%2==0 else list(reversed(modes)):
                    row=replay(args.output,packets,width,height,mode,rotation,len(rows),args.fps)
                    row['pair']=pair
                    rows.append(row)
                    (args.output/'results.json').write_text(json.dumps(rows,indent=2)+'\n')
                    print(json.dumps({k:v for k,v in row.items() if k not in ['command','stderr']}),flush=True)
    (args.output/'environment.txt').write_text(owned.output(['ffmpeg','-version']).decode())


if __name__ == '__main__':
    main()
