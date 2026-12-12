#!/bin/sh
# Step 1 check against a running alsoran: a run goes in, comes back, twice changes nothing,
# a gap is reported. Usage: ./check.sh [http://127.0.0.1:8080]
set -eu
URL="${1:-http://127.0.0.1:8080}"
RUN="check-$(date +%s)-$$"
post() { curl -sS --fail-with-body -X POST "$URL/api/lines" --data-binary @-; echo; }

echo "1. health:   $(curl -sS "$URL/healthz")"
echo "2. a run goes in"
BATCH=$(cat <<LINES
{"run":"$RUN","n":0,"t":"start","project":"check","experiment":"step-1","variant":"lookahead-4","repeat":{"seed":7},"config":{"lookahead":4,"lr":0.05},"commit":"abc1234","dirty":false,"command":"train --lookahead 4","title":"Does lookahead help?"}
{"run":"$RUN","n":1,"t":"metric","key":"loss","unit":"","x_label":"examples","summary":"min"}
{"run":"$RUN","n":2,"t":"point","key":"loss","x":100,"y":0.92}
{"run":"$RUN","n":3,"t":"point","key":"loss","xs":[200,300,400],"ys":[0.61,0.44,0.47]}
{"run":"$RUN","n":4,"t":"number","key":"mistakes","value":207}
{"run":"$RUN","n":5,"t":"hist","key":"weights","x":400,"lo":-1,"hi":1,"bins":[1,4,9,4,1]}
{"run":"$RUN","n":6,"t":"end","status":"finished"}
LINES
)
printf '%s\n' "$BATCH" | post
echo "3. the same lines again: same answer, nothing doubled"
printf '%s\n' "$BATCH" | post
echo "4. a gap (line 8 without 7): the answer still expects 7"
printf '%s\n' "{\"run\":\"$RUN\",\"n\":8,\"t\":\"beat\"}" | post
echo "5. it comes back"
curl -sS --fail-with-body "$URL/r/$RUN.json?points=1"
echo
