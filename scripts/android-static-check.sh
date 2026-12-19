#!/usr/bin/env bash
set -euo pipefail
apk_path="${1:?usage: android-static-check.sh <apk> <expected-package> [google-services.json]}"
expected_package="${2:?usage: android-static-check.sh <apk> <expected-package> [google-services.json]}"
google_services="${3:-}"
expected_version_name="${NANA_EXPECTED_VERSION_NAME:-1.0.0}"
expected_version_code="${NANA_EXPECTED_VERSION_CODE:-1}"
aapt_bin="${AAPT:-aapt}"
fail() {
    echo "static check failed: $1" >&2
    exit 1
}
test -f "$apk_path" || fail "apk not found: $apk_path"
badging="$("$aapt_bin" dump badging "$apk_path")"
package_line="$(printf '%s\n' "$badging" | grep -m1 '^package:')" || fail "no package line in badging"
actual_package="$(printf '%s\n' "$package_line" | sed -n "s/^package: name='\([^']*\)'.*/\1/p")"
actual_version_code="$(printf '%s\n' "$package_line" | grep -o "versionCode='[^']*'" | head -1 | cut -d"'" -f2)"
actual_version_name="$(printf '%s\n' "$package_line" | grep -o " versionName='[^']*'" | head -1 | cut -d"'" -f2)"
test "$actual_package" = "$expected_package" || fail "package $actual_package != $expected_package"
test "$actual_version_code" = "$expected_version_code" || fail "versionCode $actual_version_code != $expected_version_code"
test "$actual_version_name" = "$expected_version_name" || fail "versionName $actual_version_name != $expected_version_name"
required_abi="${NANA_REQUIRED_ABI:-arm64-v8a}"
native_code_line="$(printf '%s\n' "$badging" | grep -m1 '^native-code:' || true)"
test -n "$native_code_line" || fail "no native-code line in badging (APK has no native libraries)"
printf '%s\n' "$native_code_line" | grep -q "'$required_abi'" || fail "native-code $native_code_line does not include $required_abi"
python3 -c 'import sys, zipfile; names = zipfile.ZipFile(sys.argv[1]).namelist(); sys.exit(0 if ("lib/" + sys.argv[2] + "/libmain.so") in names else 1)' "$apk_path" "$required_abi" || fail "lib/$required_abi/libmain.so missing from apk"
sdk_version="$(printf '%s\n' "$badging" | sed -n "s/^sdkVersion:'\([0-9]*\)'.*/\1/p" | head -1)"
test -n "$sdk_version" || fail "no sdkVersion in badging"
test "$sdk_version" -le 26 || fail "sdkVersion $sdk_version > 26"
permissions="$("$aapt_bin" dump permissions "$apk_path")"
required_permissions="${NANA_REQUIRED_PERMISSIONS:-INTERNET POST_NOTIFICATIONS WAKE_LOCK FOREGROUND_SERVICE RECORD_AUDIO}"
for short_name in $required_permissions; do
    permission="android.permission.$short_name"
    printf '%s\n' "$permissions" | grep -q "uses-permission: name='$permission'" || fail "missing permission $permission"
done
if test -n "$google_services"; then
    test -f "$google_services" || fail "google-services.json not found: $google_services"
    services_package="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["client"][0]["client_info"]["android_client_info"]["package_name"])' "$google_services")"
    services_project="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["project_info"]["project_id"])' "$google_services")"
    test "$services_package" = "$expected_package" || fail "google-services package $services_package != $expected_package"
    test "$services_project" = "nana-imut-37a2b" || fail "google-services project $services_project != nana-imut-37a2b"
fi
echo "static check ok: $actual_package versionName=$actual_version_name versionCode=$actual_version_code"
