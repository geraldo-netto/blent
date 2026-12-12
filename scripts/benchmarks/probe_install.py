#!/usr/bin/env python3
"""T624: install a disposable test APK for one workload, then remove it."""
from contextlib import contextmanager
from functools import partial
import importlib.util
from pathlib import Path
import re
import hashlib
import socket
import signal
import subprocess
from android_device import Device

PROFILES = {'io.github.geraldo_netto.blent.profile', 'io.github.geraldo_netto.blent.optimized'}
PROBES = {
    'com.blent.camerabench', 'com.blent.isolationprobe', 'com.blent.workertest',
    *(f'com.blent.{kind}bench.{variant}'
      for kind in ('audio', 'capability', 'decoder') for variant in ('baseline', 'candidate')),
}
PACKAGES = PROFILES | PROBES
# T1990: the disposable manifests expose only the synthetic USB probe launcher.
PROBE_LAUNCHER = 'com.blent.AoaProbeActivity'


def validate_apk(package, report):
    identities = re.findall(r"^package: name='([^']*)'", report, re.M)
    if package not in PACKAGES or identities != [package]:
        raise ValueError('APK must match an allowlisted disposable profiling package')
    if package in PROBES:
        return
    launchers = re.findall(r"^launchable-activity: name='([^']*)'", report, re.M)
    if len(launchers) != len(re.findall(r'^launchable-activity:', report, re.M)) or set(launchers) - {PROBE_LAUNCHER}:
        raise ValueError('profiling APK may only launch the USB probe; rebuild with the profile manifest')


@contextmanager
def installed(adb, package, apk):
    if package not in PACKAGES:
        raise ValueError('refusing non-probe package')
    listed = adb('shell', 'pm', 'list', 'packages', package).splitlines()
    if any(not entry.startswith('package:') for entry in listed):
        raise ValueError('uncertain installed package inventory')
    if 'package:' + package in listed:
        raise ValueError('probe package already installed; preserving it')
    cleanup = True
    try:
        try:
            adb('install', str(apk))
        except subprocess.CalledProcessError as error:
            if 'INSTALL_FAILED_ALREADY_EXISTS' in str(error.output):
                cleanup = False
            raise
        yield
    finally:
        if cleanup:
            adb('uninstall', package)


@contextmanager
def probe(serial, package, apk, executable='adb'):
    validate_apk(package, apk_report(apk))
    key = hashlib.sha256((serial + '\0' + package).encode()).hexdigest()
    device = Device(serial, executable=executable, timeout=120)
    # Linux abstract sockets serialize these local drivers and vanish on exit.
    with socket.socket(socket.AF_UNIX) as lock:
        lock.bind('\0blent-benchmark-' + key)
        with installed(partial(device.capture, stderr=subprocess.STDOUT), package, apk):
            yield


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


@contextmanager
def interruptible():
    previous = signal.signal(signal.SIGTERM, terminate)
    try:
        yield
    finally:
        signal.signal(signal.SIGTERM, previous)


def run_workload(command):
    child = subprocess.Popen(command)
    try:
        code = child.wait()
        if code:
            raise subprocess.CalledProcessError(code, command)
    except BaseException:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
        raise


def apk_report(apk):
    verifier = Path(__file__).resolve().parents[1] / 'verify-release-apk.py'
    spec = importlib.util.spec_from_file_location('release_apk', verifier)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.output([module.build_tool('aapt2'), 'dump', 'badging', str(apk)])
