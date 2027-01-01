#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-v0.1.0}"
VERSION_NUMBER="${VERSION#v}"
APP_NAME="pcan_pro_fd_analysis"
BUNDLE_NAME="PCAN-USB Pro FD Analysis.app"
DIST_DIR="dist"
APP_DIR="${DIST_DIR}/${BUNDLE_NAME}"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/pcan-macos-package.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

echo "🔎 Detecting installed macOS Rust targets..."
INSTALLED_TARGETS="$(rustup target list --installed 2>/dev/null || true)"
HOST_TRIPLE="$(rustc -vV | awk '/^host: /{print $2}')"

TARGETS=""
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    if printf '%s\n' "${INSTALLED_TARGETS}" | grep -qx "${target}"; then
        TARGETS="${TARGETS} ${target}"
    fi
done
TARGETS="$(printf '%s' "${TARGETS}" | sed 's/^ *//')"

if [ -z "${TARGETS}" ]; then
    echo "⚠️  rustup target list unavailable; building host target ${HOST_TRIPLE}."
    TARGETS="${HOST_TRIPLE}"
fi

TARGET_COUNT=0
BINARIES=()
for target in ${TARGETS}; do
    TARGET_COUNT=$((TARGET_COUNT + 1))
    echo "🔨 Building macOS release executable (${target})..."
    cargo build --release --target "${target}"
    BINARIES+=("target/${target}/release/${APP_NAME}")
done

mkdir -p "${WORK_DIR}/bin"
if [ "${TARGET_COUNT}" -ge 2 ]; then
    echo "🧬 Creating universal binary with lipo..."
    lipo -create "${BINARIES[@]}" -output "${WORK_DIR}/bin/${APP_NAME}"
    ARCH_LABEL="universal"
else
    cp "${BINARIES[0]}" "${WORK_DIR}/bin/${APP_NAME}"
    case "${TARGETS}" in
        *aarch64-apple-darwin*) ARCH_LABEL="arm64" ;;
        *x86_64-apple-darwin*) ARCH_LABEL="x86_64" ;;
        *) ARCH_LABEL="$(uname -m)" ;;
    esac
fi
chmod +x "${WORK_DIR}/bin/${APP_NAME}"

echo "📦 Assembling ${APP_DIR}..."
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources/docs"
cp "${WORK_DIR}/bin/${APP_NAME}" "${APP_DIR}/Contents/MacOS/${APP_NAME}"

cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>PCAN-USB Pro FD Analysis</string>
    <key>CFBundleExecutable</key>
    <string>${APP_NAME}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.inhouse.pcanprofdanalysis</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>PCAN-USB Pro FD Analysis</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION_NUMBER}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION_NUMBER}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF
plutil -lint "${APP_DIR}/Contents/Info.plist" >/dev/null

echo "🎨 Building AppIcon.icns with iconutil..."
ICON_SOURCE="assets/AppIcon.png"
if [ ! -f "${ICON_SOURCE}" ]; then
    echo "❌ Missing icon source: ${ICON_SOURCE}" >&2
    exit 1
fi
ICONSET_DIR="${WORK_DIR}/AppIcon.iconset"
mkdir -p "${ICONSET_DIR}"
for entry in \
    "16 icon_16x16" \
    "32 icon_16x16@2x" \
    "32 icon_32x32" \
    "64 icon_32x32@2x" \
    "128 icon_128x128" \
    "256 icon_128x128@2x" \
    "256 icon_256x256" \
    "512 icon_256x256@2x" \
    "512 icon_512x512" \
    "1024 icon_512x512@2x"; do
    size="${entry%% *}"
    name="${entry#* }"
    sips -z "${size}" "${size}" "${ICON_SOURCE}" --out "${ICONSET_DIR}/${name}.png" >/dev/null
done
iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"

cp "README.md" "${APP_DIR}/Contents/Resources/README.md"
if [ -f "LICENSE" ]; then
    cp "LICENSE" "${APP_DIR}/Contents/Resources/LICENSE"
fi
cp "docs/CONTROL_API.md" "docs/PANEL_DESIGNER.md" "${APP_DIR}/Contents/Resources/docs/"
cp -R "docs/examples" "docs/scripts" "${APP_DIR}/Contents/Resources/docs/"

echo "🔏 Ad-hoc code signing ${APP_DIR}..."
xattr -cr "${APP_DIR}" 2>/dev/null || true
codesign --force --deep --sign - "${APP_DIR}"

ZIP_FILE="${DIST_DIR}/${APP_NAME}-${VERSION}-macos-${ARCH_LABEL}.zip"
rm -f "${ZIP_FILE}"
echo "🗜️  Creating ${ZIP_FILE} with ditto..."
ditto -c -k --sequesterRsrc --keepParent "${APP_DIR}" "${ZIP_FILE}"

echo "🎉 Done! App bundle: ${APP_DIR}"
echo "🎉 Done! Ready to upload: ${ZIP_FILE}"
