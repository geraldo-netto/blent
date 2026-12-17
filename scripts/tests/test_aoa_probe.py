"""T846: invalid native probe targets must reject before any USB operation."""
from pathlib import Path
import os
import random
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class AoaProbeTargetTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix='blent-aoa-contract-')
        cls.addClassCleanup(cls.directory.cleanup)
        root = Path(cls.directory.name)
        source = root / 'target.c'
        source.write_text('''#include "accessory.h"
#include <stdio.h>
int main(int argc,char **argv) {
    if (argc!=3) return 9;
    accessory_target target=accessory_parse_target(argv[1],argv[2]);
    printf("%u %d %u\\n",target.bus,target.count,target.ports[target.count-1]);
    return 0;
}
''')
        cls.binary = root / 'target'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-fsanitize=address,undefined',
                        '-I' + str(ROOT / 'host/accessory'), '-I' + str(ROOT / 'scripts/benchmarks/aoa'), str(source),
                        str(ROOT / 'host/accessory/contract.c'), '-o', str(cls.binary)], check=True)
        cls.echo = cls.build_echo_fixture(root)

    @classmethod
    def build_echo_fixture(cls, root):
        source = root / 'echo.c'
        source.write_text(r'''#define main benchmark_main
#include "main.c"
#undef main
#include <assert.h>
static unsigned char saved_header[24],saved_payload[65536];
static int phase,corrupt;
struct libusb_device_handle { int id; };
static struct libusb_device_handle device;
static int allocated, freed;

unsigned char *libusb_dev_mem_alloc(libusb_device_handle *owner, size_t length)
{
    assert(owner == &device && length == 65536);
    if (corrupt == 3 || (corrupt == 4 && allocated))
        return NULL;
    allocated++;
    return aligned_alloc(64, length);
}

int libusb_dev_mem_free(libusb_device_handle *owner, unsigned char *bytes, size_t length)
{
    assert(owner == &device && length == 65536);
    assert(bytes == buffers.send || bytes == buffers.receive);
    if (corrupt == 5 && !freed)
    {
        freed++;
        return -1;
    }
    free(bytes);
    freed++;
    return 0;
}

void accessory_open_selected(accessory_usb *value, accessory_target target,
                             accessory_selection selected, const accessory_identity *identity)
{ (void)value; (void)target; (void)selected; assert(identity == &probe_identity); }
void accessory_close(accessory_usb *value)
{
    assert(value == &usb && allocated == freed);
    fprintf(stderr, "closed after %d frees\n", freed);
}


static void transfer(accessory_usb *value, int receive, unsigned char *data, int length)
{
    assert(value == &usb);
    assert(receive == (phase >= 2));
    if (phase == 0 || phase == 2)
    {
        assert(length == 24);
        if (receive)
            memcpy(data, saved_header, 24);
        else
            memcpy(saved_header, data, 24);
    }
    else
    {
        assert(length > 0 && length <= 65536);
        if (receive)
            memcpy(data, saved_payload, (size_t)length);
        else
            memcpy(saved_payload, data, (size_t)length);
    }
    phase = (phase + 1) % 4;
}

void accessory_write(accessory_usb *value, unsigned char *data, int length)
{
    if (phase == 1)
        assert(data == buffers.send);
    transfer(value, 0, data, length);
}

void probe_read(accessory_usb *value, unsigned char *data, int length)
{
    if (phase == 3)
    {
        assert(data == buffers.receive);
        accessory_require(corrupt != 6, "disconnected");
        accessory_require(corrupt != 7, "timeout");
    }
    int damage = phase - 1 == corrupt;
    transfer(value, 1, data, length);
    if (damage)
        data[0] ^= 1;
}

static void golden_vector(void) {
    unsigned char bytes[24],payload[]={1,2,3};
    const unsigned char expected[]={0x42,0x41,0x4f,0x31,1,0x23,0x45,0x67,0x89,0xab,0xcd,0xef,
                                  0,0,0,0,0,0,0,3,0x55,0xbc,0x80,0x1d};
    put32(bytes,0x42414f31);put64(bytes+4,UINT64_C(0x0123456789abcdef));
    put32(bytes+12,0);put32(bytes+16,3);put32(bytes+20,(uint32_t)crc32(0,payload,3));
    assert(!memcmp(bytes,expected,24));
}
int main(int argc, char **argv)
{
    assert(argc == 3);
    corrupt = atoi(argv[1]);
    golden_vector();
    enum probe_storage mode = probe_mode(argv[2]);
    assert(atexit(cleanup) == 0);
    usb.handle = &device;
    probe_allocate(&buffers, usb.handle, mode);
    assert(buffers.send != buffers.receive);
    FILE *output = tmpfile();
    assert(output);
    for (int sequence = 0; sequence < 6; sequence++)
        frame(output, 1, sequence);
    rewind(output);
    int id, size, pinned;
    uint64_t elapsed, cpu;
    for (int sequence = 0; sequence < 6; sequence++)
    {
        assert(fscanf(output, "%d,%d,%" SCNu64 ",%" SCNu64 ",%d", &id, &size, &elapsed, &cpu, &pinned) == 5);
        assert(id == sequence && size > 0);
        assert(pinned == (mode == PROBE_DMA ? 131072 : 0));
    }
    assert(!fclose(output));
    return 0;
}
''')
        binary = root / 'echo'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-fsanitize=address,undefined',
                        '-I' + str(ROOT / 'host/accessory'), '-I' + str(ROOT / 'scripts/benchmarks/aoa'), str(source),
                        '-I' + str(ROOT / 'scripts/tests/fixtures/aoa'),
                        str(ROOT / 'scripts/benchmarks/aoa/storage.c'),
                        str(ROOT / 'host/accessory/contract.c'), '-lz', '-o', str(binary)], check=True)
        return binary

    def run_target(self, bus, path):
        return subprocess.run([self.binary, bus, path], capture_output=True, text=True, timeout=2)

    def test_t846_physical_path_boundaries(self):
        for bus, path, expected in [('1', '1', '1 1 1'), ('255', '1.2.3.4.5.6.255', '255 7 255')]:
            result = self.run_target(bus, path)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), expected)

    def test_t846_invalid_paths_reject_without_usb_dependency(self):
        for bus, path in [('0', '1'), ('256', '1'), ('-1', '1'), ('1x', '1'), ('', '1'),
                          ('1', ''), ('1', '0'), ('1', '256'), ('1', '.1'), ('1', '1.'),
                          ('1', '1..2'), ('1', '1/2'), ('1', '1.2.3.4.5.6.7.8'), ('9' * 512, '1')]:
            self.assertEqual(self.run_target(bus, path).returncode, 2, (bus, path))

    def test_t846_bounded_invalid_numeric_fuzz(self):
        randomizer = random.Random(846)
        for _ in range(128):
            invalid = str(randomizer.randrange(256, 2**64))
            self.assertEqual(self.run_target(invalid, '1').returncode, 2)
            self.assertEqual(self.run_target('1', '2.' + invalid).returncode, 2)

    def test_t846_c_wire_golden_vector_payload_boundaries_and_corruption(self):
        for corruption, expected in [('0', 0), ('1', 2), ('2', 2)]:
            for mode in ('heap', 'dma'):
                result = subprocess.run([self.echo, corruption, mode], capture_output=True, text=True)
                self.assertEqual(result.returncode, expected, result.stderr)
                frees = 2 if mode == 'dma' else 0
                self.assertIn(f'closed after {frees} frees', result.stderr)

    def test_t2510_memory_refusal_partial_start_and_device_loss(self):
        for fault, frees in [(3, 0), (4, 1), (6, 2), (7, 2)]:
            result = subprocess.run([self.echo, str(fault), 'dma'], capture_output=True, text=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(f'closed after {frees} frees', result.stderr)
        failed = subprocess.run([self.echo, '5', 'dma'], capture_output=True, text=True)
        self.assertEqual(failed.returncode, 2, failed.stderr)
        self.assertIn('memory release failed', failed.stderr)
        self.assertNotIn('closed after', failed.stderr)
        invalid = subprocess.run([self.echo, '0', 'other'], capture_output=True, text=True)
        self.assertEqual(invalid.returncode, 2, invalid.stderr)
        self.assertNotIn('closed after', invalid.stderr)


class AoaProbeEnumerationTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix='blent-aoa-enumeration-')
        cls.addClassCleanup(cls.directory.cleanup)
        cls.binary = Path(cls.directory.name) / 'enumeration'
        fixture = ROOT / 'scripts/tests/fixtures/aoa'
        adapter = ROOT / 'host/accessory'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-fsanitize=address,undefined', '-I' + str(fixture), '-I' + str(adapter),
                        str(fixture / 'enumeration.c'), str(adapter / 'accessory.c'), str(adapter / 'availability.c'),
                        str(adapter / 'contract.c'), '-o', str(cls.binary)], check=True)

    def test_t846_usb_zero_length_packets_are_bounded_read_events(self):
        fixture = ROOT / 'scripts/tests/fixtures/aoa'
        adapter = ROOT / 'host/accessory'
        binary = Path(self.directory.name) / 'bulk'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-fsanitize=address,undefined', '-I' + str(fixture), '-I' + str(adapter),
                        str(fixture / 'bulk.c'), str(ROOT / 'scripts/benchmarks/aoa/read.c'), str(adapter / 'accessory.c'), str(adapter / 'availability.c'),
                        str(adapter / 'contract.c'), '-o', str(binary)], check=True)
        for mode, expected, calls in [(1, 0, 4), (2, 2, 9), (3, 2, 1),
                                      (4, 2, 1), (5, 2, 1), (6, 2, 0), (7, 2, 0), (8, 2, 1), (9, 0, 2)]:
            result = subprocess.run([binary, str(mode)], capture_output=True, text=True, timeout=2)
            self.assertEqual(result.returncode, expected, result.stderr)
            self.assertIn(f'calls={calls}', result.stderr)

    def run_probe(self, error, persistent=0, strict=0, absent=0):
        return subprocess.run([self.binary, str(error), str(persistent), str(strict), str(absent)],
                              capture_output=True, text=True, timeout=2)

    def test_t1225_transient_io_during_mode_switch_recovers(self):
        for absent in [0, 1]:
            with self.subTest(absent=absent):
                result = self.run_probe(-1, absent=absent)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f'attempts=3 sleeps={2 + absent}', result.stderr)

    def test_t846_transient_access_and_disappearance_recover(self):
        for error in [-3, -4]:
            for absent in [0, 1]:
                result = self.run_probe(error, absent=absent)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f'attempts=3 sleeps={2 + absent}', result.stderr)

    def test_t879_replaced_selection_never_sends_control_transfers(self):
        for changed in [1, 2, 3]:
            result = subprocess.run([self.binary, '0', '0', '0', '0', str(changed)],
                                    capture_output=True, text=True, timeout=2)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn('controls=0', result.stderr)

    def test_t854_production_metadata_matches_android_filter(self):
        import xml.etree.ElementTree as ET
        result = subprocess.run([self.binary, '0', '0', '0', '0', '4'],
                                capture_output=True, text=True, timeout=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        profile = ET.parse(ROOT / 'android/app/src/main/res/xml/accessory_filter.xml').getroot()[0].attrib
        for index, field in [(0, 'manufacturer'), (1, 'model'), (3, 'version')]:
            self.assertIn(f'metadata[{index}]={profile[field]}\n', result.stderr)
        self.assertIn('metadata[2]=Blent USB connection\n', result.stderr)
        self.assertIn('approve Blent on tablet.', result.stderr)
        prototype = self.run_probe(0)
        self.assertEqual(prototype.returncode, 0, prototype.stderr)
        self.assertIn('metadata[1]=Blent USB Probe\n', prototype.stderr)

    def test_t879_exact_selection_allows_expected_reenumeration(self):
        result = subprocess.run([self.binary, '0', '0', '0', '0', '4'],
                                capture_output=True, text=True, timeout=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('controls=8', result.stderr)

    def test_t846_persistent_open_error_is_bounded(self):
        for error in [-3, -4]:
            result = self.run_probe(error, persistent=1)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn('attempts=101 sleeps=100', result.stderr)
            self.assertIn(f'USB open error {error}', result.stderr)

    def test_t1225_persistent_io_remains_bounded(self):
        result = self.run_probe(-1, persistent=1)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn('attempts=101 sleeps=100', result.stderr)
        self.assertIn('USB open error -1', result.stderr)

    def test_t1225_other_open_errors_fail_without_retries(self):
        for error in range(-12, 2):
            if error in (0, -1, -3, -4):
                continue
            with self.subTest(error=error):
                result = self.run_probe(error)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn('attempts=2 sleeps=1', result.stderr)

    def test_t846_initial_open_and_nontransient_errors_remain_strict(self):
        for error in [-3, -4, -1]:
            result = self.run_probe(error, strict=1)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn('attempts=1 sleeps=0', result.stderr)
        result = self.run_probe(-2)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn('attempts=2 sleeps=1', result.stderr)


class AccessoryStreamTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix='blent-accessory-stream-')
        cls.addClassCleanup(cls.directory.cleanup)
        cls.binary = Path(cls.directory.name) / 'stream'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-fsanitize=address,undefined',
                        '-I' + str(ROOT / 'scripts/tests/fixtures/aoa'),
                        '-I' + str(ROOT / 'host/accessory'),
                        str(ROOT / 'scripts/tests/fixtures/aoa/stream_fixture.c'),
                        str(ROOT / 'host/accessory/contract.c'), '-pthread', '-o', str(cls.binary)], check=True)

    def test_t1614_simultaneous_stream_failures_skip_exit_handlers(self):
        binary = Path(self.directory.name) / 'simultaneous-failure'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-fsanitize=address,undefined',
                        '-I' + str(ROOT / 'scripts/tests/fixtures/aoa'),
                        '-I' + str(ROOT / 'host/accessory'),
                        str(ROOT / 'scripts/tests/fixtures/aoa/simultaneous_failure.c'),
                        str(ROOT / 'host/accessory/contract.c'), '-pthread', '-o', str(binary)], check=True)
        for _ in range(16):
            result = subprocess.run([binary], capture_output=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(b'USB probe failed:', result.stderr)
            self.assertNotIn(b'T1614_UNSAFE_EXIT_HANDLER', result.stderr)

    def test_t1612_stream_rejects_unselected_target_before_locking(self):
        with tempfile.TemporaryDirectory() as runtime:
            result = subprocess.run([self.binary, '26'], capture_output=True,
                                    env=dict(os.environ, BLENT_USB_RUNTIME_DIR=runtime))
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(b'usage:', result.stderr)
            self.assertEqual(list(Path(runtime).iterdir()), [])

    def test_t876_inventory_dispatch_does_not_enter_usb_streaming(self):
        result = subprocess.run([self.binary, '24'], capture_output=True, timeout=3,
                                    env=dict(os.environ, BLENT_USB_RUNTIME_DIR=self.directory.name))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_t879_stream_entry_preserves_selected_descriptor_arguments(self):
        result = subprocess.run([self.binary, '25'], capture_output=True, timeout=3,
                                    env=dict(os.environ, BLENT_USB_RUNTIME_DIR=self.directory.name))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_t846_packet_aligned_usb_writes_terminate_pending_device_read(self):
        for scenario in range(15, 24):
            result = subprocess.run([self.binary, str(scenario)], capture_output=True, timeout=3,
                                    env=dict(os.environ, BLENT_USB_RUNTIME_DIR=self.directory.name))
            expected = 0 if scenario in (15, 18, 19) else 2
            self.assertEqual(result.returncode, expected, (scenario, result.stderr.decode()))

    def test_t846_usb_duplex_bounds_timeouts_partial_io_and_process_retirement(self):
        for scenario in range(15):
            expected = 2 if scenario in (3, 4, 5, 6, 8, 9, 10, 12, 14) else 0
            result = subprocess.run([self.binary, str(scenario)], capture_output=True, timeout=3,
                                    env=dict(os.environ, BLENT_USB_RUNTIME_DIR=self.directory.name))
            self.assertEqual(result.returncode, expected, (scenario, result.stderr.decode()))


if __name__ == '__main__':
    unittest.main()
