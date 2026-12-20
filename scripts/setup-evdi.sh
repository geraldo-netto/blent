#!/bin/sh
# Run as root. Loading is idempotent; never unload a live DRM device.
# Existing devices may belong to another display client and must survive upgrades.
evdi_setup_deferred() {
    echo "blent: $1; reboot after checking the evdi module and boot configuration, then run blent doctor" >&2
    return 1
}

evdi_device_count() {
    blent_count=$(cat "$evdi_sysfs/count" 2>/dev/null) || return 1
    case "$blent_count" in ''|*[!0-9]*) return 1 ;; esac
    printf '%s\n' "$blent_count"
}

evdi_add_capacity() {
    printf '%s\n' "$1" | tee "$evdi_sysfs/add" >/dev/null 2>&1 \
        || evdi_setup_deferred "could not add the missing EVDI devices"
}

# T2750. Diagnostics only. A logind session or desktop name cannot prove
# hot-add safety, and another seat may have a separate X server.
evdi_active_session() {
    evdi_session=$(loginctl show-seat "$1" -p ActiveSession --value 2>/dev/null) || return 1
    case "$evdi_session" in ''|*[!a-zA-Z0-9]*) return 1 ;; esac
    evdi_details=$(loginctl show-session "$evdi_session" -p Type -p Desktop -p Active -p Seat 2>/dev/null) || return 1
    printf 'blent: %s active session %s (diagnostic snapshot)\n%s\n' "$1" "$evdi_session" "$evdi_details" >&2
}

evdi_seat_report() {
    evdi_seats=$(loginctl list-seats --no-legend --no-pager 2>/dev/null) || return 1
    [ -n "$evdi_seats" ] || return 1
    while read -r seat _; do
        case "$seat" in seat*[!a-zA-Z0-9_-]*|'') return 1 ;; seat*) ;; *) return 1 ;; esac
        evdi_active_session "$seat" || return 1
    done <<SEATS
$evdi_seats
SEATS
}

evdi_blocked_server() {
    evdi_seat_report || echo 'blent: active seat unavailable' >&2
    evdi_setup_deferred "Xorg or Xwayland is running; configure initial_device_count=$evdi_requested for the next boot"
}

evdi_safe_creation() {
    # A system-wide process check also covers setup launched outside the X session.
    # Missing/failed process inventory is not evidence that DRM hot-add is safe.
    pgrep -x 'Xorg|Xorg[.]wrap|X|Xwayland' >/dev/null 2>&1
    case "$?" in
        1) return 0 ;;
        0) evdi_blocked_server ;;
        *) evdi_setup_deferred "cannot establish whether Xorg or Xwayland is running; check initial_device_count=$evdi_requested" ;;
    esac
}

evdi_capacity_ready() {
    blent_existing=$(evdi_device_count) || return 1
    [ "$blent_existing" -ge "$1" ] || return 1
    echo "blent: EVDI devices ready (count=$blent_existing); existing devices preserved"
}

evdi_complete_capacity() {
    blent_wanted=$1
    blent_existing=$(evdi_device_count) || {
        evdi_setup_deferred "cannot read the EVDI device count"
        return 1
    }
    if [ "$blent_existing" -lt "$blent_wanted" ]; then
        evdi_safe_creation || return 1
        evdi_add_capacity "$((blent_wanted - blent_existing))" || return 1
        blent_existing=$(evdi_device_count) || {
            evdi_setup_deferred "cannot confirm the new EVDI capacity"
            return 1
        }
    fi
    if [ "$blent_existing" -lt "$blent_wanted" ]; then
        evdi_setup_deferred "required EVDI capacity is not available"
        return 1
    fi
    echo "blent: EVDI devices ready (count=$blent_existing); existing devices preserved"
}

evdi_locked_capacity() {
    flock -x 9 || { evdi_setup_deferred "could not lock EVDI capacity"; return 1; }
    evdi_complete_capacity "$1"
}

evdi_setup() {
    if evdi_capacity_ready "$1"; then return 0; fi
    evdi_safe_creation || return 1
    modprobe evdi 2>/dev/null || {
        evdi_setup_deferred "evdi module is unavailable"
        return 1
    }
    # All callers open the same kernel device directory. Hold its inode across
    # the count/add/confirmation transaction, including an independently installed helper.
    evdi_locked_capacity "$1" 9<"$evdi_sysfs" || return 1
}

evdi_sysfs=${2:-/sys/devices/evdi}
evdi_requested=${1:-1}
case "$evdi_requested" in
    1|2|3|4) evdi_setup "$evdi_requested" ;;
    *) echo "Usage: setup-evdi.sh [1-4 [EVDI_SYSFS]]" >&2; exit 2 ;;
esac
