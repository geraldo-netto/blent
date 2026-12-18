import com.sun.management.ThreadMXBean;
import java.lang.management.ManagementFactory;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.ShortBuffer;
import java.util.ArrayDeque;
import java.util.concurrent.CancellationException;

/**
 * T2560 host-only model of accepted 10 ms stereo input. The reader, queue and
 * synchronous writer are serialized here to isolate storage and GC costs.
 * No ART, socket, focus callback timing or Android AudioTrack is measured.
 */
public final class PcmLeaseProbe {
    private static final int SAMPLES = 960;
    private static final int BYTES = SAMPLES * Short.BYTES;
    private static final int CAPACITY = 21; // AudioBufferBudget(200)
    private static final int SLOTS = CAPACITY + 2; // reader and in-flight write
    private enum Mode { FRESH, POOLED }
    private enum Owner { READER, QUEUE, WRITER, RETURNED }

    private static void require(boolean valid) {
        if (!valid) throw new IllegalStateException("PCM loan invariant");
    }

    /** Each handoff carries the specific checkout, even after storage reuse. */
    private static final class Loan {
        private final Object epoch;
        private final short[] samples;
        private Owner owner = Owner.READER;

        Loan(Object epoch, short[] samples) {
            this.epoch = epoch;
            this.samples = samples;
        }

        void transfer(Owner expected, Owner next) {
            require(owner == expected);
            owner = next;
        }
    }

    /** Nonblocking call borrows PCM only until it returns or throws. */
    private interface Sink {
        int write(Loan loan, int offset, int count);
    }

    private static final class Session {
        private final ArrayDeque<Loan> queue = new ArrayDeque<>(CAPACITY);
        private final ArrayDeque<short[]> free = new ArrayDeque<>(SLOTS);
        private final Mode mode;
        private final byte[] staging = new byte[BYTES];
        private final ShortBuffer pcm = ByteBuffer.wrap(staging).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer();
        private volatile Object epoch = new Object();
        private Loan reader;
        private Loan writer;
        private long admitted;
        private long returned;
        private long arrays;

        Session(Mode mode) {
            this.mode = mode;
            if (mode == Mode.POOLED) {
                for (int i = 0; i < SLOTS; i++) free.add(allocate());
            }
        }

        private short[] allocate() {
            arrays++;
            return new short[SAMPLES];
        }

        private synchronized Loan begin() {
            require(reader == null);
            reader = new Loan(epoch, mode == Mode.FRESH ? allocate() : free.remove());
            admitted++;
            return reader;
        }

        void receive(byte[] payload) {
            Loan loan = begin();
            boolean complete = false;
            try {
                require(payload.length == BYTES);
                System.arraycopy(payload, 0, staging, 0, BYTES);
                pcm.clear().get(loan.samples);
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
        for (int i = 0; i < SLOTS - 1; i++) {
            session.receive(payload);
            session.settle(session.claim());
        }
        session.receive(payload);
        Loan next = session.claim();
        if (mode == Mode.POOLED) require(next.samples == held.samples);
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

    private static final class PartialWriter implements Sink {
        private long checksum;

        public int write(Loan loan, int offset, int count) {
            require(loan.owner == Owner.WRITER);
            int accepted = Math.min(320, count);
            checksum += loan.samples[offset] + loan.samples[offset + accepted - 1];
            return accepted;
        }
    }

    private static void replay(Session session, byte[] payload, PartialWriter sink, int blocks) {
        for (int i = 0; i < blocks; i++) {
            payload[0] = (byte)i;
            session.receive(payload);
            session.render(sink);
        }
        session.checkDrained();
    }

    private static void measure(Mode mode, byte[] payload) {
        var bean = (ThreadMXBean)ManagementFactory.getThreadMXBean();
        long thread = Thread.currentThread().threadId();
        Session session = new Session(mode);
        PartialWriter writer = new PartialWriter();
        replay(session, payload, writer, 100000);
        writer.checksum = 0;
        long before = session.arrays;
        System.out.println("begin");
        long bytes = bean.getThreadAllocatedBytes(thread);
        long cpu = bean.getCurrentThreadCpuTime();
        replay(session, payload, writer, 500000);
        long elapsed = bean.getCurrentThreadCpuTime() - cpu;
        long allocated = bean.getThreadAllocatedBytes(thread) - bytes;
        System.out.println("end");
        System.out.printf("%s %d %d %d %d%n", mode, session.arrays - before, allocated, elapsed, writer.checksum);
    }

    public static void main(String[] args) {
        Mode mode = Mode.valueOf(args[0]);
        byte[] payload = new byte[BYTES];
        for (int i = 0; i < BYTES; i++) payload[i] = (byte)(71 * i);
        boundaries(mode, payload);
        writeFaults(mode, payload);
        measure(mode, payload);
    }
}
