#!/usr/bin/env python3
"""T607 byte-exact H264 replay receiver; run under strace for isolated counts."""
import argparse
import hashlib
import json
from pathlib import Path
import resource
import socket
from camera_socket import fixture, receive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    packets = fixture(args.fixture)
    rows = []
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen(1)
        listener.settimeout(60)
        (args.output / 'port').write_text(str(listener.getsockname()[1]))
        for _ in range(40):
            connection, _ = listener.accept()
            connection.settimeout(20)
            rows.append(receive(connection, packets))
    result = dict(rows=rows, max_rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
                  fixture_sha256=hashlib.sha256(args.fixture.read_bytes()).hexdigest())
    (args.output / 'host.json').write_text(json.dumps(result, indent=2) + '\n')


if __name__ == '__main__':
    main()
