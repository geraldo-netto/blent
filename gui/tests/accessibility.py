"""T1796: qualify native Orca speech and AT-SPI controls on a private Linux desktop."""
from contextlib import ExitStack
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

import gi
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi, GLib
from Xlib import X, XK, display
from Xlib.ext import xtest

import placement_manager
import process_exit


def walk(node):
    yield node
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child is not None:
            yield from walk(child)


def wait_for(probe, description):
    # Startup, D-Bus and window-manager updates arrive asynchronously.
    deadline = time.monotonic() + 30
    last_error = None
    while time.monotonic() < deadline:
        try:
            result = probe()
            if result:
                return result
        except GLib.Error as error:
            # Eframe can retire an object or miss a bus reply while changing pages.
            last_error = error
        time.sleep(0.025)
    raise AssertionError(f'T1796 timed out waiting for {description}') from last_error


def application(pid):
    desktop = Atspi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if app.get_process_id() == pid:
            return app
    return None


def control(app, role, name):
    return next((n for n in walk(app) if n.get_role() == role and n.get_name() == name), None)


def click(app, name, role=Atspi.Role.PUSH_BUTTON):
    node = wait_for(lambda: control(app, role, name), name)
    assert node.do_action(0), f'T1796 inaccessible action for {name}'


def state(node, flag):
    return node.get_state_set().contains(flag)


def key(connection, name):
    code = connection.keysym_to_keycode(XK.string_to_keysym(name))
    xtest.fake_input(connection, X.KeyPress, code)
    xtest.fake_input(connection, X.KeyRelease, code)
    connection.sync()


def choices(app):
    return {n.get_name(): n.get_description() for n in walk(app)
            if n.get_role() == Atspi.Role.COMBO_BOX}


def spoken_choice(log, name, value):
    # T2884: Orca can change voices within a single control announcement.
    output = re.compile(r"^.* - SPEECH OUTPUT: '(.*)'(?: \{| None|$)", re.MULTILINE)
    for call in log.read_text().split(' - SPEECH: Speak ')[1:]:
        announcement = ' '.join(output.findall(call))
        if f'{name} combo box' in announcement and value in announcement:
            return True
    return False


def check_video(app, connection, log):
    click(app, 'Settings')
    click(app, 'Video')
    wait_for(lambda: control(app, Atspi.Role.LABEL, 'Frame rate'), 'Video page')
    expected = {'Encoder': 'Automatic (measure compatible encoders)',
                'Encoding GPU': 'Automatic / existing device setting', 'Frame rate': '60 fps'}
    actual = choices(app)
    assert actual == expected, f'T1796 Video native choices {actual!r}'
    encoder = control(app, Atspi.Role.COMBO_BOX, 'Encoder')
    assert encoder.grab_focus()
    for name, current in expected.items():
        node = control(app, Atspi.Role.COMBO_BOX, name)
        if name != 'Encoder':
            key(connection, 'Tab')
        wait_for(lambda: state(node, Atspi.StateType.FOCUSED), f'keyboard focus on {name}')
        wait_for(lambda: spoken_choice(log, name, current), f'Orca name, role and selected value for {name}')
    # Select a different FPS through the real popup. Its spoken value must follow.
    key(connection, 'Return')
    option = wait_for(lambda: control(app, Atspi.Role.PUSH_BUTTON, '30 fps'), '30 fps option')
    assert option.grab_focus()
    wait_for(lambda: state(option, Atspi.StateType.FOCUSED), 'focus on 30 fps option')
    key(connection, 'Return')
    wait_for(lambda: choices(app).get('Frame rate') == '30 fps', 'updated FPS value')
    print('T1796 Orca spoke all three Video labels and current choices; keyboard selected 30 fps.')


def check_camera(app, connection):
    click(app, 'Cameras')
    click(app, 'Manual tuning')
    click(app, 'Tablet image adjustments')
    wait_for(lambda: control(app, Atspi.Role.LABEL, 'Start the camera to discover supported controls.'),
             'tablet capability guidance')
    click(app, 'Advanced camera settings')
    wait_for(lambda: control(app, Atspi.Role.SLIDER, 'Camera bitrate floor'), 'advanced controls')
    expected = {'Camera resolution': '720p (1280 × 720)', 'Rotate clockwise': '0°'}
    actual = choices(app)
    assert actual == expected, f'T1796 Camera native choices {actual!r}'
    for name in ('Settings', 'Cameras'):
        assert state(control(app, Atspi.Role.PUSH_BUTTON, name), Atspi.StateType.SELECTED)
    assert not state(control(app, Atspi.Role.PUSH_BUTTON, 'Tablets'), Atspi.StateType.SELECTED)
    check_numeric_editors(app, connection)
    click(app, 'Off')
    click(app, 'Reduce bitrate when the route falls behind', Atspi.Role.CHECK_BOX)
    check_sliders(app)
    print('T1796 Camera exposed both choices, six slider values, both disabled reasons and Settings/Cameras selection.')


