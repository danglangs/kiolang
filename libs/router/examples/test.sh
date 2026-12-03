#!/usr/bin/env bash
# Runs app.kio under --listen and checks its routes with curl. KIO=path/to/kio ./test.sh
set -euo pipefail
cd "$(dirname "$0")"
KIO=${KIO:-kio}
PORT=${PORT:-18431}
URL=http://127.0.0.1:$PORT
BODY=$(mktemp)

"$KIO" run app.kio --kv jobs=:memory: --listen 127.0.0.1:$PORT > /dev/null 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null; wait $pid 2>/dev/null || true; rm -f "$BODY"' EXIT
for _ in $(seq 50); do curl -s "$URL/jobs" > /dev/null && break; sleep 0.1; done

fails=0
check() { # name expected actual
    if [ "$2" == "$3" ]; then echo "ok   $1"; else echo "FAIL $1: expected [$2], got [$3]"; fails=$((fails + 1)); fi
}
# status and body of a request: req METHOD PATH [BODY [CONTENT-TYPE]]
req() {
    local args=(-s -o "$BODY" -w '%{http_code}' -X "$1" "$URL$2")
    if [ $# -ge 3 ]; then args+=(-H "content-type: ${4:-application/json}" --data-binary "$3"); fi
    local code; code=$(curl "${args[@]}")
    echo "$code $(cat "$BODY")"
}

check create   '201 {"id":1,"name":"build","state":"queued"}' "$(req POST /jobs '{"name":"build"}')"
check create2  '201 {"id":2,"name":"test","state":"queued"}' "$(req POST /jobs '{"name":"test"}')"
check show     '200 {"id":1,"name":"build","state":"queued"}' "$(req GET /jobs/1)"
check slash    '200 {"id":1,"name":"build","state":"queued"}' "$(req GET /jobs/1/)"
check cancel   '200 {"id":1,"name":"build","state":"cancelled"}' "$(req POST /jobs/1/cancel)"
check cancel2  '409 {"error":"job 1 is not queued"}' "$(req POST /jobs/1/cancel)"
check filter   '200 [{"id":2,"name":"test","state":"queued"}]' "$(req GET '/jobs?state=queued')"
check limit    '200 [{"id":1,"name":"build","state":"cancelled"}]' "$(req GET '/jobs?limit=1')"
check badlimit '400 {"error":"query parameter `limit` must be an integer from 1 to 500"}' "$(req GET '/jobs?limit=0')"
check notint   '400 {"error":"path parameter `id` must be an integer"}' "$(req GET /jobs/x)"
check missing  '404 {"error":"no job 9"}' "$(req GET /jobs/9)"
check noroute  '404 {"error":"not found"}' "$(req GET /nope)"
check method   '405 {"error":"method not allowed"}' "$(req PUT /jobs/1 '{}')"
check allow    'allow: GET, HEAD, DELETE' "$(curl -s -D - -o /dev/null -X PUT "$URL/jobs/1" | tr -d '\r' | grep -i '^allow:')"
check nosniff  'x-content-type-options: nosniff' "$(curl -s -D - -o /dev/null "$URL/nope" | tr -d '\r' | grep -i '^x-content-type-options:')"
check ctype    '415 {"error":"content-type must be application/json"}' "$(req POST /jobs '{"name":"x"}' text/plain)"
check badjson  '400 {"error":"missing string field `name`"}' "$(req POST /jobs '{"title":"x"}')"
check echo     '200 {"rest":"a b/c"}' "$(req GET '/echo/a%20b/c')"
check badpct   '400 {"error":"path parameter `rest` is not valid percent-encoding"}' "$(req GET '/echo/%ff')"
check delete   '204 ' "$(req DELETE /jobs/2)"
check gone     '404 {"error":"no job 2"}' "$(req GET /jobs/2)"
check big      '413 {"error":"body over 65536 bytes"}' "$(req POST /jobs "{\"name\":\"$(head -c 70000 /dev/zero | tr '\0' a)\"}")"
check cookies  '200 {"cookies":"a=1; theme=dark"}' "$(curl -s -o "$BODY" -w '%{http_code}' -H 'cookie: a=1' -H 'cookie: theme=dark' "$URL/prefs"; echo " $(cat "$BODY")")"
check setcook  'set-cookie: theme=dark; Path=/,set-cookie: lang=en; Path=/' "$(curl -s -D - -o /dev/null "$URL/prefs" | tr -d '\r' | grep -i '^set-cookie:' | paste -sd, -)"

[ $fails -eq 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
