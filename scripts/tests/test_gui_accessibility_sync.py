"""T2116: AT-SPI may replace the focused editor before publishing its committed value."""
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch


@unittest.skipUnless(sys.platform == 'linux', 'Linux AT-SPI fixture')
class NumericEditorTest(unittest.TestCase):
    def test_t2116_confirmed_value_comes_from_the_current_unfocused_editor(self):
        import importlib.util
        directory = Path(__file__).resolve().parents[2] / 'gui/tests'
        spec = importlib.util.spec_from_file_location('blent_accessibility_probe', directory / 'accessibility.py')
        probe = importlib.util.module_from_spec(spec)
        with patch.object(sys, 'path', [str(directory), *sys.path]):
            spec.loader.exec_module(probe)
        stale, current, rail = Mock(), Mock(), Mock()
        stale.get_current_value.return_value = 2
        current.get_current_value.return_value = 3
        rail.get_current_value.return_value = 3
        with patch.object(probe, 'control', side_effect=[stale, rail, current, rail]), patch.object(probe, 'state', return_value=False):
            probe.wait_for_numeric_value(Mock(), 3, focused=False)
        current.get_current_value.assert_called_once_with()
