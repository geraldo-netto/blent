"""Names in the Linux distribution manifest, shared with Make and Bash."""
from pathlib import Path


class Payload:
    def __init__(self, manifest):
        values = dict(line.split('=', 1) for line in Path(manifest).read_text().splitlines())
        self.helper = values['BLENT_DISPLAY_HELPER']
        self.programs = [*values['BLENT_PROGRAMS'].split(':'), values['BLENT_USB_HELPER'], self.helper]
        self.library = values['BLENT_EVDI_LIBRARY']
        self.soname = values['BLENT_EVDI_SONAME']
