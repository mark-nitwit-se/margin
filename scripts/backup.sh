#!/usr/bin/env bash
# Makes a backup of a Margin that runs with docker-compose.yml. See "Backups" in README.md.
set -euo pipefail
export LC_ALL=C
# The backup has the whole library and the hashes of the passwords.
umask 077
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage() {
    cat <<'TEXT'
usage: scripts/backup.sh [options] [destination-folder]

Makes one backup of the database and the uploaded files. Margin can keep running.
Run it in the folder with docker-compose.yml. The default destination is ./backups there.

  --keep N            keep the N newest backups in the destination, delete older ones (default: 14)
  --include-env       also copy .env, which has secrets
  --project-dir DIR   the folder with docker-compose.yml
TEXT
}

keep=14 include_env='' project=. destination=''
while [ $# -gt 0 ]; do
    case $1 in
        --keep) keep=$(value "$@"); shift ;;
        --project-dir) project=$(value "$@"); shift ;;
        --include-env) include_env=yes ;;
        -h | --help) usage; exit ;;
        -*) fail "unknown option $1" ;;
        *) [ -z "$destination" ] || fail "give one destination folder only"; destination=$1 ;;
    esac
    shift
done
[[ $keep =~ ^[1-9][0-9]{0,5}$ ]] || fail "--keep needs a number, 1 or more"

# The destination counts from where the person is, not from the project folder.
if [ -n "$destination" ]; then
    mkdir -p -- "$destination" || fail "could not make the folder $destination"
    destination=$(cd -- "$destination" && pwd)
fi
enter_project "$project"
if [ -z "$destination" ]; then
    mkdir -p backups || fail "could not make the folder $PWD/backups"
    destination=$PWD/backups
fi

name=margin-$(date -u +%Y%m%dT%H%M%SZ)
final=$destination/$name
partial=$destination/.$name.partial
[ ! -e "$final" ] || fail "$final exists already"
mkdir -- "$partial" || fail "could not write to $destination"
# Until the last step the backup has another name, so one that failed never looks like a good one.
trap 'rm -rf -- "$partial"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

check_own_database
# The database first. A file that arrives after this is extra, but no document in the dump misses its file.
# shellcheck disable=SC2016
compose exec -T postgres sh -c 'exec pg_dump --format=custom -U "$POSTGRES_USER" -d "$POSTGRES_DB"' \
    </dev/null >"$partial/database.dump" || fail "could not back up the database. Does the postgres container run?"
# tar ends with 1 when a file changes or goes away while it reads. That is normal in a server that runs.
in_app 'tar -C /data -czf - . || [ $? -eq 1 ]' </dev/null >"$partial/files.tar.gz" || fail "could not back up the uploaded files"
note="It does not have .env: keep a copy of that file somewhere safe."
if [ -n "$include_env" ]; then
    cp .env "$partial/env" || fail "could not copy .env"
    note="It has a copy of .env, so keep it private."
fi
check_backup "$partial"
mv -- "$partial" "$final" || fail "could not give the backup its name"

# Oldest first, because the names sort by time. Only folders with exactly the name and the content of a backup count.
backups=()
for dir in "$destination"/margin-[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]T[0-9][0-9][0-9][0-9][0-9][0-9]Z; do
    if [ -d "$dir" ] && [ ! -L "$dir" ] && [ -f "$dir/database.dump" ]; then
        backups+=("$dir")
    fi
done
for ((i = 0; i < ${#backups[@]} - keep; i++)); do
    rm -rf -- "${backups[i]}" || fail "the backup $final is good, but the old one ${backups[i]} could not be deleted"
done

echo "Backup made: $final ($(du -sh "$final" | cut -f1 | tr -d ' ')). $note"
