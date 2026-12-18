"""Serial-bound ADB commands and evidence collection for Android benchmarks."""
import hashlib
import json
import re
import subprocess
import time

BLENT_PACKAGE = 'io.github.geraldo_netto.blent'
BLENT_ACTIVITY = BLENT_PACKAGE + '/com.blent.MainActivity'
PROFILE_PACKAGE = BLENT_PACKAGE + '.profile'


class Device:
    def __init__(self, serial, *, timeout=30, executable='adb'):
        if not serial:
            raise ValueError('an explicit ADB serial is required')
        self.serial = serial
        self.timeout = timeout
        self.executable = str(executable)

    def command(self, *parts):
        return [self.executable, '-s', self.serial, *parts]

    def run(self, *parts, timeout=None, check=True, **options):
        return subprocess.run(self.command(*parts), timeout=self.timeout if timeout is None else timeout,
                              check=check, **options)

    def capture(self, *parts, text=True, **options):
        return self.run(*parts, stdout=subprocess.PIPE, text=text, **options).stdout

    def version(self):
        return subprocess.check_output([self.executable, 'version'], text=True, timeout=self.timeout)

    def fingerprint(self):
        return self.capture('shell', 'getprop', 'ro.build.fingerprint').strip()

    def apk_sha256(self, package):
        paths = self.capture('shell', 'pm', 'path', package).splitlines()
        if len(paths) != 1 or not paths[0].startswith('package:/'):
            raise ValueError('expected one installed APK for ' + package)
        return self.sha256('shell', paths[0].removeprefix('package:'))

    def sha256(self, *remote):
        *prefix, path = remote
        values = self.capture(*prefix, 'sha256sum', path).split()
        if not values or not re.fullmatch('[a-f0-9]{64}', values[0]):
            raise ValueError('invalid SHA-256 for ' + path)
        return values[0]

    def upload(self, package, source, target):
        with source.open('rb') as data:
            expected = hashlib.file_digest(data, 'sha256').hexdigest()
            data.seek(0)
            self.run('shell', '-T', 'run-as', package, 'tee', target, stdin=data, stdout=subprocess.DEVNULL)
        if self.sha256('shell', 'run-as', package, target) != expected:
            raise RuntimeError('fixture transfer hash mismatch')
        return expected

    def require_foreground(self, activity=BLENT_ACTIVITY):
        lines = self.capture('shell', 'dumpsys', 'activity', 'activities').splitlines()
        top = [line.partition('topResumedActivity=')[2].split() for line in lines if 'topResumedActivity=' in line]
        if len(top) != 1 or activity not in top[0]:
            raise RuntimeError('Blent is not foreground; do not interrupt another app')

    def battery(self):
        return self.capture('shell', 'dumpsys', 'battery')

    def thermal(self):
        return self.capture('shell', 'dumpsys', 'thermalservice')

    def launch(self, folder, *parts, name='launch.txt'):
        output = self.capture('shell', 'am', 'start', *parts)
        (folder / name).write_text(output)
        if 'Status: ok' not in output:
            raise RuntimeError(f'activity launch failed: {output}')

    def read_json(self, package, path, *, transport=('shell',), timeout=10, partial=False):
        result = self.run(*transport, 'run-as', package, 'cat', path,
                          check=False, capture_output=True, timeout=timeout)
        if result.returncode:
            return None
        try:
            return json.loads(result.stdout)
        except json.JSONDecodeError:
            if not partial:
                raise
            return None

    def wait_json(self, package, path, *, seconds, interval, message, accepts=None, timeout=10, **options):
        read_timeout = self.timeout if timeout is None else timeout
        deadline = time.monotonic() + seconds
        while (remaining := deadline - time.monotonic()) > 0:
            budget = remaining if read_timeout is None else min(read_timeout, remaining)
            result = self.read_json(package, path, timeout=budget, **options)
            if time.monotonic() >= deadline:
                break
            accepted = result is not None and (accepts is None or accepts(result))
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            if accepted:
                return result
            time.sleep(min(interval, remaining))
        raise TimeoutError(message)
