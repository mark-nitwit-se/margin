#!/usr/bin/env bash
# Puts a backup from backup.sh back. See "Backups" in README.md.
set -euo pipefail
export LC_ALL=C
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage() {
    cat <<'TEXT'
usage: scripts/restore.sh [options] <backup-folder>

Replaces the database and the uploaded files of Margin with those in a backup.
Run it in the folder with docker-compose.yml. .env is not changed.

  --yes               do not ask
  --project-dir DIR   the folder with docker-compose.yml
TEXT
}

yes='' project=. backup=''
while [ $# -gt 0 ]; do
    case $1 in
        --yes) yes=yes ;;
        --project-dir) project=$(value "$@"); shift ;;
        -h | --help) usage; exit ;;
        -*) fail "unknown option $1" ;;
        *) [ -z "$backup" ] || fail "give one backup only"; backup=$1 ;;
    esac
    shift
done
[ -n "$backup" ] || { usage >&2; exit 2; }
[ -d "$backup" ] || fail "there is no backup folder $backup"
backup=$(cd -- "$backup" && pwd)
enter_project "$project"

compose up -d --wait postgres </dev/null || fail "could not start the database"
check_own_database
check_backup "$backup"

if [ -z "$yes" ]; then
    echo "This replaces the whole library of the Margin in $PWD, for all users, with the backup"
    echo "  $backup"
    echo "Everything that was added after that backup is lost."
    printf 'Type "restore" to go on: '
    read -r answer || true
    [ "${answer:-}" = restore ] || fail "nothing was changed"
fi

# Runs SQL in template1, because nobody can rename the database that they are connected to.
sql() {
    # shellcheck disable=SC2016
    compose exec -T postgres sh -c 'PGOPTIONS="-c client_min_messages=warning" exec psql -qX -v ON_ERROR_STOP=1 -v db="$POSTGRES_DB" -U "$POSTGRES_USER" -d template1'
}

# Everything is first put next to the current library, which is replaced only when all of it is there. A new database
# is also more reliable than `pg_restore --clean`, which leaves tables that the backup does not know, for example from
# a newer version, and then fails on what depends on them.
swapped=''
finish() {
    code=$?
    trap - EXIT
    if [ "$code" -ne 0 ]; then
        if [ -n "$swapped" ]; then
            echo "The restore stopped halfway: the database is from the backup, but the files are maybe not. Margin stays stopped. Run the restore again." >&2
        else
            echo "The restore failed. The library is as it was. Margin starts again." >&2
            sql <<<'DROP DATABASE IF EXISTS margin_restore WITH (FORCE);' || true
            in_app 'rm -rf /data/.restore' </dev/null || true
            compose up -d app </dev/null || true
        fi
    fi
    exit "$code"
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

compose stop app </dev/null || fail "could not stop the app"
# margin_before_restore exists only if an earlier restore stopped after it replaced the database.
sql <<'SQL' || fail "could not make a new database"
DROP DATABASE IF EXISTS margin_restore WITH (FORCE);
DROP DATABASE IF EXISTS margin_before_restore WITH (FORCE);
CREATE DATABASE margin_restore TEMPLATE template0;
SQL
# shellcheck disable=SC2016
compose exec -T postgres sh -c 'exec pg_restore --exit-on-error --no-owner --no-privileges -U "$POSTGRES_USER" -d margin_restore' \
    <"$backup/database.dump" || fail "could not restore the database"
# The files belong to root here. The entry point of the app gives them to PUID:PGID when it starts.
in_app 'rm -rf /data/.restore; mkdir /data/.restore; tar -C /data/.restore --no-same-owner --no-same-permissions -xzf -' \
    <"$backup/files.tar.gz" || fail "could not restore the uploaded files"

# This fails without a change if another program still uses the database.
sql <<'SQL' || fail "could not replace the database. Is another program connected to it?"
BEGIN;
ALTER DATABASE :"db" RENAME TO margin_before_restore;
ALTER DATABASE margin_restore RENAME TO :"db";
COMMIT;
SQL
swapped=yes
in_app 'find /data -mindepth 1 -maxdepth 1 ! -name .restore -exec rm -rf {} +
    find /data/.restore -mindepth 1 -maxdepth 1 -exec mv -t /data {} +
    rmdir /data/.restore' </dev/null || fail "could not replace the uploaded files"
trap - EXIT
compose up -d --wait app </dev/null || fail "the backup is restored, but the app does not start. See: docker compose logs app"
sql <<<'DROP DATABASE margin_before_restore WITH (FORCE);' || fail "the backup is restored and Margin runs, but the old database margin_before_restore could not be deleted"
echo "Restored $backup. Margin runs again. Passwords, sessions and API tokens are as they were at the time of the backup."
