#!/bin/sh
# Gives the data folder to the user PUID:PGID, then runs the server as that user.
# Docker makes a missing bind mount folder as root, so the server could not write to it without this.
set -e

if [ "$(id -u)" != 0 ]; then
    # Started with `user:` or `--user`: the folder is the business of whoever chose that.
    exec margin-server "$@"
fi

PUID="${PUID:-1000}"
PGID="${PGID:-1000}"
if [ "$PUID" = 0 ]; then
    echo "PUID must not be 0. Margin does not run as root." >&2
    exit 1
fi

mkdir -p "$MARGIN_DATA_DIR/files"
find "$MARGIN_DATA_DIR" \( ! -user "$PUID" -o ! -group "$PGID" \) -exec chown -h "$PUID:$PGID" {} +
exec setpriv --reuid "$PUID" --regid "$PGID" --clear-groups margin-server "$@"
