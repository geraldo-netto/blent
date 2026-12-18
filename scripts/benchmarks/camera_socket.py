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
            if not 0 < size <= 2 * 1024 * 1024:
                raise ValueError(f'invalid replay fixture packet size: {size}')
            packets.append(exact(source, size))
        if source.read(1):
            raise ValueError('trailing bytes in replay fixture')
    return packets


def receive(connection, packets):
    with connection, connection.makefile('rb') as stream:
        chunk, trial, count = struct.unpack('!III', exact(stream, 12))
        if count != len(packets) * 10:
            raise ValueError(f'unexpected replay packet count: {count}')
        connection.sendall(struct.pack('!I', count))
        start, cpu = time.monotonic_ns(), time.process_time_ns()
        for index in range(count):
            size, = struct.unpack('!I', exact(stream, 4))
            expected = packets[index % len(packets)]
            if size != len(expected):
                raise ValueError(f'unexpected replay packet size at index {index}: {size}')
            if exact(stream, size) != expected:
                raise ValueError(f'replay packet differs from the fixture at index {index}')
        connection.sendall(struct.pack('!I', count))
        return dict(chunk=chunk, trial=trial, packets=count, elapsed_ns=time.monotonic_ns()-start,
                    cpu_ns=time.process_time_ns()-cpu)
