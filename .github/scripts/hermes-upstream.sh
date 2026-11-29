#!/usr/bin/env bash
# Checks that Hermes's source still has every route and event Mosspit depends on.
# Usage: hermes-upstream.sh <hermes-agent checkout> [list file]
set -euo pipefail

checkout=$1
list=${2:-crates/core/tests/fixtures/hermes/upstream.txt}
source_dir="$checkout/gateway"
[ -d "$source_dir" ] || { echo "$source_dir is not a directory" >&2; exit 2; }

# True when the name appears in the source as a quoted string.
quoted() {
  grep -rqF --include='*.py' -e "\"$1\"" -e "'$1'" "$source_dir"
}

missing=0
while read -r kind first second; do
  case $kind in
    route) name=$second label="$first $second" ;;
    event) name=$first label=$first ;;
    ''|'#'*) continue ;;
    *) echo "unknown line kind: $kind" >&2; exit 2 ;;
  esac
  if ! quoted "$name"; then
    echo "gone from Hermes: $kind $label"
    missing=$((missing + 1))
  fi
done < "$list"

if [ "$missing" -gt 0 ]; then
  echo "$missing of the things Mosspit depends on are gone. Check the adapter against Hermes's current API server." >&2
  exit 1
fi
echo "Every route and event Mosspit depends on is still in Hermes."
