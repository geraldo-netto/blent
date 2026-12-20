"""Source identity and result collection for the camera chunk workload."""
import hashlib
from pathlib import Path
import re
from android_device import PROFILE_PACKAGE

ROOT = Path(__file__).resolve().parents[2]


def body(text, signature):
    start = text.index('{', text.index(signature)) + 1
    end = text.index('\n    }', start)
    return re.sub(r'\s+', '', re.sub(r'//[^\n]*', '', text[start:end]))


def verify_source():
    production = ROOT / 'android/app/src/main/java/com/blent/CameraWire.kt'
    benchmark = ROOT / 'scripts/benchmarks/android-allocations/CameraChunkProfileActivity.kt'
    # T2783: verify both delegated stages as well as their call site.
    for signature in ('fun packet(', 'fun packetView(', 'fun writePacket('):
        expected = body(production.read_text(), signature).replace('+8192', '+chunk')
        if signature == 'fun packet(':
            expected = expected.replace('byteArrayOf())', 'byteArrayOf(),chunk)')
        assert expected == body(benchmark.read_text(), signature), 'packet algorithm drift'
    return {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in (production, benchmark)}


def wait_result(device):
    data = device.wait_json(PROFILE_PACKAGE, 'files/camera-chunks.json', seconds=180, interval=1,
                            message='chunk sweep exceeded three minutes')
    assert 'error' not in data, data
    return data
