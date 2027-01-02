#!/usr/bin/env bash
# bundle.sh — changmoon 릴리스 빌드, .app 번들 조립, 서명, (선택) 설치.
# 사용법: scripts/bundle.sh [--install] [--no-sign] [--identity NAME]
set -euo pipefail

# repo 루트로 이동
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

INSTALL=false
NO_SIGN=false
IDENTITY="changmoon-dev"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --install)
            INSTALL=true
            shift
            ;;
        --no-sign)
            NO_SIGN=true
            shift
            ;;
        --identity)
            IDENTITY="$2"
            shift 2
            ;;
        *)
            echo "알 수 없는 옵션: $1" >&2
            echo "사용법: $0 [--install] [--no-sign] [--identity NAME]" >&2
            exit 1
            ;;
    esac
done

# ── 1. 버전 추출 ───────────────────────────────────────────────────────────
VERSION="$(cargo metadata --no-deps --format-version 1 \
    | python3 -c "import sys,json; pkgs=json.load(sys.stdin)['packages']; \
      print(next(p['version'] for p in pkgs if p['name']=='changmoond'))")"
echo "→ 버전: ${VERSION}"

# ── 2. Release 빌드 ────────────────────────────────────────────────────────
echo "→ cargo build --release ..."
cargo build --release -p changmoond -p changmoon -p changmoon-settings

# ── 3. 번들 조립 ──────────────────────────────────────────────────────────
DIST="$REPO_ROOT/dist"
APP="$DIST/Changmoon.app"
MAIN_MACOS="$APP/Contents/MacOS"
HELPERS_APP="$APP/Contents/Helpers/Changmoon Settings.app"
SETTINGS_MACOS="$HELPERS_APP/Contents/MacOS"

rm -rf "$APP"
mkdir -p "$MAIN_MACOS" "$SETTINGS_MACOS"
mkdir -p "$APP/Contents/Helpers"

# 바이너리 복사
cp "target/release/changmoond"          "$MAIN_MACOS/changmoond"
cp "target/release/changmoon"           "$MAIN_MACOS/changmoon"
cp "target/release/changmoon-settings"  "$SETTINGS_MACOS/changmoon-settings"

# Info.plist 복사 + 버전 치환
sed "s/__VERSION__/${VERSION}/g" bundle/Changmoon.Info.plist          > "$APP/Contents/Info.plist"
sed "s/__VERSION__/${VERSION}/g" bundle/ChangmoonSettings.Info.plist  > "$HELPERS_APP/Contents/Info.plist"

# ── 4. 코드 서명 ──────────────────────────────────────────────────────────
if [[ "$NO_SIGN" == true ]]; then
    echo "→ ad-hoc 서명 (--no-sign) ..."
    SIGN_ID="-"
else
    # create-dev-cert.sh 가 만든 전용 keychain 을 풀고 그 안의 identity 로 서명한다.
    # login keychain 의 key 는 partition list 때문에 GUI 프롬프트에 막힌다.
    SIGN_KEYCHAIN="$HOME/Library/Keychains/changmoon-dev.keychain-db"
    if ! KC_PASS="$(security find-generic-password -s changmoon-dev-keychain -a "$USER" -w 2>/dev/null)" \
        || [[ ! -f "$SIGN_KEYCHAIN" ]]; then
        echo "✗ 서명 keychain 이 없다. 먼저 scripts/create-dev-cert.sh 를 실행하라 (또는 --no-sign)." >&2
        exit 1
    fi
    security unlock-keychain -p "$KC_PASS" "$SIGN_KEYCHAIN"
    if ! security find-identity -p codesigning "$SIGN_KEYCHAIN" | grep -qF "\"${IDENTITY}\""; then
        echo "✗ '${IDENTITY}' identity 가 ${SIGN_KEYCHAIN} 에 없다." >&2
        exit 1
    fi
    SIGN_ID="$IDENTITY"
fi

CODESIGN_ARGS=(--force --timestamp=none --options runtime -s "$SIGN_ID")
if [[ "$NO_SIGN" != true ]]; then
    CODESIGN_ARGS+=(--keychain "$SIGN_KEYCHAIN")
fi

echo "→ 안쪽부터 서명합니다 (identity: ${SIGN_ID}) ..."

# 안쪽부터: Settings helper app 내부 바이너리 → Settings.app → 메인 바이너리 → 메인 앱
codesign "${CODESIGN_ARGS[@]}" "$SETTINGS_MACOS/changmoon-settings"
codesign "${CODESIGN_ARGS[@]}" "$HELPERS_APP"
codesign "${CODESIGN_ARGS[@]}" "$MAIN_MACOS/changmoon"
codesign "${CODESIGN_ARGS[@]}" "$APP"

echo "→ 서명 검증 ..."
codesign --verify --deep --strict "$APP"
echo "✓ 서명 검증 통과."

# ── 5. 결과 출력 ──────────────────────────────────────────────────────────
echo ""
echo "── 번들 경로 ──────────────────────────────────────────"
echo "  $APP"
echo ""
echo "── 바이너리 크기 ───────────────────────────────────────"
for _BIN in "$MAIN_MACOS/changmoond" "$MAIN_MACOS/changmoon" "$SETTINGS_MACOS/changmoon-settings"; do
    _BYTES="$(stat -f%z "$_BIN")"
    _KB=$(( _BYTES / 1024 ))
    printf "  %s: %d KB\n" "$_BIN" "$_KB"
done
echo ""

# ── 6. 설치 (선택) ────────────────────────────────────────────────────────
if [[ "$INSTALL" == true ]]; then
    INSTALL_DEST="$HOME/Applications/Changmoon.app"

    # 실행 중이면 종료
    if pgrep -x changmoond &>/dev/null; then
        echo "→ 실행 중인 changmoond 를 종료합니다..."
        osascript -e 'quit app id "io.github.leokang94.changmoon"' 2>/dev/null \
            || pkill -x changmoond || true
        sleep 1
    fi

    echo "→ ${INSTALL_DEST} 에 설치합니다..."
    mkdir -p "$HOME/Applications"
    rsync -a --delete "$APP/" "$INSTALL_DEST/"

    echo "→ 앱을 실행합니다..."
    # --background: 설치 후 자동 실행이므로 Settings 창은 띄우지 않는다.
    open "$INSTALL_DEST" --args --background
    echo "✓ 설치 및 실행 완료: ${INSTALL_DEST}"
fi
