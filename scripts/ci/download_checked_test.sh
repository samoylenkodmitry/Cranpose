#!/usr/bin/env bash
set -euo pipefail

# A refused download runs again. One that fails for good says so in one line, and
# neither it nor a file with other content passes.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
server=
end() {
    [ -z "$server" ] || { kill "$server" && wait "$server"; } 2> /dev/null || true
    rm -rf "$work"
}
trap end EXIT
failures=0

expect() {
    if [[ "$3" == "$2" ]]; then
        echo "ok: $1"
    else
        echo "FAIL: $1: want '$2', got '$3'" >&2
        failures=$((failures + 1))
    fi
}

# Answers 403 to the first request for /file and sends the file after it.
python3 - "$work/port" <<'PYTHON' &
import http.server
import os
import sys


class Refuses(http.server.BaseHTTPRequestHandler):
    refused = False

    def do_GET(self):
        self.send_response(200 if Refuses.refused else 403)
        Refuses.refused = True
        self.end_headers()
        self.wfile.write(b"a tool")

    def log_message(self, *_):
        pass


server = http.server.HTTPServer(("127.0.0.1", 0), Refuses)
with open(sys.argv[1] + ".new", "w") as port:
    port.write(str(server.server_port))
os.rename(sys.argv[1] + ".new", sys.argv[1])
server.serve_forever()
PYTHON
server=$!
for _ in $(seq 100); do
    [ -f "$work/port" ] && break
    sleep 0.1
done
url="http://127.0.0.1:$(cat "$work/port")/file"
sha256="$(python3 -c 'import hashlib; print(hashlib.sha256(b"a tool").hexdigest())')"

"$SCRIPT_DIR/download_checked.sh" "$sha256" "$url" "$work/tool" || true
expect "a refused download runs again" "a tool" "$(cat "$work/tool" 2> /dev/null)"

status=0
got="$("$SCRIPT_DIR/download_checked.sh" "${sha256/#?/x}" "$url" "$work/tool" 2>&1)" || status=$?
expect "a file with other content fails" "1, 1 line" "$status, $(wc -l <<< "$got" | tr -d ' ') line"

mkdir "$work/bin"
cat > "$work/bin/curl" <<'CURL'
#!/usr/bin/env bash
echo "curl: (22) The requested URL returned error: 403" >&2
echo "curl: (22) The requested URL returned error: 403" >&2
exit 22
CURL
# An actionlint of another version, so workflow_lint.sh downloads its own.
printf '#!/usr/bin/env bash\necho 0.0.0\n' > "$work/bin/actionlint"
chmod +x "$work/bin/"*
status=0
got="$(PATH="$work/bin:$PATH" XDG_CACHE_HOME="$work/cache" "$SCRIPT_DIR/workflow_lint.sh" 2>&1)" || status=$?
expect "workflow-lint ends at a refused download with one line" "1, 1 line" "$status, $(wc -l <<< "$got" | tr -d ' ') line"
[[ "$got" == *"rhysd/actionlint"*"error: 403" ]] || expect "the line names the file and the reason" "...actionlint...403" "$got"
expect "it keeps nothing of the download" "" "$(find "$work/cache" -type f)"

[ "$failures" -eq 0 ] || exit 1
