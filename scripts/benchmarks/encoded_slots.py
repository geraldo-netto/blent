"""T2612 Linux-only, synchronous one-producer encoded handoff experiment.

One parent grants at most three slots including pending transfers. Each grant
owns a fresh, size-sealed file. The child closes its fd before replying. On
failed exchange the parent reaps that child before refunding the grant.
The channel scope owns all leases. Release exported views before closing a
lease or leaving the scope. A failed close remains charged until retried.
"""
import array
import contextlib
import fcntl
import mmap
import os
import signal
import socket
import struct

CAPACITY = 8 * 1024 * 1024
MAX_PACKET = CAPACITY - 4
CREDITS = 3
HEADER = struct.Struct("!IB")
TICKET = struct.Struct("!Q")
SIZE_SEALS = fcntl.F_SEAL_GROW | fcntl.F_SEAL_SHRINK
FINAL = fcntl.F_SEAL_WRITE | fcntl.F_SEAL_SEAL


def framing(length, key):
    if not 1 <= length <= MAX_PACKET or key not in (0, 1):
        raise ValueError("invalid packet")
    return HEADER.pack(length, key)


def parse(header):
    if len(header) != HEADER.size:
        raise ValueError("invalid header length")
    size, key = HEADER.unpack(header)
    framing(size, key)
    return size, key


def write_packet(fd, header, payload):
    parts = [memoryview(header), memoryview(payload)]
    while parts:
        written = os.writev(fd, parts)
        if not written:
            raise OSError("no pipe progress")
        while parts and written >= len(parts[0]):
            written -= len(parts.pop(0))
        if written:
            parts[0] = parts[0][written:]


def exact(fd, size):
    data = bytearray(size)
    pending = memoryview(data)
    while pending:
        count = os.readv(fd, [pending])
        if not count:
            raise EOFError("short packet")
        pending = pending[count:]
    return data


def seal(fd, payload):
    if os.pwrite(fd, payload, 0) != len(payload):
        raise OSError("short slot write")
    fcntl.fcntl(fd, fcntl.F_ADD_SEALS, FINAL)


def map_reply(fd, ticket, reply):
    if not reply:
        raise EOFError("worker lost")
    if reply[:TICKET.size] != ticket:
        raise ValueError("wrong grant")
    size, key = parse(reply[TICKET.size:])
    if fcntl.fcntl(fd, fcntl.F_GET_SEALS) != SIZE_SEALS | FINAL:
        raise ValueError("mutable slot")
    if os.fstat(fd).st_size != CAPACITY:
        raise ValueError("wrong charge")
    return mmap.mmap(fd, size, access=mmap.ACCESS_READ), key


def grant(control, ticket):
    fd = os.memfd_create("blent-encoded", os.MFD_CLOEXEC | os.MFD_ALLOW_SEALING)
    try:
        os.ftruncate(fd, CAPACITY)
        fcntl.fcntl(fd, fcntl.F_ADD_SEALS, SIZE_SEALS)
        if socket.send_fds(control, [ticket], [fd]) != len(ticket):
            raise OSError("short grant")
        reply = control.recv(TICKET.size + HEADER.size + 1)
        return map_reply(fd, ticket, reply)
    finally:
        os.close(fd)


def descriptors(control):
    fds = array.array("i")
    data, records, flags, _ = control.recvmsg(
        TICKET.size + 1, socket.CMSG_LEN(fds.itemsize), socket.MSG_CMSG_CLOEXEC)
    for level, kind, value in records:
        if (level, kind) == (socket.SOL_SOCKET, socket.SCM_RIGHTS):
            fds.frombytes(value)
    return data, fds, flags


def receive(control, ticket, shared):
    data, fds, flags = descriptors(control)
    if not data and not fds:
        return None
    if (data != ticket or len(fds) != int(shared)
            or flags & (socket.MSG_TRUNC | socket.MSG_CTRUNC)):
        for fd in fds:
            os.close(fd)
        raise ValueError("invalid grant")
    return fds


def publish(control, ticket, fd, header, payload):
    try:
        seal(fd, payload)
    finally:
        os.close(fd)
    if control.send(ticket + header) != len(ticket) + len(header):
        raise OSError("short reply")


def produce(control, writer, packets, shared, *, available=None):
    for sequence, (payload, key) in enumerate(packets):
        ticket = TICKET.pack(sequence)
        fds = receive(control, ticket, shared)
        if fds is None:
            return
        try:
            if available is not None:
                available(sequence)
            header = framing(len(payload), key)
        except BaseException:
            for fd in fds:
                os.close(fd)
            raise
        if shared:
            publish(control, ticket, fds[0], header, payload)
        else:
            write_packet(writer, header, payload)


class Lease:
    def __init__(self, owner, ticket, data, key):
        self.owner, self.ticket = owner, ticket
        self.data, self.key = data, key

    def close(self):
        if self.data is None:
            return
        if self.owner.shared:
            self.data.close()  # BufferError leaves the grant charged.
        self.data = None
        self.owner.retire(self.ticket)
        self.owner = None


class Channel:
    """Single parent thread. A stopped producer never invalidates reader leases."""

    def __init__(self, pid, control, reader, shared):
        self.pid, self.control, self.reader = pid, control, reader
        self.shared = shared
        self.sequence = 0
        self.active = {}

    def retire(self, ticket):
        del self.active[ticket]

    def transfer(self, ticket):
        if self.shared:
            return grant(self.control, ticket)
        if self.control.send(ticket) != len(ticket):
            raise OSError("short pipe request")
        size, key = parse(exact(self.reader, HEADER.size))
        return exact(self.reader, size), key

    def pull(self):
        if self.pid is None:
            raise EOFError("producer retired")
        if len(self.active) == CREDITS:
            raise BufferError("all grants retained")
        ticket = TICKET.pack(self.sequence)
        self.sequence += 1
        lease = Lease(self, ticket, None, None)
        self.active[ticket] = lease
        try:
            lease.data, lease.key = self.transfer(ticket)
            return lease
        except BaseException:
            self.stop(cancel=True)
            self.retire(ticket)
            raise

    def stop(self, cancel=False):
        if self.pid is None:
            return
        self.control.close()
        if cancel:
            with contextlib.suppress(ProcessLookupError):
                os.kill(self.pid, signal.SIGKILL)
        _, status = os.waitpid(self.pid, 0)
        self.pid = None
        if not cancel and status:
            raise ChildProcessError(status)


def child_main(parent, child, reader, writer, packets, shared, worker):
    try:
        parent.close()
        os.close(reader)
        worker(child, writer, packets, shared)
    except BaseException:
        os._exit(1)
    os._exit(0)


@contextlib.contextmanager
def channel(packets, shared, worker=produce):
    with contextlib.ExitStack() as stack:
        parent, child = socket.socketpair(type=socket.SOCK_SEQPACKET)
        stack.enter_context(parent)
        stack.enter_context(child)
        reader, writer = os.pipe()
        stack.callback(os.close, reader)
        try:
            pid = os.fork()
            if pid == 0:
                child_main(parent, child, reader, writer, packets, shared, worker)
        finally:
            os.close(writer)
        child.close()
        owner = Channel(pid, parent, reader, shared)
        completed = False
        try:
            yield owner
            completed = True
        finally:
            try:
                owner.stop(cancel=not completed)
            finally:
                for lease in tuple(owner.active.values()):
                    lease.close()
