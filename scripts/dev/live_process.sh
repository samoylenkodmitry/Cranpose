# Which live process uses a directory, for worktree_done.sh and target_gc.sh.
# Source it; it defines functions only.

# The pid ROOT and the pids of every process below it. With ANCESTORS set to
# "ancestors", also the processes above ROOT: the caller's own chain.
process_tree() {
    ps -A -o pid=,ppid= 2>/dev/null | awk -v root="$1" -v up="${2:-}" '
        { parent[$1] = $2 }
        END {
            print root
            if (up == "ancestors")
                for (p = parent[root]; p != "" && p > 1; p = parent[p]) print p
            for (pid in parent) {
                p = parent[pid]
                for (hops = 0; p != "" && p > 1 && hops < 64; hops++) {
                    if (p == root) { print pid; break }
                    p = parent[p]
                }
            }
        }'
}

# One "pid<TAB>path" line for the working directory and for the executable of
# every process this user can see. A test binary run from target/ by a
# relative path names neither the checkout nor the target on its command line.
process_places() {
    if [ -d /proc/self ]; then
        find /proc -mindepth 2 -maxdepth 2 \( -name cwd -o -name exe \) -printf '%h\t%l\n' 2>/dev/null \
            | sed 's|^/proc/||'
    elif command -v lsof >/dev/null 2>&1; then
        lsof -n -d cwd,txt -Fpfn 2>/dev/null | awk '
            /^p/ { pid = substr($0, 2); txt = 0 }
            /^f/ { fd = substr($0, 2) }
            /^n/ {
                if (fd == "cwd") print pid "\t" substr($0, 2)
                else if (fd == "txt" && !txt) { print pid "\t" substr($0, 2); txt = 1 }
            }'
    fi
}

# The first live process outside the process tree of ROOT that uses DIR, as
# "pid command": its command line names DIR as a whole path, or its working
# directory or executable lies in DIR. PLACES is the output of process_places.
# ANCESTORS is "ancestors" to skip the caller's chain above ROOT, or "named" to
# skip that chain only where its command line names DIR: `just worktree-done
# DIR` names it, while a shell of the chain standing in DIR still uses it.
# The path as a whole name: a sibling whose name extends it, such as
# `<dir>-web`, is another directory.
live_process_in() {
    local dir="$1" root="$2" places="$3" ancestors="${4:-}" named real tree chain
    named="$(printf '%s' "$dir" | sed 's/[][\.*^$+?(){}|]/\\&/g')"'($|[/[:space:]"'"'"'])'
    real="$(cd "$dir" 2>/dev/null && pwd -P || printf '%s' "$dir")"
    tree=" $(process_tree "$root" | tr '\n' ' ') "
    chain="$tree"
    [ -z "$ancestors" ] || chain=" $(process_tree "$root" ancestors | tr '\n' ' ') "
    first_live_outside "$chain" $(pgrep -f -- "$named" 2>/dev/null || true) && return 0
    [ "$ancestors" = ancestors ] || chain="$tree"
    first_live_outside "$chain" $(printf '%s\n' "$places" \
        | awk -F '\t' -v d="$real" '$2 == d || index($2, d "/") == 1 { print $1 }')
}

# The first live PID, as "pid command", that the space-padded list SKIP lacks.
first_live_outside() {
    local skip="$1" pid command
    shift
    for pid in "$@"; do
        case "$skip" in *" $pid "*) continue ;; esac
        command="$(ps -o command= -p "$pid" 2>/dev/null | cut -c1-80)"
        [ -n "$command" ] || continue
        echo "$pid $command"
        return 0
    done
    return 1
}
