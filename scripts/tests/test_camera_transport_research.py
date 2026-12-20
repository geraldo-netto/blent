"""T608: validate research measurements' authentication, bounds and recovery policy."""
import importlib.util
import hmac
import io
import socket
import struct
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1] / 'benchmarks'
SPEC = importlib.util.spec_from_file_location('camera_datagram', ROOT / 'camera_datagram.py')
WIRE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = WIRE
SPEC.loader.exec_module(WIRE)
sys.path.insert(0, str(ROOT))
import camera_socket
TRANSPORT_SPEC = importlib.util.spec_from_file_location('camera_transport', ROOT / 'camera-transport.py')
TRANSPORT = importlib.util.module_from_spec(TRANSPORT_SPEC)
TRANSPORT_SPEC.loader.exec_module(TRANSPORT)
# Independent BLCAM009 encoding (docs/camera-reference.md, host/src/camera/protocol.rs).
CAPABILITIES = bytes(15) + bytes([1, 0, 1, 1, 0])


class DatagramResearchTests(unittest.TestCase):
    def test_t2648_delayed_datagrams_keep_their_own_exact_wire_bytes(self):
        key = bytes(32)
        packet = b'a' * 1152 + b'b' * 1152 + b'c'
        datagrams = list(WIRE.fragments(key, 17, packet))
        self.assertEqual(len(datagrams), 3)
        for index in reversed(range(3)):
            payload = packet[index * 1152:(index + 1) * 1152]
            body = struct.pack('!IHHI', 17, index, 3, 2305) + payload
            self.assertEqual(datagrams[index], body + hmac.digest(key, body, 'sha256')[:16])
        self.assertEqual(len({id(datagram) for datagram in datagrams}), 3)

    def test_t2649_admitted_fragment_outlives_the_callers_mutable_buffer(self):
        key = bytes(32)
        packet = b'a' * 1600
        first, last = WIRE.fragments(key, 0, packet)
        receiver = WIRE.Receiver([packet], {0}, key, 0)
        buffer = bytearray(first)
        receiver.insert(buffer)
        buffer[:] = bytes(len(buffer))
        receiver.insert(last)
        with patch.object(WIRE.time, 'monotonic', return_value=.001):
            receiver.drain()
        self.assertEqual(receiver.complete, [dict(sequence=0, age_ms=1.0)])
        self.assertEqual(receiver.peak, len(packet))

    def test_t2475_insertion_does_not_scan_the_reassembly_window(self):
        class NoWindowScan(dict):
            def values(self):
                raise AssertionError('insertion scanned all pending frames')

        key = bytes(32)
        packets = [bytes([index]) * 1600 for index in range(WIRE.WINDOW)]
        receiver = WIRE.Receiver(packets, {0}, key, 0)
        receiver.pending = NoWindowScan()
        for sequence, packet in reversed(list(enumerate(packets))):
            for part in reversed(list(WIRE.fragments(key, sequence, packet))):
                receiver.insert(part)
                receiver.insert(part)
        self.assertEqual(receiver.peak, sum(map(len, packets)))
        with patch.object(WIRE.time, 'monotonic', return_value=.001):
            receiver.drain()
        self.assertEqual(len(receiver.complete), len(packets))
        self.assertEqual(receiver.pending, {})

    def test_t2475_expiry_and_delivery_release_bytes_before_the_next_window(self):
        key = bytes(32)
        packets = [b'a' * 1600, b'b', b'c' * 1600]
        receiver = WIRE.Receiver(packets, {1}, key, 0)
        receiver.insert(list(WIRE.fragments(key, 0, packets[0]))[-1])
        receiver.insert(next(WIRE.fragments(key, 1, packets[1])))
        self.assertEqual(receiver.peak, 449)
        with patch.object(WIRE.time, 'monotonic', return_value=.16):
            receiver.drain()
        self.assertEqual(receiver.expired, 1)
        self.assertEqual([row['sequence'] for row in receiver.accepted], [1])
        for part in WIRE.fragments(key, 2, packets[2]):
            receiver.insert(part)
        self.assertEqual(receiver.peak, 1600)

    def test_t2646_conflicting_fragment_metadata_does_not_replace_an_admitted_frame(self):
        key = bytes(32)
        packet = b'a' * 1600
        receiver = WIRE.Receiver([packet], {0}, key, 0)
        first, last = WIRE.fragments(key, 0, packet)
        receiver.insert(last)
        for size in (1, 1500):
            receiver.insert(next(WIRE.fragments(key, 0, b'b' * size)))
        self.assertEqual(receiver.invalid, 2)
        self.assertEqual(receiver.peak, 448)
        receiver.insert(last)
        receiver.insert(first)
        with patch.object(WIRE.time, 'monotonic', return_value=.001):
            receiver.drain()
        self.assertEqual(receiver.complete, [dict(sequence=0, age_ms=1.0)])
        self.assertEqual(receiver.peak, len(packet))

    def test_t608_authenticated_fragments_reject_tamper_and_truncation(self):
        key = bytes(range(32))
        parts = list(WIRE.fragments(key, 0, b'x' * 3000))
        self.assertEqual(len(parts), 3)
        for part in parts:
            self.assertIsNotNone(WIRE.authenticated(key, part, 1))
            self.assertIsNone(WIRE.authenticated(key, part, 0))
            for offset in range(len(part)):
                bad = bytearray(part)
                bad[offset] ^= 1
                self.assertIsNone(WIRE.authenticated(key, bad, 1))
            for length in range(len(part)):
                self.assertIsNone(WIRE.authenticated(key, part[:length], 1))

    def test_t608_reorders_fragments_bounds_window_and_recovers_at_keyframe(self):
        packets = [b'a' * 1600, b'b' * 1500, b'c', b'd']
        key = bytes(range(32))
        receiver = WIRE.Receiver(packets, {0, 2}, key, 0)
        for part in reversed(list(WIRE.fragments(key, 0, packets[0]))):
            receiver.insert(part)
        with patch.object(WIRE.time, 'monotonic', return_value=.01):
            receiver.drain()
        receiver.insert(list(WIRE.fragments(key, 1, packets[1]))[0])
        receiver.insert(next(WIRE.fragments(key, 2, packets[2])))
        with patch.object(WIRE.time, 'monotonic', return_value=.19):
            receiver.drain()
        self.assertEqual([r['sequence'] for r in receiver.accepted], [0, 2])
        self.assertEqual(receiver.expired, 1)
        self.assertLessEqual(receiver.peak, sum(map(len, packets)))
        receiver.insert(next(WIRE.fragments(key, 0, packets[0])))
        self.assertNotIn(0, receiver.pending)
        with patch.object(WIRE.time, 'monotonic', return_value=1):
            receiver.drain()
        self.assertEqual(receiver.pending, {})

    def test_t608_incomplete_reference_requires_keyframe(self):
        packets = [b'a', b'b', b'c']
        key = bytes(range(32))
        receiver = WIRE.Receiver(packets, {0}, key, 0)
        receiver.insert(next(WIRE.fragments(key, 1, packets[1])))
        receiver.insert(next(WIRE.fragments(key, 2, packets[2])))
        with patch.object(WIRE.time, 'monotonic', return_value=.16):
            receiver.drain()
        self.assertEqual(receiver.accepted, [])
        self.assertEqual(len(receiver.complete), 2)

    def test_t2639_altered_reconstruction_never_records_completion(self):
        receiver = WIRE.Receiver([b'ab'], {0}, b'key', 0)
        with self.assertRaisesRegex(ValueError, 'byte identity'):
            receiver.deliver(0, (2, 2, {1: b'c', 0: b'a'}))
        self.assertEqual(receiver.complete, [])
        self.assertEqual(receiver.accepted, [])
        with patch.object(WIRE.time, 'monotonic', return_value=.01):
            receiver.deliver(0, (2, 2, {1: b'b', 0: b'a'}))
        self.assertEqual(receiver.complete, [dict(sequence=0, age_ms=10.0)])
        self.assertEqual(receiver.accepted, receiver.complete)

    def test_t2647_packet_identity_requires_exact_bytes_and_length_across_fragments(self):
        receiver = WIRE.Receiver([b'abcde'], {0}, b'key', 0)
        for parts in ((b'a', b'bc', b'd'), (b'a', b'bc', b'def'), (b'a', b'cd', b'de')):
            fragments = dict(enumerate(parts))
            with self.subTest(parts=parts), self.assertRaisesRegex(ValueError, 'byte identity'):
                receiver.deliver(0, (len(fragments), 5, fragments))
            self.assertEqual(receiver.complete, [])
        with patch.object(WIRE.time, 'monotonic', return_value=.001):
            receiver.deliver(0, (3, 5, {2: b'de', 0: b'a', 1: b'bc'}))
        self.assertEqual(receiver.complete, [dict(sequence=0, age_ms=1.0)])

    def test_t608_future_frames_cannot_grow_reassembly(self):
        packets = [b'x'] * 100
        key = bytes(range(32))
        receiver = WIRE.Receiver(packets, {0}, key, 0)
        for sequence in range(100):
            receiver.insert(next(WIRE.fragments(key, sequence, packets[sequence])))
        self.assertEqual(len(receiver.pending), WIRE.WINDOW)
        self.assertEqual(receiver.peak, WIRE.WINDOW)


