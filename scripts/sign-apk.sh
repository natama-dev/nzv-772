#!/usr/bin/env bash
set -euo pipefail
unsigned_apk="${1:?usage: sign-apk.sh <unsigned-apk> <alias> <signed-apk> <expected-package>}"
alias_name="${2:?usage: sign-apk.sh <unsigned-apk> <alias> <signed-apk> <expected-package>}"
signed_apk="${3:?usage: sign-apk.sh <unsigned-apk> <alias> <signed-apk> <expected-package>}"
expected_package="${4:?usage: sign-apk.sh <unsigned-apk> <alias> <signed-apk> <expected-package>}"
signing_dir="${NANA_SIGNING_DIR:-$HOME/workspace/nana-imut-build/signing}"
keystore_path="${NANA_KEYSTORE:-$signing_dir/nana-release.keystore}"
store_pass_file="${NANA_STORE_PASS_FILE:-$signing_dir/keystore-password.txt}"
key_pass_file="${NANA_KEY_PASS_FILE:-$store_pass_file}"
build_tools_dir="${ANDROID_BUILD_TOOLS:-$HOME/workspace/nana-imut-build/android-sdk/build-tools/35.0.0}"
apksigner_bin="${APKSIGNER:-$build_tools_dir/apksigner}"
aapt_bin="${AAPT:-$build_tools_dir/aapt}"
zipalign_bin="${ZIPALIGN:-$build_tools_dir/zipalign}"
script_dir="$(cd "$(dirname "$0")" && pwd)"
test -f "$unsigned_apk" || { echo "unsigned apk not found: $unsigned_apk" >&2; exit 1; }
test -f "$keystore_path" || { echo "keystore not found: $keystore_path" >&2; exit 1; }
test -f "$store_pass_file" || { echo "store password file not found" >&2; exit 1; }
test -f "$key_pass_file" || { echo "key password file not found for alias $alias_name" >&2; exit 1; }
mkdir -p "$(dirname "$signed_apk")"
aligned_apk="$(mktemp --suffix=.apk)"
trap 'rm -f "$aligned_apk"' EXIT
"$zipalign_bin" -f -p 4 "$unsigned_apk" "$aligned_apk"
key_pass_args=()
if test -n "${NANA_KEY_PASS_FILE:-}"; then
    key_pass_args=(--key-pass "file:$key_pass_file")
fi
"$apksigner_bin" sign \
    --ks "$keystore_path" \
    --ks-key-alias "$alias_name" \
    --ks-pass "file:$store_pass_file" \
    "${key_pass_args[@]}" \
    --out "$signed_apk" \
    "$aligned_apk"
rm -f "$signed_apk.idsig"
"$apksigner_bin" verify --verbose --print-certs "$signed_apk"
AAPT="$aapt_bin" "$script_dir/android-static-check.sh" "$signed_apk" "$expected_package"
sha256sum "$signed_apk"
echo "signed apk ready: $signed_apk"
