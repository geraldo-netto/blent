#!/usr/bin/env bash
# One privileged setup transaction. Existing EVDI configuration/devices stay owned.
set -euo pipefail

setup_warning() {
    printf 'blent setup: %s\n' "$1" >&2
}

preserve_evdi_config() (
    local source=$1 destination=$2 temporary
    if [[ -e $destination || -L $destination ]]; then return 0; fi
    temporary=$(mktemp "${destination%/*}/.blent-evdi.XXXXXXXX") || return
    trap 'rm -f -- "$temporary"' EXIT
    install -m644 -- "$source" "$temporary" || return
    if ln -T -- "$temporary" "$destination" 2>/dev/null; then return 0; fi
    [[ -e $destination || -L $destination ]]
)

configure_boot_modules() {
    local config=$1 resources=$2 scripts=$3 drm=$4 init=$5
    mkdir -p -- "$config/modprobe.d" "$config/modules-load.d" || return
    preserve_evdi_config "$resources/blent-evdi.conf" "$config/modprobe.d/blent-evdi.conf" || return
    install -m644 -- "$resources/blent-modules.conf" "$config/modules-load.d/blent.conf" || return
    bash "$scripts/gpu-boot-order.sh" "$drm" "$config/modprobe.d" \
        || setup_warning 'GPU boot ordering needs manual review; see docs/installation.md.'
    if [[ ! -d $init ]]; then
        setup_warning 'Configure your init system to load evdi and uinput at boot; modules-load.d support is not guaranteed.'
    fi
}

configure_uinput() {
    install -Dm644 -- "$2" "$1/udev/rules.d/60-blent-uinput.rules"
}

activate_uinput() {
    local failed=0
    modprobe uinput 2>/dev/null || {
        setup_warning 'uinput needs manual activation.'
        failed=1
    }
    udevadm control --reload 2>/dev/null || {
        setup_warning 'Device rules need manual activation: reload your device manager.'
        failed=1
    }
    udevadm trigger --name-match=uinput 2>/dev/null || {
        setup_warning 'uinput permissions need manual activation: trigger your device manager.'
        failed=1
    }
    return "$failed"
}

activate_evdi() {
    bash "$1/setup-evdi.sh" "$2" "$3" || {
        setup_warning 'EVDI activation deferred; existing devices were preserved. Reboot after reviewing module setup.'
        return 1
    }
}

# T2111: the last initial_device_count on an `options evdi` line, else unknown.
evdi_boot_capacity() {
    [[ -f $1 && -r $1 ]] || { printf 'unknown\n'; return 0; }
    local match='$1 == "options" && $2 == "evdi" { for (i = 3; i <= NF; i++) if ($i ~ /^initial_device_count=[0-9]+$/) count = substr($i, 22) }'
    local result='END { print (count == "" ? "unknown" : count) }'
    awk "$match $result" "$1"
}

activate_and_report() {
    local scripts=$1 count=$2 evdi=$3 file=$4 mode=$5 failed=0
    local uinput=ok activation=ready
    activate_uinput || { failed=1; uinput=failed; }
    activate_evdi "$scripts" "$count" "$evdi" || { failed=1; activation=deferred; }
    printf 'blent-setup-result: uinput=%s evdi=%s boot-capacity=%s\n' "$uinput" "$activation" \
        "$(evdi_boot_capacity "$file")"
    if [[ $mode == strict ]]; then return "$failed"; fi
}

activate_packaged_system() {
    local file=$1/modprobe.d/blent-evdi.conf
    if [[ ! -e $file && ! -L $file ]]; then file=$2/modprobe.d/blent-evdi.conf; fi
    activate_and_report "$3" '' /sys/devices/evdi "$file" advisory
}

setup_system() {
    local config=$1 resources=$2 scripts=$3 drm=$4 init=$5
    local count=${6:-} mode=${7:-advisory} evdi=${8:-/sys/devices/evdi}
    configure_boot_modules "$config" "$resources" "$scripts" "$drm" "$init" || return
    configure_uinput "$config" "$resources/60-blent-uinput.rules" || return
    activate_and_report "$scripts" "$count" "$evdi" "$config/modprobe.d/blent-evdi.conf" "$mode"
}

system_setup_main() {
    if [[ $# != 1 ]]; then printf 'Usage: setup-system.sh RESOURCE_DIRECTORY | --activate-packaged\n' >&2; return 2; fi
    local scripts
    scripts=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || return
    if [[ $1 == --activate-packaged ]]; then
        activate_packaged_system /etc /usr/lib "$scripts"
        return
    fi
    setup_system /etc "$1" "$scripts" /sys/class/drm /run/systemd/system
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then system_setup_main "$@"; fi
