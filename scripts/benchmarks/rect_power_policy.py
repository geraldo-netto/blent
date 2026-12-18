"""Battery replay duration and sample admission contract shared by capture and reporting."""

POLL_SECONDS = 5
SETTLING_SECONDS = 30
MIN_STABLE_SAMPLES = 3
MIN_REPLAY_SECONDS = SETTLING_SECONDS + MIN_STABLE_SAMPLES * POLL_SECONDS
MAX_REPLAY_SECONDS = 600


def require_reportable_duration(seconds):
    if type(seconds) is not int or not MIN_REPLAY_SECONDS <= seconds <= MAX_REPLAY_SECONDS:
        raise ValueError(f'replay duration must be {MIN_REPLAY_SECONDS}–{MAX_REPLAY_SECONDS} seconds for battery reporting')
