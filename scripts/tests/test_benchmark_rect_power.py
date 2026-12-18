"""T419: battery-current sign, clocks and observation coverage are evidence contracts."""
from contextlib import closing
import importlib.util
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1] / 'benchmarks'
sys.path.insert(0, str(ROOT))


def load_benchmark(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), ROOT / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


POWER = load_benchmark('rect-power-report')
RUN = load_benchmark('rect-power')


class RectanglePowerTests(unittest.TestCase):
    def test_t419_missing_or_invalid_counters_cannot_become_zero_consumption(self):
        row = self.samples()[0]
        names = {name for name in row if name.startswith('batt.')}
        POWER.validate_counters(row, names)
        for changed in [dict(row, **{'batt.current_ua': float('nan')}),
                        dict(row, **{'batt.charge_uah': -1}),
                        {'batt.current_ua': 0}]:
            with self.assertRaises(ValueError):
                POWER.validate_counters(changed, names)

    def samples(self, current=-360_000):
        return [dict(ts=i * 5_000_000_000, **{'batt.current_ua': current,
                     'batt.charge_uah': 100_000 - i * 500, 'batt.voltage_uv': 4_000_000,
                     'batt.capacity_pct': 50}) for i in range(4)]

    def query_samples(self, samples, extra=()):
        names = [name for name in self.samples()[0] if name != 'ts']
        identifiers = dict(zip(names, range(len(names))))
        tracks = [(index, name) for name, index in identifiers.items()]
        rows = [(row['ts'] + 1000, identifiers[name], value)
                for row in samples for name, value in row.items() if name != 'ts']
        for index, (timestamp, name, value) in enumerate(extra, len(names)):
            tracks.append((index, name))
            rows.append((timestamp + 1000, index, value))
        with closing(sqlite3.connect(':memory:')) as trace:
            trace.row_factory = sqlite3.Row
            trace.executescript("""
                CREATE TABLE stats(name, severity, value);
                CREATE TABLE clock_snapshot(ts, clock_value, clock_name);
                INSERT INTO clock_snapshot VALUES(1000, 0, 'MONOTONIC');
                CREATE TABLE counter_track(id, name);
                CREATE TABLE counter(ts, track_id, value);
                """)
            trace.executemany('INSERT INTO counter_track VALUES(?, ?)', tracks)
            trace.executemany('INSERT INTO counter VALUES(?, ?, ?)', rows)
            query = lambda _processor, _trace, sql: [dict(row) for row in trace.execute(sql)]
            with patch.object(POWER, 'query', side_effect=query):
                return POWER.counters('fixture', 'trace')

    def test_t2454_unrelated_tracks_never_enter_battery_sample_grouping(self):
        samples = self.samples()
        mixed = self.query_samples(samples, [(1_000_000_000, 'gpu.load', 88), (0, 'gpu.clock', 1000)])
        self.assertEqual(mixed, samples)
        self.assertEqual(POWER.battery_summary(mixed, 0, 15_000_000_000),
                         POWER.battery_summary(samples, 0, 15_000_000_000))

    def test_t2454_duplicate_counter_tracks_must_agree_at_each_timestamp(self):
        samples = self.samples()
        name = 'batt.current_ua'
        self.assertEqual(self.query_samples(samples, [(0, name, samples[0][name])]), samples)
        with self.assertRaisesRegex(ValueError, 'conflicting battery property batt.current_ua'):
            self.query_samples(samples, [(0, name, 12)])

    def test_t2454_incomplete_battery_timestamp_still_rejects_the_trace(self):
        samples = self.samples()
        samples[0].pop('batt.voltage_uv')
        with self.assertRaisesRegex(ValueError, 'missing battery property'):
            self.query_samples(samples, [(0, 'unrelated voltage', 4_000_000)])

    def test_t419_signed_flow_keeps_discharge_negative(self):
        row = POWER.battery_summary(self.samples(), 0, 15_000_000_000)
        self.assertEqual(row['mean_current_ma'], -360)
        self.assertEqual(row['integrated_net_charge_mah'], -1.5)
        self.assertEqual(row['gauge_net_charge_mah'], -1.5)
        charged = POWER.battery_summary(self.samples(360_000), 0, 15_000_000_000)
        self.assertEqual(charged['integrated_net_charge_mah'], 1.5)

    def test_t419_missing_or_repeated_time_is_not_interpolated_as_a_good_run(self):
        samples = self.samples()
        with self.assertRaises(ValueError):
            POWER.battery_summary(samples[1:], 0, 25_000_000_000)
        with self.assertRaises(ValueError):
            POWER.battery_summary([samples[0], samples[2], samples[3]], 0, 15_000_000_000)
        with self.assertRaises(ValueError):
            POWER.integrate([0, 0], [1, 2])

    def test_t2455_replay_duration_rejects_unreportable_values_before_device_work(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for duration in ('-1', '0', '1', '44', '601'):
                output = root / duration
                args = ['power', '--serial', 'fixture', '--fixtures', directory, '--provenance', directory,
                        '--output', str(output), '--seconds', duration]
                with self.subTest(duration=duration):
                    with patch.object(sys, 'argv', args), patch.object(sys, 'stderr'), \
                            patch.object(RUN, 'Device') as device, patch.object(RUN, 'case') as replay:
                        with self.assertRaises(SystemExit) as failure:
                            RUN.main()
                    self.assertEqual(failure.exception.code, 2)
                    self.assertFalse(output.exists())
                    device.assert_not_called()
                    replay.assert_not_called()

    def test_t2455_reportable_duration_boundaries_keep_battery_polling_and_configured_time(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for duration in (45, 600):
                output = root / str(duration)
                args = ['power', '--serial', 'fixture', '--fixtures', directory, '--provenance', directory,
                        '--output', str(output), '--seconds', str(duration)]
                with self.subTest(duration=duration), patch.object(sys, 'argv', args), \
                        patch.object(RUN, 'Device') as device, patch.object(RUN, 'case') as replay:
                    RUN.main()
                device.assert_called_once_with('fixture')
                self.assertEqual(replay.call_count, len(RUN.CASES) * 2)
                self.assertIn(f'duration_ms: {(duration + 90) * 1000}', RUN.power_config(duration))
                self.assertIn('battery_poll_ms: 5000', RUN.power_config(duration))

    def test_t419_charge_counter_quantization_is_retained(self):
        samples = self.samples()
        for sample in samples:
            sample['batt.charge_uah'] = 99_900
        row = POWER.battery_summary(samples, 0, 15_000_000_000)
        self.assertEqual(row['gauge_net_charge_mah'], 0)
        self.assertNotEqual(row['integrated_net_charge_mah'], 0)
        self.assertEqual(row['nonzero_gauge_steps_uah'], [])


if __name__ == '__main__':
    unittest.main()
