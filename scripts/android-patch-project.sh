#!/usr/bin/env bash
set -euo pipefail
gradle_root="${1:?usage: android-patch-project.sh <gradle-root> <nobar|host> <versionName> <versionCode>}"
kind="${2:?usage: android-patch-project.sh <gradle-root> <nobar|host> <versionName> <versionCode>}"
version_name="${3:?usage: android-patch-project.sh <gradle-root> <nobar|host> <versionName> <versionCode>}"
version_code="${4:?usage: android-patch-project.sh <gradle-root> <nobar|host> <versionName> <versionCode>}"
script_dir="$(cd "$(dirname "$0")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
app_gradle="$gradle_root/app/build.gradle.kts"
root_gradle="$gradle_root/build.gradle.kts"
app_res="$gradle_root/app/src/main/res"
test -f "$app_gradle" || { echo "patch failed: $app_gradle missing" >&2; exit 1; }
test -d "$app_res" || { echo "patch failed: $app_res missing" >&2; exit 1; }

python3 - "$app_gradle" "$version_name" "$version_code" <<'PYEOF'
import re, sys
path, version_name, version_code = sys.argv[1], sys.argv[2], sys.argv[3]
text = open(path).read()
text, n_code = re.subn(r'versionCode\s*=?\s*\d+', f'versionCode = {version_code}', text, count=1)
text, n_name = re.subn(r'versionName\s*=?\s*"[^"]*"', f'versionName = "{version_name}"', text, count=1)
if n_code == 0 or n_name == 0:
    text = text.replace('defaultConfig {', f'defaultConfig {{\n        versionCode = {version_code}\n        versionName = "{version_name}"', 1)
open(path, 'w').write(text)
final = open(path).read()
assert f'versionCode = {version_code}' in final, 'versionCode patch failed'
assert f'versionName = "{version_name}"' in final, 'versionName patch failed'
print(f'version patch ok: {version_name}/{version_code}')
PYEOF

case "$kind" in
    nobar) icon_src="$repo_root/apps/nana-app/android/src/main/res" ;;
    host) icon_src="$repo_root/apps/nana-host-app/android/res" ;;
    *) echo "patch failed: unknown kind $kind" >&2; exit 1 ;;
esac
test -d "$icon_src" || { echo "patch failed: icon source $icon_src missing" >&2; exit 1; }

rm -f "$app_res/drawable/ic_launcher_background.xml" \
      "$app_res/drawable/ic_launcher_foreground.xml" \
      "$app_res/drawable-v24/ic_launcher_foreground.xml" \
      "$app_res/drawable-v24/ic_launcher_background.xml"
rm -f "$app_res"/mipmap-*/ic_launcher.webp "$app_res"/mipmap-*/ic_launcher_round.webp
for density in mdpi hdpi xhdpi xxhdpi xxxhdpi; do
    mkdir -p "$app_res/mipmap-$density"
    cp "$icon_src/mipmap-$density/ic_launcher.png" "$app_res/mipmap-$density/ic_launcher.png"
    cp "$icon_src/mipmap-$density/ic_launcher_round.png" "$app_res/mipmap-$density/ic_launcher_round.png"
done
mkdir -p "$app_res/drawable" "$app_res/mipmap-anydpi-v26"
cp "$icon_src/drawable/ic_launcher_background.png" "$app_res/drawable/ic_launcher_background.png"
cp "$icon_src/drawable/ic_launcher_foreground.png" "$app_res/drawable/ic_launcher_foreground.png"
cp "$icon_src/mipmap-anydpi-v26/ic_launcher.xml" "$app_res/mipmap-anydpi-v26/ic_launcher.xml"
cp "$icon_src/mipmap-anydpi-v26/ic_launcher_round.xml" "$app_res/mipmap-anydpi-v26/ic_launcher_round.xml"
for required in \
    "$app_res/drawable/ic_launcher_foreground.png" \
    "$app_res/drawable/ic_launcher_background.png" \
    "$app_res/mipmap-anydpi-v26/ic_launcher.xml" \
    "$app_res/mipmap-anydpi-v26/ic_launcher_round.xml" \
    "$app_res/mipmap-xxxhdpi/ic_launcher.png" \
    "$app_res/mipmap-xxxhdpi/ic_launcher_round.png"; do
    test -f "$required" || { echo "patch failed: icon file missing after copy: $required" >&2; exit 1; }
done
test ! -f "$app_res/drawable-v24/ic_launcher_foreground.xml" || { echo "patch failed: template foreground vector still present" >&2; exit 1; }
test ! -f "$app_res/drawable/ic_launcher_background.xml" || { echo "patch failed: template background vector still present" >&2; exit 1; }
echo "icon patch ok: $kind"
ls "$app_res/drawable" "$app_res/mipmap-anydpi-v26" "$app_res/mipmap-xxxhdpi"

if test "$kind" = "nobar"; then
    cp "$repo_root/apps/nana-app/google-services.json" "$gradle_root/app/google-services.json"
    python3 - "$root_gradle" "$app_gradle" <<'PYEOF'
import sys
root_path, app_path = sys.argv[1], sys.argv[2]
root = open(root_path).read()
if 'com.google.gms:google-services' not in root:
    marker = 'classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.0.20")'
    assert marker in root, 'kotlin classpath marker missing in root build.gradle.kts'
    root = root.replace(marker, marker + '\n        classpath("com.google.gms:google-services:4.4.2")', 1)
    open(root_path, 'w').write(root)
app = open(app_path).read()
if 'com.google.gms.google-services' not in app:
    marker = 'id("org.jetbrains.kotlin.android")'
    assert marker in app, 'kotlin plugin marker missing in app build.gradle.kts'
    app = app.replace(marker, marker + '\n    id("com.google.gms.google-services")', 1)
    open(app_path, 'w').write(app)
assert 'com.google.gms:google-services:4.4.2' in open(root_path).read(), 'google-services classpath patch failed'
assert 'com.google.gms.google-services' in open(app_path).read(), 'google-services plugin patch failed'
print('google-services patch ok')
PYEOF
fi
rm -rf "$gradle_root/app/build" "$gradle_root/build"
echo "android project patch ok: $kind $version_name/$version_code"
