"""Private RandR/XInput peer for the native mapper. All names come from fake uinput."""
import os
from pathlib import Path
import signal
import socketserver
import struct
import sys
import time


def padded(data):
    return data + bytes(-len(data) % 4)


class Request(socketserver.StreamRequestHandler):
    def pack(self, layout, *values):
        return struct.pack(self.order + layout, *values)

    def handshake(self):
        header = self.rfile.read(12)
        self.order = '<' if header[0:1] == b'l' else '>'
        name, data = struct.unpack_from(self.order + 'HH', header, 6)
        self.rfile.read(len(padded(bytes(name))) + len(padded(bytes(data))))
        screen = self.pack('IIIIIHHHHHHIBBBB', 1, 0, 0, 0, 0, 1920, 1080, 500, 300, 1, 1, 2, 0, 0, 24, 0)
        setup = self.pack('IIIIHH8B4x', 1, 0x200000, 0x1fffff, 0, 0, 65535, 1, 0, 0, 0, 32, 32, 8, 255)
        payload = setup + screen
        self.wfile.write(self.pack('BBHHH', 1, 0, 11, 0, len(payload) // 4) + payload)

    def reply(self, body=b'', detail=0):
        payload = padded(body.ljust(24, b'\0'))
        self.wfile.write(self.pack('BBHI', 1, detail, self.sequence, (len(payload) - 24) // 4) + payload)

    def record(self, message):
        with (self.server.root / 'calls').open('a') as log:
            print(message, file=log)

    def devices(self):
        root = self.server.root
        names = [line[5:] for line in (root / 'ioctl').read_bytes().splitlines() if line.startswith(b'name ')]
        registration = (root / 'registration').exists()
        name = names[-1] if registration or not self.server.delayed else names[0]
        identifier = 42 if registration or self.server.mode == 'changed' else 41
        entries = [(name, identifier), (name + b' foreign', 99)]
        if self.server.mode == 'ambiguous':
            entries.append((name, 43))
            self.record('selection-rejected')
        records = [padded(self.pack('HHHHHBx', device, 3, 2, 0, len(label), 1) + label)
                   for label, device in entries]
        self.reply(self.pack('H22x', len(records)) + b''.join(records))

    def change_property(self, data):
        device, = struct.unpack_from(self.order + 'H', data)
        self.record(f'native map-to-output {device}')
        root = self.server.root
        try:
            with (root / 'child').open('x') as marker:
                marker.write(str(os.getpid()))
        except FileExistsError:
            pass
        while not (root / 'release').exists():
            time.sleep(.002)
        if self.server.status != '0':
            return False  # Original request dispatched; its acknowledgement was lost.
        self.record(f'mapped {device}')
        return True

    def xinput(self, minor, data):
        if minor == 47:
            self.reply(self.pack('HH', 2, 0))
        elif minor == 48:
            self.devices()
        elif minor == 59:
            self.reply(self.pack('IIIB11x', 7, 0, 9, 32) + bytes(36))
        elif minor == 57:
            return self.change_property(data)
        else:
            raise ValueError(f'unexpected XI request {minor}')
        return True

    def randr(self, minor, data):
        if minor == 0:
            self.reply(self.pack('II', 1, 3))
        elif minor == 4:
            window, mask = struct.unpack(self.order + 'IH2x', data)
            if (window, mask) != (1, 7):
                raise ValueError(f'unexpected RandR subscription {window} {mask}')
            self.record('RandR subscribed')
        elif minor == 25:
            self.reply(self.pack('IIHHHH8xII', 1, 1, 1, 1, 0, 0, 3, 4))
        elif minor == 9:
            self.reply(self.pack('IIIIBBHHHHH', 1, 3, 500, 300, 0, 0, 0, 0, 0, 0, 6) + b'HDMI-1')
        elif minor == 20:
            self.reply(self.pack('IhhHHIHHHH', 1, 0, 0, 1920, 1080, 5, 1, 1, 0, 0))
        else:
            raise ValueError(f'unexpected RandR request {minor}')

    def core(self, major, data):
        if major == 98:
            name = data[4:].rstrip(b'\0')
            extension = {b'RANDR': 140, b'XInputExtension': 131}.get(name, 0)
            self.reply(self.pack('BB', bool(extension), extension))
        elif major == 14:
            self.reply(self.pack('IhhHHH', 1, 0, 0, 1920, 1080, 0), 24)
        elif major == 16:
            self.reply(self.pack('I', 7 if data[4:].startswith(b'FLOAT') else 8))
        elif major == 43:
            self.reply(self.pack('I', 1))
        else:
            raise ValueError(f'unexpected core request {major}')

    def handle(self):
        self.handshake()
        self.sequence = 0
        while header := self.rfile.read(4):
            major, minor, size = struct.unpack(self.order + 'BBH', header)
            if size < 1:
                raise ValueError('unexpected extended request')
            data = self.rfile.read(size * 4 - 4)
            self.sequence = (self.sequence + 1) % 65536
            if major == 131:
                if not self.xinput(minor, data):
                    return
            elif major == 140:
                self.randr(minor, data)
            else:
                self.core(major, data)


class Server(socketserver.ForkingMixIn, socketserver.TCPServer):
    max_children = 4


if __name__ == '__main__':
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with Server(('127.0.0.1', 0), Request) as server:
        server.root = Path(sys.argv[1])
        server.status, server.mode = sys.argv[2:4]
        server.delayed = sys.argv[4] == 'true'
        print(f'127.0.0.1:{server.server_address[1] - 6000}', flush=True)
        server.serve_forever(poll_interval=.02)
