"""T607 byte-exact H264 replay receiver; run under strace for isolated counts."""
import struct
import time


def exact(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise EOFError('truncated replay')
    return data


def fixture(path):
    with path.open('rb') as source:
        count, = struct.unpack('!I', exact(source, 4))
        packets = []
        for _ in range(count):
            size, = struct.unpack('!I', exact(source, 4))
            assert 0 < size <= 2 * 1024 * 1024
            packets.append(exact(source, size))
        assert not source.read(1)
    return packets


def receive(connection, packets):
    with connection, connection.makefile('rb') as stream:
        chunk, trial, count = struct.unpack('!III', exact(stream, 12))
        assert count == len(packets) * 10
        connection.sendall(struct.pack('!I', count))
        start, cpu = time.monotonic_ns(), time.process_time_ns()
        for index in range(count):
            size, = struct.unpack('!I', exact(stream, 4))
            expected = packets[index % len(packets)]
            assert size == len(expected)
            assert exact(stream, size) == expected
        connection.sendall(struct.pack('!I', count))
        return dict(chunk=chunk, trial=trial, packets=count, elapsed_ns=time.monotonic_ns()-start,
                    cpu_ns=time.process_time_ns()-cpu)
