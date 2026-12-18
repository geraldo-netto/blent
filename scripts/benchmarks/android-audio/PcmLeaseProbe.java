import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.ShortBuffer;
import java.util.ArrayDeque;
import java.util.concurrent.CancellationException;

/**
 * T2560 and T2624 model of accepted 10 ms stereo input. The reader, queue and
 * synchronous writer are serialized here to isolate storage and GC costs.
 * The driver supplies the writer and records platform counters separately.
 */
public final class PcmLeaseProbe {
    static final int SAMPLES = 960;
    static final int BYTES = SAMPLES * Short.BYTES;
    private static final int CAPACITY = 21; // AudioBufferBudget(200)
    private static final int SLOTS = CAPACITY + 2; // reader and in-flight write
    enum Mode { FRESH, POOLED, PACKED }
    private enum Owner { READER, QUEUE, WRITER, RETURNED }

    static void require(boolean valid) {
        if (!valid) throw new IllegalStateException("PCM loan invariant");
    }

    /** Each handoff carries the specific checkout, even after storage reuse. */
    static final class Loan {
        private final Object epoch;
        final short[] samples;
        final ByteBuffer packed;
        private Owner owner = Owner.READER;

        Loan(Object epoch, short[] samples, ByteBuffer packed) {
            this.epoch = epoch;
            this.samples = samples;
            this.packed = packed;
            require((samples == null) != (packed == null));
        }

        short sample(int index) {
            require(owner == Owner.WRITER);
            return packed == null ? samples[index] : packed.getShort(index * Short.BYTES);
        }

        int accepted(int offset, int bytes) {
            require(owner == Owner.WRITER);
            require(bytes >= 0 && bytes % 4 == 0 && bytes <= BYTES - offset * Short.BYTES);
            require(packed.position() == offset * Short.BYTES + bytes);
            return bytes / Short.BYTES;
        }

        void transfer(Owner expected, Owner next) {
            require(owner == expected);
            owner = next;
        }
    }

    /** Nonblocking call borrows PCM only until it returns or throws. */
    interface Sink {
        int write(Loan loan, int offset, int count);
    }

    static final class Session {
        private final ArrayDeque<Loan> queue = new ArrayDeque<>(CAPACITY);
        private final ArrayDeque<short[]> free = new ArrayDeque<>(SLOTS);
        private final Mode mode;
        private final ArrayDeque<ByteBuffer> buffers = new ArrayDeque<>(SLOTS);
        private final byte[] staging;
        private final ShortBuffer pcm;
        private volatile Object epoch = new Object();
        private Loan reader;
        private Loan writer;
        private long admitted;
        private long returned;
        long arrays;
        long copies;

        Session(Mode mode) {
            this.mode = mode;
            if (mode == Mode.PACKED) {
                staging = null;
                pcm = null;
                for (int i = 0; i < SLOTS; i++) {
                    buffers.add(ByteBuffer.allocate(BYTES).order(ByteOrder.LITTLE_ENDIAN));
                    arrays++;
                }
            } else {
                staging = new byte[BYTES];
                pcm = ByteBuffer.wrap(staging).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer();
                if (mode == Mode.POOLED) {
                    for (int i = 0; i < SLOTS; i++) free.add(allocate());
                }
            }
        }

        private short[] allocate() {
            arrays++;
            return new short[SAMPLES];
        }

        private synchronized Loan begin() {
            require(reader == null);
            reader = mode == Mode.PACKED
                ? new Loan(epoch, null, buffers.remove().clear())
                : new Loan(epoch, mode == Mode.FRESH ? allocate() : free.remove(), null);
            admitted++;
            return reader;
        }

        void receive(byte[] payload) {
            Loan loan = begin();
            boolean complete = false;
            try {
                require(payload.length == BYTES);
                byte[] target = loan.packed == null ? staging : loan.packed.array();
                System.arraycopy(payload, 0, target, 0, BYTES);
                if (loan.packed == null) {
                    pcm.clear().get(loan.samples);
                    copies++;
                }
                complete = true;
            } finally {
                finish(loan, complete);
            }
        }

        private synchronized void finish(Loan loan, boolean complete) {
            require(reader == loan);
            reader = null;
            if (!complete || epoch != loan.epoch) {
                retire(loan, Owner.READER);
                return;
            }
            if (queue.size() == CAPACITY) retire(queue.remove(), Owner.QUEUE);
            loan.transfer(Owner.READER, Owner.QUEUE);
            queue.add(loan);
        }

        private void retire(Loan loan, Owner owner) {
            loan.transfer(owner, Owner.RETURNED);
            if (mode == Mode.POOLED) free.add(loan.samples);
            if (mode == Mode.PACKED) buffers.add(loan.packed);
            returned++;
        }

        synchronized void pause() {
            epoch = new Object();
            while (!queue.isEmpty()) retire(queue.remove(), Owner.QUEUE);
        }

        private synchronized Loan claim() {
            require(writer == null);
            writer = queue.remove();
            writer.transfer(Owner.QUEUE, Owner.WRITER);
            return writer;
        }

