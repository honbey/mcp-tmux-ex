#!/usr/bin/env bash
set -euo pipefail

HOST="${1:-localhost:8000}"
URL="http://$HOST/mcp"
RAW=false
if [ "${1:-}" = "--raw" ]; then
  RAW=true
  HOST="${2:-localhost:8000}"
  URL="http://$HOST/mcp"
  shift 2 2>/dev/null || true
fi

# 1. Initialize session and extract Mcp-Session-Id from response headers
HEADERS=$(curl -s -D - -X POST "$URL" \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -d '{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "initialize",
    "params": {
      "protocolVersion": "2024-11-05",
      "capabilities": {},
      "clientInfo": {"name": "curl", "version": "1.0"}
    }
  }')

SESSION=$(echo "$HEADERS" | grep -i '^Mcp-Session-Id:' | awk '{print $2}' | tr -d '\r')

if [ -z "$SESSION" ]; then
  echo "ERROR: Failed to get Mcp-Session-Id from $URL" >&2
  exit 1
fi

echo "Session: $SESSION"

# 2. Send tools/list request
RESPONSE=$(curl -s -X POST "$URL" \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "Mcp-Session-Id: $SESSION" \
  -d '{
    "jsonrpc": "2.0",
    "id": 2,
    "method": "tools/list",
    "params": {}
  }')

if [ "$RAW" = true ]; then
  echo "$RESPONSE" | grep '^data:' | sed 's/^data: //'
  exit 0
fi

# 3. Parse SSE format and pretty-print tools
echo "$RESPONSE" | grep '^data:' | sed 's/^data: //' | jq -r '
  .result.tools[] |
  "\n\(.name):\n  \(.description)\nParameters:\n" +
  (
    [ . as $tool | $tool.inputSchema.properties | to_entries[] |
      .key as $k |
      "  - \($k) (\(.value.type // "any"))" +
      (if ($tool.inputSchema.required | index($k)) then " [required]" else " [optional]" end)
    ] | join("\n")
  )
'