def check_numeric_editors(app, connection):
    # T1876: browsing a slider and its numeric editor must work before either gets focus.
    rails = {n.get_name(): n for n in walk(app) if n.get_role() == Atspi.Role.SLIDER}
    editors = {n.get_name(): n for n in walk(app) if n.get_role() == Atspi.Role.SPIN_BUTTON}
    assert set(editors) == set(rails), f'T1876 numeric editor names {set(editors)!r} vs {set(rails)!r}'
    for name, editor in editors.items():
        assert editor.get_description() == rails[name].get_description(), name
        assert editor.get_current_value() == rails[name].get_current_value(), name
    editor = editors['Image processing threads']
    assert editor.grab_focus()
    wait_for_numeric_value(app, 2, focused=True)
    key(connection, 'Up')
    wait_for_numeric_value(app, 3, focused=True)
    key(connection, 'Down')
    wait_for_numeric_value(app, 2, focused=True)
    modifier = connection.keysym_to_keycode(XK.string_to_keysym('Control_L'))
    xtest.fake_input(connection, X.KeyPress, modifier)
    key(connection, 'a')
    xtest.fake_input(connection, X.KeyRelease, modifier)
    key(connection, '3')
    wait_for_numeric_value(app, 3, focused=True)
    key(connection, 'Return')
    wait_for_numeric_value(app, 3, focused=False)


def wait_for_numeric_value(app, value, *, focused):
    # Editing can replace the accessible object. Sample the live editor and rail
    # together before sending another key to the asynchronous desktop.
    name = 'Image processing threads'
    last = None

    def settled():
        nonlocal last
        editor = control(app, Atspi.Role.SPIN_BUTTON, name)
        rail = control(app, Atspi.Role.SLIDER, name)
        if editor is None or rail is None:
            return False
        last = (state(editor, Atspi.StateType.FOCUSED), editor.get_current_value(), rail.get_current_value())
        return last == (focused, value, value)

    try:
        wait_for(settled, f'T2116 {name}, focus={focused}, value={value}')
    except AssertionError as error:
        raise AssertionError(f'{error}; last editor focus, editor value, slider value: {last}') from error


def check_sliders(app):
    reasons = {'Shadow strength': 'Choose Auto or Manual shadow correction to adjust strength.',
               'Camera bitrate floor': 'Enable adaptive camera bitrate to adjust its floor.'}
    expected = {'Shadow strength': 40, 'Image processing threads': 3, 'Frame rate': 30,
                'Camera bitrate ceiling': 3000, 'Camera bitrate floor': 1000, 'Freshness budget': 150}
    for name, value in expected.items():
        slider = control(app, Atspi.Role.SLIDER, name)
        assert slider.get_current_value() == value and slider.get_description(), name
        enabled = name not in reasons
        wait_for(lambda: state(slider, Atspi.StateType.ENABLED) == enabled, name)
        assert state(slider, Atspi.StateType.SENSITIVE) == enabled, name
        if not enabled:
            editor = control(app, Atspi.Role.SPIN_BUTTON, name)
            assert not state(editor, Atspi.StateType.ENABLED), name
            assert slider.get_description() == editor.get_description() == reasons[name], name


def owned_process(stack, command, env):
    child = subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    stack.callback(child.wait)
    stack.callback(child.terminate)
    return child


def focus_window(pid, env):
    def owned_window():
        lines = subprocess.check_output(['wmctrl', '-lp'], env=env, text=True).splitlines()
        return next((line.split()[0] for line in lines if line.split()[2] == str(pid)), None)
    window = wait_for(owned_window, 'GUI window')
    subprocess.run(['wmctrl', '-ir', window, '-e', '0,0,0,1100,2100'], env=env, check=True)
    subprocess.run(['wmctrl', '-ia', window], env=env, check=True)


def run(binary):
    with tempfile.TemporaryDirectory(prefix='blent-t1796-') as directory, ExitStack() as stack:
        root = Path(directory)
        process_exit.isolate_devices(root)
        gui_env = process_exit.environment(root)
        session = dict(gui_env, PATH='/usr/bin:/bin', XDG_CACHE_HOME=str(root / 'cache'),
                       XDG_DATA_HOME=str(root / 'data'), XDG_STATE_HOME=str(root / 'state'),
                       PULSE_SERVER=f'unix:{root}/unused', LC_ALL='C.UTF-8', LANGUAGE='C',
                       NO_AT_BRIDGE='0')
        for flag in ('IsEnabled', 'ScreenReaderEnabled'):
            subprocess.run(['gdbus', 'call', '--session', '--dest', 'org.a11y.Bus',
                            '--object-path', '/org/a11y/bus', '--method',
                            'org.freedesktop.DBus.Properties.Set', 'org.a11y.Status', flag,
                            '<true>'], env=session, check=True, stdout=subprocess.DEVNULL)
        manager = owned_process(stack, ['metacity', '--no-composite'], session)
        placement_manager.wait_ready(manager)
        # Orca buffers its debug file; synchronize focus changes on completed utterances.
        settings = root / 'data/orca/orca-customizations.py'
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text('from orca import debug\ndebug.debugFile.reconfigure(line_buffering=True)\n')
        log = root / 'orca.log'
        reader = owned_process(stack, ['orca', '--disable=speech,braille', '--debug-file', str(log)], session)
        wait_for(lambda: application(reader.pid), 'Orca registration')
        gui = owned_process(stack, [binary], dict(session, PATH=gui_env['PATH']))
        app = wait_for(lambda: application(gui.pid), 'GUI registration')
        focus_window(gui.pid, session)
        connection = display.Display()
        stack.callback(connection.close)
        check_video(app, connection, log)
        check_camera(app, connection)


if __name__ == '__main__':
    run(sys.argv[1])
