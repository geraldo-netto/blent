import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Debug;
import android.os.SystemClock;

/** Disposable emulator driver. Never probes devices or changes global audio policy. */
public final class PcmArt {
    private static long stat(String name) {
        return Long.parseLong(Debug.getRuntimeStat("art.gc." + name));
    }

    private static final class NativeSink implements PcmLeaseProbe.Sink {
        private final AudioTrack track;
        private long deadline;
        private int zero;
        private int partial;
        private int samples;

        NativeSink(AudioTrack track) {
            this.track = track;
        }

        public int write(PcmLeaseProbe.Loan loan, int offset, int count) {
            PcmLeaseProbe.require(SystemClock.elapsedRealtime() < deadline);
            int accepted = loan.packed == null
                ? track.write(loan.samples, offset, count, AudioTrack.WRITE_NON_BLOCKING)
                : loan.accepted(offset, track.write(loan.packed, count * Short.BYTES, AudioTrack.WRITE_NON_BLOCKING));
            samples += accepted;
            if (accepted == 0) {
                zero++;
                SystemClock.sleep(2);
            } else if (accepted < count) {
                partial++;
            }
            return accepted;
        }
    }

    private static AudioTrack open() {
        int stereo = AudioFormat.CHANNEL_OUT_STEREO;
        int pcm = AudioFormat.ENCODING_PCM_16BIT;
        int minimum = AudioTrack.getMinBufferSize(48000, stereo, pcm);
        PcmLeaseProbe.require(minimum > 0);
        AudioFormat format = new AudioFormat.Builder().setSampleRate(48000)
            .setEncoding(pcm).setChannelMask(stereo).build();
        AudioAttributes attributes = new AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build();
        return new AudioTrack.Builder().setAudioAttributes(attributes).setAudioFormat(format)
            .setTransferMode(AudioTrack.MODE_STREAM).setBufferSizeInBytes(Math.max(minimum, 7680)).build();
    }

    private static void track(PcmLeaseProbe.Mode mode, byte[] payload) {
        AudioTrack output = open();
        try {
            PcmLeaseProbe.require(output.setVolume(0f) == AudioTrack.SUCCESS);
            output.play();
            NativeSink sink = new NativeSink(output);
            var session = new PcmLeaseProbe.Session(mode);
            long start = Debug.threadCpuTimeNanos();
            for (int i = 0; i < 150; i++) {
                session.receive(payload);
                sink.deadline = SystemClock.elapsedRealtime() + 250;
                session.render(sink);
            }
            long cpu = Debug.threadCpuTimeNanos() - start;
            session.checkDrained();
            PcmLeaseProbe.require(sink.samples == 150 * PcmLeaseProbe.SAMPLES);
            System.out.printf("track %s %d %d %d %d %d %d%n", mode, sink.samples, sink.zero,
                sink.partial, session.arrays, session.copies, cpu);
        } finally {
            output.release();
        }
    }

    private static void storage(PcmLeaseProbe.Mode mode, byte[] payload) {
        var session = new PcmLeaseProbe.Session(mode);
        var sink = new PcmLeaseProbe.PartialWriter();
        PcmLeaseProbe.replay(session, payload, sink, 10000);
        sink.checksum = 0;
        long allocated = stat("bytes-allocated");
        long count = stat("blocking-gc-count");
        long blocked = stat("blocking-gc-time");
        long started = Debug.threadCpuTimeNanos();
        PcmLeaseProbe.replay(session, payload, sink, 50000);
        long cpu = Debug.threadCpuTimeNanos() - started;
        long used = stat("bytes-allocated") - allocated;
        long collections = stat("blocking-gc-count") - count;
        long time = stat("blocking-gc-time") - blocked;
        System.out.printf("storage %s %d %d %d %d %d%n", mode, used, collections, time, cpu, sink.checksum);
    }

    public static void main(String[] args) {
        var mode = PcmLeaseProbe.Mode.valueOf(args[0]);
        byte[] payload = new byte[PcmLeaseProbe.BYTES];
        for (int i = 0; i < payload.length; i++) payload[i] = (byte)(71 * i);
        PcmLeaseProbe.verify(mode, payload);
        storage(mode, payload);
        track(mode, payload);
        // app_process retains platform service threads after main returns.
        System.out.flush();
        System.exit(0);
    }
}
