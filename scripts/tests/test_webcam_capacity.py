"""T2747. Only the two fixed endpoints can be added, never removed."""
from pathlib import Path
import tempfile
import unittest

from shell_fixture import run

SCRIPT = (Path(__file__).resolve().parents[1] / 'provision-webcams.sh').read_text()
MOCK = r'''
video_root=$1
v4l2loopback-ctl() {
    echo "$*" >> "$video_root/requests"
    [ "$5" != "$fail" ] || return 1
    mkdir "$video_root/video$index"
    echo "$5" > "$video_root/video$index/name"
    index=$((index+1))
}
udevadm() {
    echo "$*" >> "$video_root/waits"
    [ -f "$video_root/video31/name" ] && [ -f "$video_root/video32/name" ] || return 2
    [ "$fail" != timeout ]
}
index=$2
fail=$3
webcam_capacity 9<"$video_root"
'''


class WebcamCapacity(unittest.TestCase):
    def test_t2747_no_external_arguments(self):
        for arg in ['1', '', '--help', '/tmp', 'Blent Front']:
            self.assertEqual(run(SCRIPT, [arg]).returncode, 2)

    def test_t2747_partial_failure_reuses_front_and_preserves_unrelated(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'video20').mkdir()
            label = root/'video20/name'
            label.write_text('Other')
            source = SCRIPT.split('[ "$#"')[0] + MOCK
            self.assertEqual(run(source, [root, 31, 'Blent Rear']).returncode, 1)
            for _ in range(2):
                run(source, [root, 32, ''], check=True)
            self.assertEqual(label.read_text(), 'Other')
            self.assertEqual((root/'requests').read_text().splitlines(),
                             ['add -x 1 -n Blent Front'] + ['add -x 1 -n Blent Rear'] * 2)

    def test_t2824_waits_for_both_endpoint_permissions_before_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'video20').mkdir()
            (root/'video20/name').write_text('Unrelated')
            source = SCRIPT.split('[ "$#"')[0] + MOCK
            self.assertEqual(run(source, [root, 31, 'timeout']).returncode, 1)
            run(source, [root, 33, ''], check=True)
            self.assertEqual((root/'waits').read_text().splitlines(),
                             ['wait --timeout=5 --initialized=yes /dev/video31 /dev/video32'] * 2)
            self.assertEqual((root/'requests').read_text().splitlines(),
                             ['add -x 1 -n Blent Front', 'add -x 1 -n Blent Rear'])
