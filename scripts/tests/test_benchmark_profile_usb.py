"""T479: combined-clock USB evidence must retain framing and request identity."""
import importlib.util
import io
from pathlib import Path
import select
import struct
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch
import zlib

BENCH = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(BENCH))
import profile_usb_wire as WIRE
import shared_usb
import summarize_profile_selection
import profile_usb_pipeline as PIPELINE
SPEC = importlib.util.spec_from_file_location('profile_usb', BENCH / 'profile-usb.py')
DRIVER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(DRIVER)


class ProfileUsbTests(unittest.TestCase):
    def test_t2263_shared_replay_preserves_a_preexisting_endpoint(self):
        device = Mock()
        device.capture.return_value = 'UsbFfs tcp:49321 tcp:20202'
        with patch('socket.socket') as factory:
            factory.return_value.__enter__.return_value.getsockname.return_value = ('127.0.0.1', 49321)
            with self.assertRaisesRegex(RuntimeError, 'route already exists'):
                shared_usb.one(device, SimpleNamespace(output=Path('unused')), 0, 'fifo')
        self.assertEqual([call.args for call in device.capture.call_args_list], [('reverse', '--list')])

    def test_t2263_route_cleanup_requires_exact_endpoints(self):
        for current in ['', 'UsbFfs tcp:52 tcp:53', 'invalid']:
            with self.subTest(current=current):
                device = Mock()
                device.capture.side_effect = ['', '', current]
                with self.assertRaises((RuntimeError, ValueError)):
                    with WIRE.replay_route(device, 52):
                        pass
                self.assertNotIn(call('reverse', '--remove', 'tcp:52'), device.capture.call_args_list)

    def test_t2441_completed_route_accepts_unrelated_inventory_changes(self):
        other = 'UsbFfs tcp:21 tcp:22'
        for after in [other, '', 'UsbFfs tcp:20 tcp:21', 'UsbFfs tcp:20 tcp:52']:
            with self.subTest(after=after):
                device = Mock()
                device.capture.side_effect = [other, '', other + '\nUsbFfs tcp:52 tcp:52', '', after]
                with WIRE.replay_route(device, 52):
                    pass
                self.assertEqual([args for args in device.capture.call_args_list if '--remove' in args.args],
                                 [call('reverse', '--remove', 'tcp:52')])

    def test_t2441_owned_remote_route_must_be_absent_after_original_remove(self):
        original = 'UsbFfs tcp:52 tcp:52'
        for remaining in [original, 'UsbFfs tcp:52 tcp:53']:
            with self.subTest(remaining=remaining):
                device = Mock()
                device.capture.side_effect = ['', '', original, '', remaining]
                with self.assertRaisesRegex(RuntimeError, 'benchmark route still present after cleanup') as failure:
                    with WIRE.replay_route(device, 52):
                        pass
                self.assertIn(f'tcp:52 -> {[remaining.split()[2]]!r}', str(failure.exception))
                self.assertEqual([args for args in device.capture.call_args_list if '--remove' in args.args],
                                 [call('reverse', '--remove', 'tcp:52')])

    def test_t2263_session_joins_blocked_reader_before_retiring_route(self):
        import socket
        device = Mock()
        observations = []
        def routes(*parts):
            if parts == ('reverse', '--list'):
                return observations[-1] if observations else ''
            if parts[1] == '--no-rebind':
                observations.append('UsbFfs ' + ' '.join(parts[2:]))
            if parts[1] == '--remove':
                self.assertFalse(acks.thread.is_alive())
                observations.append('')
        def launch(folder, *parts, name):
            peer = socket.create_connection(('127.0.0.1', int(parts[-1])))
            self.addCleanup(peer.close)
        device.capture.side_effect = routes
        device.launch.side_effect = launch
        metadata = {'selection': {'decoder_selection': shared_usb.CHOICE}}
        with WIRE.replay_session(device, 'test', metadata, BENCH, accept_timeout=5, io_timeout=4) as (_, acks):
            self.assertTrue(acks.thread.is_alive())
        self.assertEqual(observations[-1], '')

    def test_t492_sparse_usb_comparison_remains_bounded_by_duration_and_corpus(self):
        meta = dict(scenes=[dict(scene='text')], frames=240)
        row = dict(scene='text', encoder='h264_vaapi_baseline', rate=1, seconds=12)
        DRIVER.validate([row], meta)
        DRIVER.validate([dict(row, rate=5)], meta)
        for change in [dict(rate=0), dict(rate=2), dict(seconds=13),
                       dict(seconds=1), dict(rate=60)]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                DRIVER.validate([dict(row, **change)], meta)

    def test_t479_tee_fragmentation_preserves_packet_boundaries(self):
        payload = b'\x00\x00\x01\x65\n\x00fixture'
        line = f'0, 1, 1, 1, {len(payload)}, 0x{zlib.adler32(payload, 0):08x}\n'.encode()
        parser = WIRE.TeePackets()
        packets = []
        for byte in b'#codec_id 0: h264\n' + line + payload:
            packets.extend(parser.feed(bytes([byte])))
        parser.finish()
        self.assertEqual(packets, [(payload, 1)])
        with self.assertRaises(ValueError):
            parser.feed(line + payload)

    def test_t2439_large_payloads_keep_only_the_final_owned_copy(self):
        class TrackedBuffer(bytearray):
            payload_slices = 0

            def __getitem__(self, key):
                if isinstance(key, slice) and isinstance(key.stop, int) and key.stop > 512:
                    self.payload_slices += 1
                return super().__getitem__(key)

        payload = b'\x00\x01\xff\n' * (2 * 1024 * 1024)
        next_payload = b'other\n' * 200
        line = f'0, 1, 21, 1, {len(payload)}, 0x{zlib.adler32(payload, 0):08x}\n'.encode()
        next_line = f'0, 2, 22, 1, {len(next_payload)}, 0x{zlib.adler32(next_payload, 0):08x}\n'.encode()
        for split in [False, True]:
            with self.subTest(split=split):
                parser = WIRE.TeePackets()
                parser.pending = TrackedBuffer()
                if split:
                    self.assertEqual(parser.feed(line + payload[:16384]), [])
                    completed = parser.feed(payload[16384:] + next_line + next_payload)
                else:
                    completed = parser.feed(line + payload + next_line + next_payload)
                parser.finish()
                parser.pending.extend(b'fresh parser storage')
                self.assertEqual(completed, [(payload, 21), (next_payload, 22)])
                self.assertIs(type(completed[0][0]), bytes)
                self.assertEqual(parser.pending.payload_slices, 0)

    def test_t2642_fragmented_header_resets_for_the_next_record(self):
        payload = b'AV1\n'
        checksum = zlib.adler32(payload, 0)
        first = f'0, 0, 11, 1, {len(payload)}, 0x{checksum:08x}'.encode().ljust(512)
        second = f'0, 1, 12, 1, {len(payload)}, 0x{checksum:08x}\n'.encode()
        parser = WIRE.TeePackets()
        for byte in first + b'\n':
            self.assertEqual(parser.feed(bytes([byte])), [])
        self.assertEqual(parser.feed(payload + second + payload), [(payload, 11), (payload, 12)])
        parser.finish()

    def test_t2716_strict_header_decode_preserves_buffer_on_invalid_input(self):
        parser = WIRE.TeePackets()
        self.assertEqual(parser.feed(b'#first\n#second\n'), [])
        self.assertEqual(parser.headers, ['#first', '#second'])
        invalid = b'#bad\xff\n'
        with self.assertRaises(UnicodeDecodeError) as failure:
            parser.feed(invalid)
        self.assertEqual(failure.exception.encoding, 'ascii')
        self.assertEqual(parser.pending, invalid)
        parser.pending.clear()
        self.assertEqual(parser.feed(b'#third\n'), [])
        self.assertEqual(parser.headers, ['#first', '#second', '#third'])
        parser.finish()

    def test_t479_oversized_corrupt_and_truncated_packets_are_rejected(self):
        for data in [b'a' * 513, b'0, 0, 0, 1, 8388609, 0x0\n', b'0, 0, 0, 1, 1, 0x0\nx']:
            with self.subTest(data=data[:20]), self.assertRaises(ValueError):
                WIRE.TeePackets().feed(data)
        parser = WIRE.TeePackets()
        parser.feed(b'0, 0, 0, 1, 10, 0x0\nxx')
        with self.assertRaises(ValueError):
            parser.finish()

    def test_t479_ready_receipt_and_ack_frame_identity_are_checked(self):
        acks = WIRE.Acknowledgements(None, 'expected')
        ready = b'\0' + struct.pack('!H', 8) + b'expected' + struct.pack('!Q', 12)
        acks.read(io.BytesIO(ready))
        self.assertEqual(acks.ready[0]['setup_us'], 12)
        with self.assertRaises(ValueError):
            acks.read(io.BytesIO(ready.replace(b'expected', b'retired!')))
        result = dict(phases=[dict(frames=[0, 1])], acknowledgements=[dict(sequence=1), dict(sequence=1)])
        with self.assertRaises(ValueError):
            DRIVER.acks_rows(result)
        result['acknowledgements'][1]['sequence'] = 2
        self.assertEqual(len(DRIVER.acks_rows(result)), 2)

    def test_t2641_ack_short_reads_share_exact_storage_and_publish_after_decode(self):
        class FragmentedAck(io.BytesIO):
            def __init__(self, data, first):
                super().__init__(data)
                self.first = first
                self.events = []
                self.destinations = []

            def read(self, length):
                self.events.append(('read', length))
                return super().read(length)

            def readinto(self, buffer):
                self.events.append(('readinto', len(buffer)))
                if len(buffer) == 8:
                    self.destinations.append(buffer)
                    count = self.first
                    buffer[:count] = super().read(count)
                    return count
                return super().readinto(buffer)

            def timestamp(self):
                self.events.append(('timestamp',))
                return len(self.events)

        for first in range(1, 9):
            with self.subTest(first=first):
                frame = b'\1' + struct.pack('!Ii', 0xffffffff, -2147483648)
                stream = FragmentedAck(frame * 2, first)
                acks = WIRE.Acknowledgements(None, 'expected')
                events = [('read', 1), ('timestamp',), ('readinto', 8)]
                if first < 8:
                    events.append(('readinto', 8 - first))
                events.append(('timestamp',))
                with patch.object(WIRE.time, 'monotonic_ns', stream.timestamp):
                    acks.read(stream)
                    acks.read(stream)
                self.assertEqual(stream.events, events * 2)
                self.assertIs(stream.destinations[0], stream.destinations[1])
                self.assertEqual(acks.rows, [
                    dict(sequence=0xffffffff, decode_us=-2147483648, acknowledged_ns=len(events)),
                    dict(sequence=0xffffffff, decode_us=-2147483648, acknowledged_ns=2 * len(events)),
                ])

    def test_t2641_truncated_ack_keeps_last_completed_row(self):
        acks = WIRE.Acknowledgements(None, 'expected')
        frame = b'\1' + struct.pack('!Ii', 123, -1)
        acks.read(io.BytesIO(frame))
        row, = acks.rows
        for size in range(len(frame)):
            with self.subTest(size=size), self.assertRaises(EOFError):
                acks.read(io.BytesIO(frame[:size]))
            self.assertEqual(acks.rows, [row])
        acks.read(io.BytesIO(frame))
        self.assertEqual(len(acks.rows), 2)
        self.assertEqual(acks.rows[1]['sequence'], 123)

    def test_t479_incomplete_clock_intervals_cannot_be_treated_as_acks(self):
        for raw in [b'', b'\1\0\0', b'\0\0\x08old']:
            with self.subTest(raw=raw), self.assertRaises(EOFError):
                WIRE.Acknowledgements(None, 'expected').read(io.BytesIO(raw))

    def test_t2640_small_packet_retains_one_send_after_framing(self):
        connection = Mock()
        encoded = io.BytesIO()
        delivery = PIPELINE.PacketDelivery(connection, 0, encoded)
        delivery.parser = Mock()
        delivery.parser.feed.return_value = [(b'body', 1)]
        with patch.object(PIPELINE.os, 'read', return_value=b'fixture'), \
                patch.object(PIPELINE.os, 'writev') as write:
            self.assertTrue(delivery.read(Mock()))
        connection.sendall.assert_called_once_with(struct.pack('!III', 0, 1, 4) + b'body')
        write.assert_not_called()
        self.assertEqual(encoded.getvalue(), b'body')

    def test_t2640_gathered_packet_resumes_exact_partial_offsets(self):
        payload = b'\x00\x01\xff\n' * 16384
        header = struct.pack('!III', 0, 6, len(payload))
        expected = header + payload
        actual = bytearray()
        steps = iter([5, BlockingIOError(), 19, len(expected) - 24])

        def send(fd, parts):
            self.assertEqual(fd, 42)
            observed = b''.join(parts)
            self.assertEqual(observed, expected[len(actual):])
            backing = parts[-1]
            self.assertIs(backing.obj if isinstance(backing, memoryview) else backing, payload)
            count = next(steps)
            if isinstance(count, OSError):
                raise count
            actual.extend(observed[:count])
            return count

        connection = Mock()
        connection.gettimeout.return_value = 4
        connection.fileno.return_value = 42
        encoded = io.BytesIO()
        delivery = PIPELINE.PacketDelivery(connection, 5, encoded)
        delivery.parser = Mock()
        delivery.parser.feed.return_value = [(payload, 912)]
        with patch.object(PIPELINE.os, 'read', return_value=b'fixture'), \
                patch.object(PIPELINE.os, 'writev', side_effect=send) as write, \
                patch.object(select, 'poll') as poll:
            poll.return_value.poll.return_value = [(42, 4)]
            self.assertTrue(delivery.read(Mock()))
        self.assertEqual(write.call_count, 4)
        self.assertEqual(poll.return_value.poll.call_count, 1)
        self.assertEqual(actual, expected)
        self.assertEqual(encoded.getvalue(), payload)
        self.assertEqual([(row['sequence'], row['pts'], row['bytes']) for row in delivery.rows],
                         [(6, 912, len(payload))])
        connection.sendall.assert_not_called()

    def test_t2640_timeout_or_write_failure_keeps_packet_unpublished(self):
        connection = Mock()
        connection.gettimeout.return_value = 4
        connection.fileno.return_value = 42
        for outcome in [BlockingIOError(), BrokenPipeError(), 0]:
            with self.subTest(outcome=outcome):
                encoded = io.BytesIO()
                delivery = PIPELINE.PacketDelivery(connection, 0, encoded)
                delivery.parser = Mock()
                delivery.parser.feed.return_value = [(b'body' * 256, 1)]
                with patch.object(PIPELINE.os, 'read', return_value=b'fixture'), \
                        patch.object(PIPELINE.os, 'writev', side_effect=[2, outcome]) as write, \
                        patch.object(select, 'poll') as poll, \
                        patch.object(PIPELINE.time, 'monotonic', side_effect=[1.0, 1.0, 3.0, 4.875, 5.0]):
                    poll.return_value.poll.return_value = [(42, 4)]
                    failure = TimeoutError if isinstance(outcome, BlockingIOError) else ConnectionError
                    with self.assertRaises(failure):
                        delivery.read(Mock())
                self.assertEqual(write.call_count, 2)
                if isinstance(outcome, BlockingIOError):
                    poll.return_value.poll.assert_called_once_with(125)
                self.assertEqual(delivery.rows, [])
                self.assertEqual(encoded.getvalue(), b'')

    def test_t479_host_benchmark_keeps_exported_encoder_policy(self):
        profile = dict(encoder='h264_vaapi', options=[['-profile:v', 'constrained_baseline'], ['-qp', '18']])
        command = PIPELINE.command(profile, dict(width=1280, height=800, fps=60), '/test/render')
        self.assertEqual(command[command.index('-profile:v') + 1], 'constrained_baseline')
        self.assertEqual(command[command.index('-qp') + 1], '18')
        self.assertIn('[f=framecrc:flush_packets=1]pipe:1|[f=data:flush_packets=1]pipe:1', command)
        self.assertNotIn('nobuffer', command)

    def test_t479_external_foreground_prevents_benchmark_launch(self):
        with patch.object(DRIVER.Device, 'capture', return_value='topResumedActivity=other.app/.Activity'):
            with self.assertRaises(RuntimeError):
                DRIVER.trial(SimpleNamespace(serial='test'), {}, {}, {}, 0)

    def test_t479_summary_joins_correlated_intervals_without_adding_percentiles(self):
        frames = [dict(admitted_ns=index * 1_000_000_000) for index in range(4)]
        packets = [dict(sequence=index + 1, ready_ns=frame['admitted_ns'] + 2_000_000)
                   for index, frame in enumerate(frames)]
        acks = {index + 1: dict(acknowledged_ns=frame['admitted_ns'] + 12_000_000)
                for index, frame in enumerate(frames)}
        result = summarize_profile_selection.usb_phase(dict(frames=frames, packets=packets), acks, 0, 1)
        self.assertEqual(result['raw_write_to_ack_ms']['p95'], 12)
        self.assertEqual(result['packet_ready_to_ack_ms']['p95'], 10)
        acks[4]['acknowledged_ns'] = 0
        with self.assertRaises(ValueError):
            summarize_profile_selection.usb_phase(dict(frames=frames, packets=packets), acks, 0, 1)


if __name__ == '__main__':
    unittest.main()
