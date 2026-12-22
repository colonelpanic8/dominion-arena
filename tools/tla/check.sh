#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# > 1 )); then
    echo "Usage: just model-check [--traces]" >&2
    exit 2
fi
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

check_model() {
    local model=$1
    echo "Checking $model"
    tlc -workers 1 -fp 0 -seed 1 -difftrace -metadir "$out/states" -config "$2" "$model"
}

# Check one safety property at a time so an earlier failure cannot mask it.
counterexample() {
    local model=$1 property=$2 next=${3:-LegacyNext} status=0
    if ! grep -Fxq "INVARIANT $property" "$model.cfg"; then
        echo "$model.cfg must also check $property on the current transitions" >&2
        exit 1
    fi
    {
        sed '/^INIT /,$d; /^SPECIFICATION /,$d' "$model.cfg"
        printf 'INIT Init\nNEXT %s\nINVARIANT %s\n' "$next" "$property"
    } >"$out/trace.cfg"
    check_model "$model" "$out/trace.cfg" >"$out/log" 2>&1 || status=$?
    if [[ $status != 12 ]] || ! grep -Fxq "Error: Invariant $property is violated." "$out/log"; then
        cat "$out/log" >&2
        echo "Expected a $property counterexample from $model.$next" >&2
        exit 1
    fi
    echo "$model.$next violated $property as expected"
    sed -n '/^State 1:/,/^.*states generated,/p' "$out/log"
}

case ${1:-} in
    '')
        for config in *.cfg; do
            check_model "${config%.cfg}" "$config"
        done
        ;;
    --traces)
        counterexample Admission DailyLimit
        counterexample Admission GameLimit
        counterexample Admission GameLimit SerialLegacyNext
        counterexample Admission AccountLimit SerialLegacyNext
        counterexample Undo VisibleRequest
        counterexample Forfeit CurrentForfeit
        counterexample Forfeit RealTimeout
        counterexample Forfeit FlagFirst
        counterexample Matchmaking OneGame
        counterexample Matchmaking CurrentQueue
        counterexample Matchmaking CurrentResult
        counterexample Matchmaking RequestedOpponent
        counterexample LobbyTable SponsorPresent
        counterexample LobbyTable ReadyRoster
        counterexample LobbyTable NoStuckTable
        counterexample LobbyTable NoExpiredLock
        counterexample Retirement NoResurrection
        counterexample Retirement StillReachable
        counterexample Retirement NoStaleExpiry
        counterexample Snapshot SharedReadable
        counterexample Snapshot SharedReadable UnmaskedLegacyNext
        counterexample Snapshot PrivateStaysPrivate
        counterexample Snapshot ReaderIsolated
        counterexample ViewSync CurrentView
        counterexample ViewSync NoRollback
        ;;
    *)
        echo "Usage: just model-check [--traces]" >&2
        exit 2
        ;;
esac
