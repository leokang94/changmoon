#!/usr/bin/env bash
# measure-idle.sh — changmoond idle 메모리·CPU 사용량을 측정한다.
# 사용법: scripts/measure-idle.sh [SECONDS=30]
set -euo pipefail

# repo 루트로 이동
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

SLEEP_SECS="${1:-30}"

# changmoond PID 확인
PID="$(pgrep -x changmoond 2>/dev/null || true)"
if [[ -z "$PID" ]]; then
    echo "✗ changmoond 가 실행 중이 아닙니다." >&2
    exit 1
fi
echo "→ changmoond PID: ${PID}"
echo "→ ${SLEEP_SECS}초 대기 후 측정합니다..."
sleep "$SLEEP_SECS"

echo ""
echo "── ps 측정 (RSS KB / VSZ KB / CPU%) ───────────────────"
ps -o rss=,vsz=,%cpu= -p "$PID" | awk '{
    printf "  RSS:  %d KB (%.1f MB)\n", $1, $1/1024
    printf "  VSZ:  %d KB (%.1f MB)\n", $2, $2/1024
    printf "  CPU:  %s%%\n", $3
}'

echo ""
echo "── footprint ───────────────────────────────────────────"
if command -v footprint &>/dev/null; then
    # 자신 소유 프로세스면 sudo 불필요; 아니면 sudo 시도
    if footprint -p "$PID" 2>/dev/null; then
        : # success
    else
        echo "  (footprint 실행 실패: sudo 가 필요할 수 있습니다.)" >&2
    fi
else
    echo "  footprint 명령을 찾을 수 없습니다 (Xcode Command Line Tools 필요)."
fi

echo ""
echo "── 바이너리 크기 ───────────────────────────────────────"
# dist/ 또는 ~/Applications 에서 바이너리 찾기
DIST_APP="$REPO_ROOT/dist/Changmoon.app"
INSTALLED_APP="$HOME/Applications/Changmoon.app"

if [[ -d "$DIST_APP" ]]; then
    APP_PATH="$DIST_APP"
elif [[ -d "$INSTALLED_APP" ]]; then
    APP_PATH="$INSTALLED_APP"
else
    echo "  번들을 찾을 수 없습니다 (dist/ 또는 ~/Applications)."
    exit 0
fi

MAIN_MACOS="$APP_PATH/Contents/MacOS"
SETTINGS_MACOS="$APP_PATH/Contents/Helpers/Changmoon Settings.app/Contents/MacOS"

for BIN in \
    "$MAIN_MACOS/changmoond" \
    "$MAIN_MACOS/changmoon" \
    "$SETTINGS_MACOS/changmoon-settings"; do
    if [[ -f "$BIN" ]]; then
        # shellcheck disable=SC2012
        ls -lh "$BIN" | awk '{printf "  %-45s %s\n", $NF, $5}'
    fi
done
