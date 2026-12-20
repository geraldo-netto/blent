"""T2807. Same consent, single USB device and reader requirements as camera_live."""
import sys
import time
import uuid

from camera_live import Trial, reserved, result, segment, start


def reject(camera):
    case = str(uuid.uuid4())
    start(case, camera, '641x361', 2, 15)
    row = result(case)
    if 'Camera input size unavailable' not in row.get('error', ''):
        raise ValueError('unsupported selection was not rejected by the camera size check')


def main(path, camera):
    with reserved(path) as pair:
        previous = None
        for size, rate in [('1280x720', 30), ('640x360', 15), ('1280x720', 30)]:
            if previous and rate == 30:
                reject(camera)
            trial = Trial(pair, None)
            begin = time.monotonic_ns()
            row = segment(trial, camera, size, 5, rate)
            pts = row['pts_us']
            if (row['coded_width'], row['coded_height']) != tuple(map(int, size.split('x'))):
                raise ValueError('encoder changed geometry')
            print('requested', rate, 'actual', (len(pts)-1)*1e6/(pts[-1]-pts[0]),
                  'first read ms', (trial.reads[0]-begin)/1e6)
            if previous:
                last, end = previous
                print('read gap ms', (trial.reads[0]-last)/1e6, 'PTS gap ms', (pts[0]-end)/1000)
            previous = trial.reads[-1], pts[-1]


if __name__ == '__main__':
    main(*sys.argv[1:])
