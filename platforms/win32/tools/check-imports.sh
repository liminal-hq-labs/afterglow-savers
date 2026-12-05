#!/usr/bin/env bash
# Checks that every import of an Afterglow .scr is on imports.allow (the functions Windows 95, NT and ReactOS all export), and that none is
# a wide-character entry point. The list and the executable must agree both ways: an allowed function that is not imported is stale.
# Usage: check-imports.sh <i586|x86_64> <scr>
#
# (c) Copyright 2026 Liminal HQ, Scott Morris
# SPDX-License-Identifier: Apache-2.0 OR MIT

set -euo pipefail

arch="${1:?usage: check-imports.sh <i586|x86_64> <scr>}"
exe="${2:?usage: check-imports.sh <i586|x86_64> <scr>}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$here/objdump.sh"
objdump="$(find_objdump)"

fail() { echo "FAIL check-imports: $*" >&2; exit 1; }

got="$("$objdump" -p "$exe" | awk '/DLL Name:/ {dll=tolower($3)} /^ +[0-9]+ +[A-Za-z_]/ {print dll "!" $2}' | sort -u)"
# A line ending in `64` is for the 64-bit build only, one ending in `32` for the Pentium build only, and one ending in `collection`
# for AGCOLLCT.SCR only.
collection() { if [ "$(basename "$exe" | tr '[:lower:]' '[:upper:]')" = AGCOLLCT.SCR ]; then cat; else grep -v ' collection$'; fi; }
# A line ending in `notlogon` is one AGLOGON.SCR does not import: dropped for it, and the marker stripped for the others.
# A line ending in `64nl` is a `64` one that AGLOGON.SCR does not import.
notlogon() { if [ "$(basename "$exe" | tr '[:lower:]' '[:upper:]')" = AGLOGON.SCR ]; then grep -v -e ' notlogon$' -e ' 64nl$'; else sed -e 's/ notlogon$//' -e 's/ 64nl$/ 64/'; fi; }
# A line ending in `logonly` is one only AGLOGON.SCR imports: dropped for the others, and the marker stripped for it.
logonly() { if [ "$(basename "$exe" | tr '[:lower:]' '[:upper:]')" = AGLOGON.SCR ]; then sed 's/ logonly$//'; else grep -v ' logonly$'; fi; }
allow="$(grep -v '^#' "$here/../imports.allow" | grep -v '^$' | notlogon | logonly | { if [ "$arch" = i586 ]; then grep -v ' 64$'; else grep -v ' 32$'; fi; } | collection | awk '{print $1}' | sort -u)"
[ -n "$got" ] || fail "no imports found (is $exe a PE file?)"

lower() { tr '[:upper:]' '[:lower:]'; }
while IFS= read -r import; do
	grep -qixF "$import" <<<"$allow" || fail "not on the allowlist: $import"
	case "$import" in *W) fail "wide-character entry point: $import" ;; esac
done <<<"$got"
stale="$(comm -13 <(lower <<<"$got" | sort -u) <(lower <<<"$allow" | sort -u) | tr '\n' ' ')"
[ -z "$stale" ] || fail "imports.allow lists functions the executable does not import: $stale"
echo "ok check-imports: $(wc -l <<<"$got") imports, all on the allowlist, none wide"
