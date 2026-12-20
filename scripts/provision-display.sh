#!/bin/sh
# T2749. The administrator installs both scripts in the same fixed directory.
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
[ "$#" -eq 1 ] || exit 2
case "$1" in
    1|2|3|4) exec /bin/sh /usr/local/libexec/blent/setup-evdi.sh "$1" ;;
    *) exit 2 ;;
esac