        private synchronized void settle(Loan loan) {
            require(writer == loan);
            writer = null;
            retire(loan, Owner.WRITER);
        }

        void render(Sink sink) {
            Loan loan = claim();
            try {
                int offset = 0;
                while (offset < SAMPLES && epoch == loan.epoch) {
                    int written = sink.write(loan, offset, SAMPLES - offset);
                    require(written >= 0 && written <= SAMPLES - offset && written % 2 == 0);
                    offset += written;
                }
            } finally {
                settle(loan);
            }
        }

        synchronized void checkDrained() {
            require(reader == null && writer == null && queue.isEmpty());
            require(admitted == returned);
            if (mode == Mode.POOLED) require(free.size() == SLOTS);
            if (mode == Mode.PACKED) require(buffers.size() == SLOTS);
        }
    }

    private static void expectFailure(Runnable action) {
        try {
            action.run();
        } catch (IllegalStateException expected) {
            return;
        }
        throw new AssertionError("fault accepted");
    }

    private static void boundaries(Mode mode, byte[] payload) {
        Session session = new Session(mode);
        for (int length : new int[]{0, BYTES - 1, BYTES + 1}) {
            expectFailure(() -> session.receive(new byte[length]));
            session.checkDrained();
        }
        for (int i = 0; i <= CAPACITY; i++) session.receive(payload);
        require(session.admitted - session.returned == CAPACITY);
        Loan held = session.claim();
        session.receive(payload);
        Loan reading = session.begin();
        require(session.admitted - session.returned == SLOTS);
        session.pause();
        require(session.admitted - session.returned == 2);
        session.finish(reading, true);
        session.settle(held);
        session.checkDrained();
        require(session.free.stream().distinct().count() == session.free.size());
        require(session.buffers.stream().map(ByteBuffer::array).distinct().count() == session.buffers.size());
        for (int i = 0; i < SLOTS - 1; i++) {
            session.receive(payload);
            session.settle(session.claim());
        }
        session.receive(payload);
        Loan next = session.claim();
        if (mode == Mode.POOLED) require(next.samples == held.samples);
        if (mode == Mode.PACKED) require(next.packed == held.packed);
        expectFailure(() -> held.sample(0));
        expectFailure(() -> session.settle(held));
        session.settle(next);
        session.checkDrained();
    }

    private static void writeFaults(Mode mode, byte[] payload) {
        Session session = new Session(mode);
        for (int result : new int[]{-1, 1, SAMPLES + 2}) {
            session.receive(payload);
            expectFailure(() -> session.render((loan, offset, count) -> result));
            session.checkDrained();
        }
        session.receive(payload);
        int[] calls = {0};
        expectFailure(() -> session.render((loan, offset, count) -> {
            if (offset > 0) throw new CancellationException();
            return calls[0]++ == 0 ? 0 : 2;
        }));
        require(calls[0] == 2);
        session.checkDrained();
        session.receive(payload);
        session.render((loan, offset, count) -> {
            session.pause();
            require(session.writer == loan && loan.owner == Owner.WRITER);
            return 2;
        });
        session.checkDrained();
    }

    static final class PartialWriter implements Sink {
        long checksum;

        public int write(Loan loan, int offset, int count) {
            require(loan.owner == Owner.WRITER);
            int accepted = Math.min(320, count);
            checksum += loan.sample(offset) + loan.sample(offset + accepted - 1);
            if (loan.packed != null) {
                loan.packed.position(loan.packed.position() + accepted * Short.BYTES);
                return loan.accepted(offset, accepted * Short.BYTES);
            }
            return accepted;
        }
    }

    static void replay(Session session, byte[] payload, PartialWriter sink, int blocks) {
        for (int i = 0; i < blocks; i++) {
            payload[0] = (byte)i;
            session.receive(payload);
            session.render(sink);
        }
        session.checkDrained();
    }

    /** Every signed little-endian value is also accessible to a correction reader. */
    private static void signedPcm(Mode mode, byte[] original) {
        Session session = new Session(mode);
        byte[] payload = original.clone();
        for (int base = 0; base < 65536; base += SAMPLES) {
            for (int i = 0; i < SAMPLES; i++) {
                payload[2 * i] = (byte)(base + i);
                payload[2 * i + 1] = (byte)((base + i) >>> 8);
            }
            session.receive(payload);
            Loan loan = session.claim();
            for (int i = 0; i < SAMPLES; i++) require(loan.sample(i) == (short)(base + i));
            if (loan.packed != null) {
                for (int bytes : new int[]{-1, 1, 2, BYTES + 4}) {
                    expectFailure(() -> loan.accepted(0, bytes));
                }
                require(loan.packed.position() == 0);
            }
            session.settle(loan);
        }
        session.checkDrained();
    }

    static void verify(Mode mode, byte[] payload) {
        boundaries(mode, payload);
        writeFaults(mode, payload);
        signedPcm(mode, payload);
    }
}