class SocketReplayFixtureTests(unittest.TestCase):
    def test_t2637_fixture_rejects_malformed_records(self):
        count = b'\0\0\0\1'
        size = b'\0\0\0\1'
        cases = [
            (count + bytes(4), ValueError),
            (count + (2 * 1024 * 1024 + 1).to_bytes(4, 'big'), ValueError),
            (count + size, EOFError),
            (count + size + b'ab', ValueError),
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'fixture'
            for record, error in cases:
                with self.subTest(record=record), self.assertRaises(error):
                    path.write_bytes(record)
                    camera_socket.fixture(path)
            path.write_bytes(count + size + b'a')
            self.assertEqual(camera_socket.fixture(path), [b'a'])


class SocketReplayReceiveTests(unittest.TestCase):
    def test_t2638_malformed_records_never_get_a_completion_reply(self):
        item = struct.pack('!I', 1) + b'a'
        cases = [
            (1, item, ValueError, b''),
            (10, struct.pack('!I', 2) + b'aa', ValueError, struct.pack('!I', 10)),
            (10, item * 9 + struct.pack('!I', 1) + b'b', ValueError, struct.pack('!I', 10)),
            (10, item * 9 + struct.pack('!I', 1), EOFError, struct.pack('!I', 10)),
        ]
        for count, records, error, reply in cases:
            with self.subTest(count=count, records=records):
                server, peer = socket.socketpair()
                with server, peer:
                    peer.sendall(struct.pack('!III', 100, 2, count) + records)
                    peer.shutdown(socket.SHUT_WR)
                    with self.assertRaises(error):
                        camera_socket.receive(server, [b'a'])
                    with peer.makefile('rb') as stream:
                        self.assertEqual(stream.read(), reply)

    def test_t2638_correct_records_get_a_completion_reply(self):
        server, peer = socket.socketpair()
        records = (struct.pack('!I', 1) + b'a' + struct.pack('!I', 2) + b'bc') * 10
        with server, peer:
            peer.sendall(struct.pack('!III', 100, 2, 20) + records)
            peer.shutdown(socket.SHUT_WR)
            result = camera_socket.receive(server, [b'a', b'bc'])
            with peer.makefile('rb') as stream:
                self.assertEqual(stream.read(), struct.pack('!II', 20, 20))
        self.assertEqual((result['chunk'], result['trial'], result['packets']), (100, 2, 20))


class CurrentCameraStreamTests(unittest.TestCase):
    def test_t1959_greeting_is_the_current_bounded_header(self):
        token = 'ab' * 32
        greeting = TRANSPORT.greeting(token, (1280, 720))
        self.assertEqual(greeting, b'BLCAM009' + token.encode() + b'\0\0' + CAPABILITIES
                         + bytes([5, 0, 2, 208, 5, 0, 2, 208]) + b'\x07fixture\x0b\xb8\x1e', 'T1959: obsolete camera greeting')
        self.assertEqual(TRANSPORT.read_greeting(io.BytesIO(greeting), token), (1280, 720))
        rejected = [b'BLCAM001' + greeting[8:], greeting[:8] + b'cd' * 32 + greeting[72:],
                    greeting[:72] + b'\2\0' + greeting[74:], greeting[:72] + b'\0\4' + greeting[74:],
                    greeting[:94] + bytes([5, 0, 2, 208, 5, 0, 2, 209]), greeting[:94] + bytes(8)]
        rejected += [greeting[:length] for length in range(len(greeting))]
        rejected += [greeting[:-1] + bytes([rate]) for rate in (0, 4, 31, 60, 255)]
        for bad in rejected:
            with self.subTest(bad=bad), self.assertRaises((ValueError, EOFError)):
                TRANSPORT.read_greeting(io.BytesIO(bad), token)

    def test_t1959_packets_carry_receipts_and_feedback_matches_the_host_layout(self):
        self.assertEqual(TRANSPORT.packet_record(b'xyz'), bytes(10) + b'\0\0\0\3xyz')
        feedback = TRANSPORT.feedback(7, 3000, 500)
        self.assertEqual(feedback, (7).to_bytes(8, 'big') + bytes(8) + bytes(5)
                         + (3000).to_bytes(2, 'big') + (500).to_bytes(2, 'big') + b'\1')
        self.assertEqual(TRANSPORT.read_feedback(io.BytesIO(feedback), 7), feedback)
        for bad in [TRANSPORT.feedback(8, 3000, 500), feedback[:25]]:
            with self.subTest(bad=bad), self.assertRaises((ValueError, EOFError)):
                TRANSPORT.read_feedback(io.BytesIO(bad), 7)

    def test_t1959_synthetic_clean_tcp_run_uses_one_packet_in_flight(self):
        packets = [b'\0\0\0\1\x65' + bytes([n]) * (n * 900 + 1) for n in range(4)]
        result = TRANSPORT.replay(packets, {0}, 'tcp', (1280, 720))
        self.assertEqual([row['sequence'] for row in result['complete']], list(range(len(packets))))
        self.assertEqual(result['feedback'], len(packets))
        self.assertEqual(len(result['write_ms']), len(packets))


if __name__ == '__main__':
    unittest.main()
