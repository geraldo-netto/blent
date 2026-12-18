import com.sun.management.ThreadMXBean;
import java.lang.management.ManagementFactory;

/** Host JVM counters for the accepted speaker PCM replay. */
public final class PcmJvm {
    private static void measure(PcmLeaseProbe.Mode mode, byte[] payload) {
        var bean = (ThreadMXBean)ManagementFactory.getThreadMXBean();
        long thread = Thread.currentThread().threadId();
        var session = new PcmLeaseProbe.Session(mode);
        var writer = new PcmLeaseProbe.PartialWriter();
        PcmLeaseProbe.replay(session, payload, writer, 100000);
        writer.checksum = 0;
        long before = session.arrays;
        long copies = session.copies;
        System.out.println("begin");
        long bytes = bean.getThreadAllocatedBytes(thread);
        long cpu = bean.getCurrentThreadCpuTime();
        PcmLeaseProbe.replay(session, payload, writer, 500000);
        long elapsed = bean.getCurrentThreadCpuTime() - cpu;
        long allocated = bean.getThreadAllocatedBytes(thread) - bytes;
        System.out.println("end");
        System.out.printf("%s %d %d %d %d %d%n", mode, session.arrays - before, allocated, elapsed, writer.checksum, session.copies - copies);
    }

    public static void main(String[] args) {
        PcmLeaseProbe.Mode mode = PcmLeaseProbe.Mode.valueOf(args[0]);
        byte[] payload = new byte[PcmLeaseProbe.BYTES];
        for (int i = 0; i < payload.length; i++) payload[i] = (byte)(71 * i);
        PcmLeaseProbe.verify(mode, payload);
        measure(mode, payload);
    }
}
