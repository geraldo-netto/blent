"""Own one authenticated Xvfb for a coverage case through native shutdown."""
from contextlib import contextmanager
import os
from pathlib import Path
import struct
import subprocess
import tempfile


def authority(directory):
    # Xauthority wire format: FamilyWild, any address and display number.
    path = Path(directory) / 'authority'
    fields = (b'', b'', b'MIT-MAGIC-COOKIE-1', os.urandom(16))
    path.write_bytes(b'\xff\xff' + b''.join(struct.pack('>H', len(field)) + field for field in fields))
    return path


@contextmanager
def private_display(output):
    with tempfile.TemporaryDirectory(dir=output) as directory:
        auth = authority(directory)
        reader, writer = os.pipe()
        with os.fdopen(reader, 'rb') as ready, os.fdopen(writer, 'wb') as notify:
            command = ['Xvfb', '-displayfd', str(writer), '-auth', str(auth), '-nolisten', 'tcp',
                       '-screen', '0', '128x128x24', '-noreset']
            with subprocess.Popen(command, pass_fds=(writer,), start_new_session=True) as server:
                try:
                    notify.close()
                    number = ready.readline(16).strip()
                    if not number.isdigit():
                        raise ValueError('Xvfb failed to allocate a private display')
                    yield dict(os.environ, DISPLAY=':' + number.decode('ascii'), XAUTHORITY=str(auth))
                finally:
                    server.terminate()
