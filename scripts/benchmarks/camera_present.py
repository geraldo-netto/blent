"""X11 Present completion timestamps on the isolated preview drawable."""
import ctypes as c
import statistics
import struct
import subprocess


class Present:
    def __init__(self):
        self.x = c.CDLL('libxcb.so.1')
        self.x.xcb_connect.restype = c.c_void_p
        self.x.xcb_poll_for_event.restype = c.c_void_p
        self.link = c.c_void_p(self.x.xcb_connect(None, None))
        self.ust = []

    def watch(self, title=b'"Synthetic preview"'):
        tree = subprocess.check_output(['xwininfo', '-root', '-tree'])
        window, = [int(line.split()[0], 16) for line in tree.splitlines()
                   if title in line]
        present = c.CDLL('libxcb-present.so.0')
        present.xcb_present_query_version(self.link, 1, 0)
        present.xcb_present_select_input(self.link, self.x.xcb_generate_id(self.link), window, 2)
        self.x.xcb_flush(self.link)

    def poll(self):
        while event := self.x.xcb_poll_for_event(self.link):
            data = c.string_at(event, 32)
            c.CDLL(None).free(c.c_void_p(event))
            if data[0] == 35 and struct.unpack_from('=H', data, 8)[0] == 1 and data[10] == 0:
                self.ust.append(struct.unpack_from('=Q', data, 24)[0])

    def finish(self):
        self.poll()
        self.x.xcb_disconnect(self.link)
        return sorted(set(self.ust))

    def report(self, starts):
        timestamps = self.finish()
        # Multiple swaps per repaint. Report time to the next drawable completion
        # separately from egui's ID-matched framebuffer response.
        ages = [next((t - start)/1000 for t in timestamps if t >= start)
                for start in starts if timestamps and start <= timestamps[-1]]
        print('Present swaps', len(timestamps), 'matched windows', len(ages))
        if ages:
            print('next completion ms p50/p95', statistics.median(ages),
                  statistics.quantiles(ages, n=20)[18])
