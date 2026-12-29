#!/usr/bin/env bash
# create-dev-cert.sh — changmoon-dev self-signed code signing identity 를 전용 keychain 에 만든다.
#
# 왜 login keychain 이 아니라 전용 keychain 인가:
#   login keychain 에 import 한 private key 는 partition list 에 codesign 이 없어서, 서명할 때마다
#   "codesign wants to access key" GUI 다이얼로그가 뜬다. partition list 를 고치려면 login 암호가
#   필요하다. 전용 keychain 은 암호를 이 스크립트가 만들기 때문에 비대화식으로 partition list 를
#   설정할 수 있고, 이후 bundle.sh 의 서명이 프롬프트 없이 돈다.
#
# 신뢰(trust) 설정은 기본으로 하지 않는다. codesign 은 untrusted identity 로도 서명하고,
# TCC 는 designated requirement(certificate leaf hash)로 앱을 식별하므로 권한 유지에 trust 는 필요 없다.
#
# 이미 identity 가 있으면 아무것도 하지 않는다.
# 사용법: scripts/create-dev-cert.sh [--keychain PATH] [--trust]
set -euo pipefail

IDENTITY_NAME="changmoon-dev"
KEYCHAIN_PATH="$HOME/Library/Keychains/changmoon-dev.keychain-db"
# 전용 keychain 암호는 login keychain 의 generic password 로 보관한다 (bundle.sh 가 읽는다).
PASS_SERVICE="changmoon-dev-keychain"
TRUST=false

while [[ $# -gt 0 ]]; do
    case "$1" in
        --keychain)
            KEYCHAIN_PATH="$2"
            shift 2
            ;;
        --trust)
            TRUST=true
            shift
            ;;
        *)
            echo "알 수 없는 옵션: $1" >&2
            echo "사용법: $0 [--keychain PATH] [--trust]" >&2
            exit 1
            ;;
    esac
done

if [[ -f "$KEYCHAIN_PATH" ]] && security find-certificate -c "$IDENTITY_NAME" "$KEYCHAIN_PATH" &>/dev/null; then
    echo "✓ '$IDENTITY_NAME' 이 이미 ${KEYCHAIN_PATH} 에 있다. 건너뛴다."
    exit 0
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# ── 1. 전용 keychain ─────────────────────────────────────────────────────
KC_PASS="$(openssl rand -hex 24)"
if [[ ! -f "$KEYCHAIN_PATH" ]]; then
    echo "→ keychain 생성: $KEYCHAIN_PATH"
    security create-keychain -p "$KC_PASS" "$KEYCHAIN_PATH"
else
    echo "✗ $KEYCHAIN_PATH 가 이미 있는데 identity 가 없다. 지우고 다시 실행하라:" >&2
    echo "  security delete-keychain \"$KEYCHAIN_PATH\"" >&2
    exit 1
fi
# 자동 잠금 끔 (timeout 없음)
security set-keychain-settings "$KEYCHAIN_PATH"
security unlock-keychain -p "$KC_PASS" "$KEYCHAIN_PATH"
# 암호를 login keychain 에 저장. `security` 자신이 만든 항목이라 읽을 때 프롬프트가 없다.
security add-generic-password -U -s "$PASS_SERVICE" -a "$USER" -w "$KC_PASS" -T /usr/bin/security

# ── 2. self-signed 인증서 ─────────────────────────────────────────────────
cat > "$WORK/ext.cnf" <<'EOF'
[req]
distinguished_name = dn
prompt = no
[dn]
CN = changmoon-dev
[v3_codesign]
basicConstraints = CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
EOF
openssl genrsa -out "$WORK/key.pem" 2048 2>/dev/null
openssl req -new -x509 -key "$WORK/key.pem" -out "$WORK/cert.pem" -days 3650 \
    -subj "/CN=${IDENTITY_NAME}" -extensions v3_codesign -config "$WORK/ext.cnf" 2>/dev/null
P12_PASS="$(openssl rand -hex 16)"
# macOS security 는 OpenSSL 3+ 기본 p12 암호화를 못 읽는다 → -legacy
openssl pkcs12 -export -legacy -in "$WORK/cert.pem" -inkey "$WORK/key.pem" \
    -out "$WORK/cert.p12" -passout "pass:${P12_PASS}" -name "$IDENTITY_NAME" 2>/dev/null

echo "→ identity import"
security import "$WORK/cert.p12" -k "$KEYCHAIN_PATH" -P "$P12_PASS" -T /usr/bin/codesign
# codesign 이 프롬프트 없이 key 를 쓰도록 partition list 설정
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KEYCHAIN_PATH" >/dev/null

# ── 3. user keychain search list 에 추가 (codesign 이 identity 를 찾도록) ──────
CURRENT=()
while IFS= read -r kc; do
    CURRENT+=("$kc")
done < <(security list-keychains -d user | sed -e 's/^ *"//' -e 's/"$//')
if ! printf '%s\n' "${CURRENT[@]}" | grep -qxF "$KEYCHAIN_PATH"; then
    security list-keychains -d user -s "${CURRENT[@]}" "$KEYCHAIN_PATH"
fi

# ── 4. (선택) trust ───────────────────────────────────────────────────────
if [[ "$TRUST" == true ]]; then
    echo "→ trust 설정: macOS 가 GUI 로 암호를 묻는다."
    security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN_PATH" "$WORK/cert.pem"
fi

echo "✓ '$IDENTITY_NAME' 준비 완료 (keychain: $KEYCHAIN_PATH)"
security find-identity -p codesigning "$KEYCHAIN_PATH" | grep -F "\"$IDENTITY_NAME\"" || true
