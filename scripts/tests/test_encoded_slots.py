"""T2612: real Linux interprocess transfers, seal and retirement boundaries."""
import fcntl
import io
import os
from pathlib import Path
import signal
import socket
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "benchmarks"))
import encoded_slots as wire
import measure_encoded_slots as bench


def crash_on_second(control, writer, packets, shared):
    wire.produce(control, writer, packets[:1], shared)
    fds = wire.receive(control, wire.TICKET.pack(1), shared)
    if fds:
        os.write(fds[0], b"unfinished")
    else:
        os.write(writer, wire.framing(100, 1) + b"x")
    os.kill(os.getpid(), signal.SIGKILL)


class EncodedSlots(unittest.TestCase):
    def test_t2612_framing_and_input_bounds(self):
        for size in (1, 255, 256, wire.MAX_PACKET):
            for key in (0, 1):
                header = size.to_bytes(4, "big") + bytes([key])
                self.assertEqual(wire.framing(size, key), header)
                self.assertEqual(wire.parse(header), (size, key))
        for size in (0, wire.MAX_PACKET + 1, 2**32 - 1):
            with self.assertRaises(ValueError):
                wire.parse(size.to_bytes(4, "big") + b"\0")
        for key in range(2, 256):
            with self.assertRaises(ValueError):
                wire.parse(bytes([0, 0, 0, 1, key]))
        for source in (b"", b"x", wire.framing(1, 0) + b"x" + b"z"):
            with self.assertRaises(ValueError):
                bench.load(io.BytesIO(source))
        with self.assertRaises(EOFError):
            bench.load(io.BytesIO(wire.framing(2, 1) + b"x"))

    def test_t2612_charge_and_views_survive_worker_exit(self):
        packets = [(bytes([i]) * (1 + i * 8192), i == 0) for i in range(4)]
        with wire.channel(packets, True) as owner:
            first, second, third = [owner.pull() for _ in range(3)]
            with self.assertRaises(BufferError):
                owner.pull()
            with memoryview(first.data) as view:
                self.assertTrue(view.readonly)
                with self.assertRaises(BufferError):
                    first.close()
                with self.assertRaises(BufferError):
                    owner.pull()
                second.close()
                second.close()
                last = owner.pull()
                owner.stop()
                self.assertEqual(view, packets[0][0])
                self.assertEqual(len(owner.active) * wire.CAPACITY, 24 * 1024**2)
            for lease, index in [(last, 3), (first, 0), (third, 2)]:
                self.assertEqual(lease.data[:], packets[index][0])
                self.assertEqual(lease.key, packets[index][1])
                lease.close()
            self.assertFalse(owner.active)

    def test_t2612_invalid_grants_close_received_descriptors(self):
        ticket = wire.TICKET.pack(0)
        with open(os.devnull) as source:
            sender, receiver = socket.socketpair(type=socket.SOCK_SEQPACKET)
            with sender, receiver:
                count = len(os.listdir("/proc/self/fd"))
                for data, n in [(ticket, 0), (ticket, 2), (ticket + b"x", 1), (b"x", 1)]:
                    socket.send_fds(sender, [data], [source.fileno()] * n)
                    with self.assertRaises(ValueError):
                        wire.receive(receiver, ticket, True)
                    self.assertEqual(len(os.listdir("/proc/self/fd")), count)

    def test_t2681_single_descriptor_is_cloexec_and_truncated_grants_never_leak(self):
        ticket = wire.TICKET.pack(1)
        sender, receiver = socket.socketpair(type=socket.SOCK_SEQPACKET)
        with sender, receiver, open(os.devnull) as source:
            count = len(os.listdir("/proc/self/fd"))
            socket.send_fds(sender, [ticket], [source.fileno()])
            fd, = wire.receive(receiver, ticket, True)
            try:
                self.assertFalse(os.get_inheritable(fd))
            finally:
                os.close(fd)
            for data, n in [(ticket, 32), (ticket + b"ab", 1), (b"", 1)]:
                socket.send_fds(sender, [data], [source.fileno()] * n)
                with self.assertRaises(ValueError):
                    wire.receive(receiver, ticket, True)
                self.assertEqual(len(os.listdir("/proc/self/fd")), count)

    def test_t2612_reply_requires_identity_exact_length_and_immutable_capacity(self):
        ticket = wire.TICKET.pack(7)
        reply = ticket + wire.framing(3, 0)
        for size in (wire.CAPACITY, 4096):
            fd = os.memfd_create("test", os.MFD_CLOEXEC | os.MFD_ALLOW_SEALING)
            try:
                os.ftruncate(fd, size)
                fcntl.fcntl(fd, fcntl.F_ADD_SEALS, wire.SIZE_SEALS)
                with self.assertRaises(ValueError):
                    wire.map_reply(fd, ticket, reply)
                wire.seal(fd, b"abc")
                with self.assertRaises(PermissionError):
                    os.pwrite(fd, b"x", 0)
                for bad in [reply[:-1], reply + b"x", wire.TICKET.pack(6) + reply[8:]]:
                    with self.assertRaises(ValueError):
                        wire.map_reply(fd, ticket, bad)
                if size != wire.CAPACITY:
                    with self.assertRaises(ValueError):
                        wire.map_reply(fd, ticket, reply)
            finally:
                os.close(fd)

    def test_t2612_partial_child_failure_refunds_only_after_reap(self):
        count = len(os.listdir("/proc/self/fd"))
        for shared in (False, True):
            with wire.channel([(b"stable", 1)], shared, crash_on_second) as owner:
                pid = owner.pid
                lease = owner.pull()
                with self.assertRaises(EOFError):
                    owner.pull()
                with self.assertRaises(ChildProcessError):
                    os.waitpid(pid, os.WNOHANG)
                self.assertEqual(len(owner.active), 1)
                self.assertEqual(lease.data[:], b"stable")
                lease.close()
                self.assertFalse(owner.active)
            self.assertEqual(len(os.listdir("/proc/self/fd")), count)

    def test_t2612_cancel_while_producer_waits_for_credit(self):
        for shared in (False, True):
            with self.assertRaises(InterruptedError):
                with wire.channel([(b"x", 0)] * 4, shared) as owner:
                    lease = owner.pull()
                    raise InterruptedError()
            self.assertIsNone(owner.pid)
            self.assertFalse(owner.active)
            self.assertIsNone(lease.data)

    def test_t2681_worker_loss_after_pregrant_reaps_before_refund(self):
        def fail(sequence):
            raise InterruptedError(sequence)

        def worker(control, writer, packets, shared):
            wire.produce(control, writer, packets, shared, available=fail)

        with wire.channel([(b"x", 1)], True, worker) as owner:
            pid = owner.pid
            with self.assertRaises(EOFError):
                owner.pull()
            with self.assertRaises(ChildProcessError):
                os.waitpid(pid, os.WNOHANG)
            self.assertFalse(owner.active)

    def test_t2681_paced_grants_charge_before_packet_availability(self):
        for shared in (False, True):
            result = bench.run([(b"x", 1), (b"next", 0)] * 3, shared, 240)
            self.assertEqual(result["bytes"], 15)
            self.assertEqual(result["fps"], 240)
            for total, ready in zip(result["request_to_ready_us"], result["ready_us"]):
                self.assertGreaterEqual(total, ready)
                self.assertGreater(ready, 0)
        for fps in (-1, 241):
            with self.assertRaises(ValueError):
                bench.run([(b"x", 1)], True, fps)

    def test_t2612_exact_reads_and_maximum_packet(self):
        packets = bench.load(io.BytesIO(wire.framing(1, 0) + b"x"))
        packets.append((bytes(wire.MAX_PACKET), 1))
        for shared in (False, True):
            result = bench.run(packets, shared)
            self.assertEqual(result["bytes"], wire.MAX_PACKET + 1)
            self.assertEqual(result["payload_copy_bytes"], result["bytes"] * (1 if shared else 2))
