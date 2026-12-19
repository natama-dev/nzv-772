#!/usr/bin/env bash
set -euo pipefail
apk_path="${1:?usage: android-static-check.sh <apk> <expected-package> [google-services.json]}"
expected_package="${2:?usage: android-static-check.sh <apk> <expected-package> [google-services.json]}"
google_services="${3:-}"
expected_version_name="${NANA_EXPECTED_VERSION_NAME:-1.0.0}"
expected_version_code="${NANA_EXPECTED_VERSION_CODE:-1}"
aapt_bin="${AAPT:-aapt}"
aapt_dir="$(dirname "$aapt_bin")"
if test -n "${AAPT2:-}"; then
    aapt2_bin="$AAPT2"
elif test -x "$aapt_dir/aapt2"; then
    aapt2_bin="$aapt_dir/aapt2"
else
    aapt2_bin="aapt2"
fi
if test -n "${DEXDUMP:-}"; then
    dexdump_bin="$DEXDUMP"
elif test -x "$aapt_dir/dexdump"; then
    dexdump_bin="$aapt_dir/dexdump"
else
    dexdump_bin="dexdump"
fi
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

work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT
"$aapt2_bin" dump resources "$apk_path" > "$work_dir/resources.txt"
python3 - "$work_dir/resources.txt" "${NANA_REQUIRE_GOOGLE_APP_ID:-0}" <<'PYEOF'
import re, sys
path, require_google = sys.argv[1], sys.argv[2] == "1"
entries = {}
current = None
for line in open(path, errors="replace"):
    match = re.match(r"\s*resource 0x[0-9a-fA-F]+ (\S+)\s*$", line)
    if match:
        current = match.group(1)
        entries.setdefault(current, [])
        continue
    file_match = re.match(r"\s*\(([^)]*)\) \(file\) (\S+)", line)
    if file_match and current:
        entries[current].append((file_match.group(1), file_match.group(2)))
def fail(message):
    print(f"static check failed: {message}", file=sys.stderr)
    sys.exit(1)
for name in ("drawable/ic_launcher_foreground", "drawable/ic_launcher_background"):
    files = [path for _, path in entries.get(name, [])]
    if not any(path.endswith(".png") for path in files):
        fail(f"{name} is not a PNG (stock template vector shipped?) files={files}")
launcher = entries.get("mipmap/ic_launcher", [])
if not any(path.endswith(".png") for _, path in launcher):
    fail(f"mipmap/ic_launcher has no PNG density entry files={launcher}")
if not any(config.startswith("anydpi") for config, _ in launcher):
    fail(f"mipmap/ic_launcher has no anydpi adaptive entry files={launcher}")
if require_google and "string/google_app_id" not in entries:
    fail("google_app_id resource missing (google-services plugin not applied)")
print("resource assertions ok")
PYEOF
python3 - "$apk_path" "$required_abi" "$work_dir" <<'PYEOF'
import sys, zipfile
apk_path, abi, work_dir = sys.argv[1], sys.argv[2], sys.argv[3]
archive = zipfile.ZipFile(apk_path)
names = archive.namelist()
dex_names = [name for name in names if name.startswith("classes") and name.endswith(".dex")]
if not dex_names:
    print("static check failed: no classes.dex in apk", file=sys.stderr)
    sys.exit(1)
for name in dex_names:
    data = archive.read(name)
    if b"\x08nana_app\x00" in data:
        print("static check failed: dex loads library 'nana_app' but the APK ships libmain.so", file=sys.stderr)
        sys.exit(1)
    with open(f"{work_dir}/{name}", "wb") as handle:
        handle.write(data)
with open(f"{work_dir}/libmain.so", "wb") as handle:
    handle.write(archive.read(f"lib/{abi}/libmain.so"))
print("dex extract ok")
PYEOF

required_classes="${NANA_REQUIRED_CLASSES:-dev/dioxus/main/MainActivity}"
: > "$work_dir/dex-classes.txt"
for dex_file in "$work_dir"/classes*.dex; do
    "$dexdump_bin" "$dex_file" 2>/dev/null | grep 'Class descriptor' >> "$work_dir/dex-classes.txt" || true
done
for class_name in $required_classes; do
    grep -q "'L$class_name;'" "$work_dir/dex-classes.txt" || fail "required class L$class_name; missing from dex"
done

"$aapt_bin" dump xmltree "$apk_path" AndroidManifest.xml > "$work_dir/manifest-tree.txt" 2>/dev/null || fail "aapt dump xmltree failed"
python3 - "$work_dir/manifest-tree.txt" "$work_dir/dex-classes.txt" <<'PYEOF' || fail "manifest component class missing from dex"
import re
import sys

tree = open(sys.argv[1], errors="replace").read().splitlines()
dex = open(sys.argv[2], errors="replace").read()
components = {"activity", "activity-alias", "service", "provider", "receiver"}
current = None
missing = []
for line in tree:
    element = re.match(r"\s*E: (\S+)", line)
    if element:
        current = element.group(1)
        continue
    attr = re.search(r'A: android:name\([^)]*\)="([^"]+)"', line)
    if attr and current in components:
        name = attr.group(1)
        if "." not in name:
            continue
        descriptor = "'L" + name.replace(".", "/") + ";'"
        if descriptor not in dex:
            missing.append(name)
        current = None
if missing:
    print("manifest components missing from dex: " + ", ".join(missing))
    sys.exit(1)
print("manifest components ok")
PYEOF

if test "${NANA_REQUIRE_JNI_ONLOAD:-0}" = "1"; then
    if command -v readelf >/dev/null 2>&1; then
        readelf -Ws "$work_dir/libmain.so" > "$work_dir/symbols.txt" 2>/dev/null || true
        grep -q ' JNI_OnLoad$' "$work_dir/symbols.txt" || fail "libmain.so does not export JNI_OnLoad"
    elif command -v nm >/dev/null 2>&1; then
        nm -D "$work_dir/libmain.so" > "$work_dir/symbols.txt" 2>/dev/null || true
        grep -q ' T JNI_OnLoad$' "$work_dir/symbols.txt" || fail "libmain.so does not export JNI_OnLoad"
    else
        fail "neither readelf nor nm available for JNI_OnLoad check"
    fi
fi

echo "static check ok: $actual_package versionName=$actual_version_name versionCode=$actual_version_code"
