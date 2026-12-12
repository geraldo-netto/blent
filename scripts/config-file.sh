# A private temporary inode is owned until this subshell exits. Link publishes
# complete content without replacing another writer's file or symlink.
publish_new_config() (
    local destination=$1 stem=$2 collision=$3 temporary
    shift 3
    temporary=$(mktemp "${destination%/*}/.${stem}.XXXXXXXX") || return
    trap 'rm -f -- "$temporary"' EXIT
    "$@" "$temporary" || return
    if [[ $collision == keep ]]; then
        if ln -T -- "$temporary" "$destination" 2>/dev/null; then return 0; fi
        [[ -e $destination || -L $destination ]]
    else
        ln -T -- "$temporary" "$destination"
    fi
)
