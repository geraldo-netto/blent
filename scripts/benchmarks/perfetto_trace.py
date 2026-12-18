"""Capture one named Perfetto session through its original shell-v2 command."""
from contextlib import contextmanager
import io
import json
import math
import os
import select
import subprocess
import time
from uuid import uuid4

import profile_process as owned
from perfetto_service_state import trace_started

TRACE_BUFFER_KIB = 4096
MAX_TRACE_BYTES = 2 * TRACE_BUFFER_KIB * 1024
MAX_QUERY_BYTES = 1024 * 1024
READY_SECONDS = 10
QUERY_SECONDS = 3
FLUSH_GRACE_SECONDS = 15


def poll_output(poller, deadline):
    if deadline is None:
        return bool(poller.poll(0))
    millis = math.ceil((deadline - time.monotonic()) * 1000)
    if millis <= 0 or not poller.poll(millis):
        raise TimeoutError('timed out waiting for original Perfetto stdout')
    return True


def drain(process, output, capacity, deadline):
    fd = process.stdout.fileno()
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    remaining = capacity
    while poll_output(poller, deadline):
        chunk = os.read(fd, min(65536, remaining + 1))
        if not chunk:
            break
        if len(chunk) > remaining:
            output.write(chunk[:remaining])
            raise ValueError('Perfetto output exceeds its byte grant')
        output.write(chunk)
        remaining -= len(chunk)
    return capacity - remaining


def require_success(process, deadline):
    status = process.wait(timeout=max(0, deadline - time.monotonic()))
    if status:
        raise subprocess.CalledProcessError(status, process.args)


def query_started(device, name, deadline):
    deadline = min(deadline, time.monotonic() + QUERY_SECONDS)
    command = device.command('shell', '-T', 'perfetto', '--query-raw')
    process = owned.start(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    try:
        output = io.BytesIO()
        drain(process, output, MAX_QUERY_BYTES, deadline)
        require_success(process, deadline)
        return trace_started(output.getbuffer(), name)
    finally:
        owned.close(process)


def await_readiness(device, process, name, deadline):
    while time.monotonic() < deadline:
        if process.poll() is not None:
            break
        if query_started(device, name, deadline):
            return
        time.sleep(min(.05, max(0, deadline - time.monotonic())))
    raise RuntimeError('original Perfetto command ended or timed out before session readiness')


def require_shell_v2(device):
    features = device.capture('features', timeout=QUERY_SECONDS).replace(',', ' ').split()
    if 'shell_v2' not in features:
        raise RuntimeError('Perfetto capture requires the ADB shell_v2 feature')


def finish_trace(process, output, deadline):
    size = drain(process, output, MAX_TRACE_BYTES, deadline)
    require_success(process, deadline)
    if not size:
        raise ValueError('original Perfetto command returned an empty trace')


def preserve_available_output(process, output, error):
    try:
        remaining = MAX_TRACE_BYTES - output.tell()
        if remaining:
            drain(process, output, remaining, deadline=None)
    except (OSError, ValueError) as partial_error:
        error.add_note(f'Perfetto partial output: {partial_error}')


@contextmanager
def ready_process(device, config_path, command, name, start, output):
    with config_path.open('rb') as input_config:
        process = owned.start(command, stdin=input_config, stdout=subprocess.PIPE)
    try:
        await_readiness(device, process, name, start + READY_SECONDS)
        yield process
    except BaseException as error:
        preserve_available_output(process, output, error)
        raise
    finally:
        owned.close(process)


@contextmanager
def record_capture_failure(folder, name):
    try:
        yield
    except BaseException as error:
        details = {'session': name, 'error_type': type(error).__name__, 'error': str(error),
                   'returncode': getattr(error, 'returncode', None),
                   'notes': getattr(error, '__notes__', ())}
        try:
            (folder / 'trace-failure.json').write_text(json.dumps(details) + '\n')
        except OSError as write_error:
            error.add_note(f'Could not retain Perfetto capture failure: {write_error}')
        raise


def prepare_capture(folder, name, duration_seconds, config, command):
    config_path = folder / 'power.pbtxt'
    config_path.write_text(config + f'unique_session_name: "{name}"\n')
    (folder / 'trace-start.json').write_text(json.dumps({
        'session': name, 'duration_seconds': duration_seconds, 'command': command,
        'max_trace_bytes': MAX_TRACE_BYTES,
    }) + '\n')
    return config_path


@contextmanager
def capture(device, folder, duration_seconds, config):
    require_shell_v2(device)
    name = 'blent-power-' + uuid4().hex
    command = device.command('shell', '-T', 'perfetto', '--txt', '-c', '-', '-o', '-')
    with record_capture_failure(folder, name):
        config_path = prepare_capture(folder, name, duration_seconds, config, command)
        partial = folder / 'power.pftrace.partial'
        with partial.open('xb') as output:
            start = time.monotonic()
            with ready_process(device, config_path, command, name, start, output) as process:
                yield
                earliest_expiry = start + duration_seconds
                if not query_started(device, name, earliest_expiry):
                    raise RuntimeError('original Perfetto session stopped before replay completion')
                finish_trace(process, output, earliest_expiry + READY_SECONDS + FLUSH_GRACE_SECONDS)
        os.link(partial, folder / 'power.pftrace')
        partial.unlink()
