# shellcheck shell=bash
# What backup.sh and restore.sh share. This file does nothing by itself.

fail() {
    echo "$(basename "$0"): $*" >&2
    exit 1
}

# The value of an option such as --keep.
value() {
    [ "$#" -ge 2 ] || fail "$1 needs a value"
    printf '%s\n' "$2"
}

compose() {
    docker compose --progress quiet "$@"
}

# Goes to the folder of the installation.
enter_project() {
    cd "$1" 2>/dev/null || fail "there is no folder $1"
    [ -f docker-compose.yml ] || fail "there is no docker-compose.yml in $PWD. Run this in the folder of Margin, or use --project-dir."
    [ -f .env ] || fail "there is no .env in $PWD"
    command -v docker >/dev/null || fail "the docker command was not found"
}

# Runs a shell script as root in a container of its own that has the files of the app in /data. It works while the app
# runs and while it is stopped, and does not need the rights of the person who runs it on the files in margin-data.
in_app() {
    compose run --rm --no-deps -T --entrypoint sh app -euc "$1"
}

# These scripts only know the database in the Compose file.
check_own_database() {
    # shellcheck disable=SC2016
    in_app '[ -z "$DATABASE_URL" ] && [ "$POSTGRES_HOST" = postgres ] || exit 3' </dev/null && return
    [ $? -ne 3 ] || fail "this installation uses its own PostgreSQL (DATABASE_URL or POSTGRES_HOST). Use the tools of that server for the database."
    fail "could not start a container of the app"
}

# Reads a backup from start to end. `pg_restore --list` is not enough: the list is at the start of the file, so a dump
# that is cut off passes. Writing the dump out as SQL reads all the data too.
check_backup() {
    local list
    { [ -s "$1/database.dump" ] && [ -s "$1/files.tar.gz" ]; } || fail "$1 is not a complete backup: database.dump or files.tar.gz is missing"
    list=$(compose exec -T postgres pg_restore --list <"$1/database.dump") || fail "the database in the backup cannot be read"
    case $list in
        *" TABLE DATA public documents "*) ;;
        *) fail "the database in the backup is not a library of Margin" ;;
    esac
    compose exec -T postgres pg_restore -f /dev/null <"$1/database.dump" || fail "the database in the backup is damaged"
    { gzip -t "$1/files.tar.gz" && tar -tzf "$1/files.tar.gz" >/dev/null; } || fail "the files in the backup are damaged"
}
