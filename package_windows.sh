#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-v0.1.0}"
APP_NAME="pcan_pro_fd_analysis"
TARGET="x86_64-pc-windows-msvc"
DIST_DIR="dist/${APP_NAME}-${VERSION}-windows-x64"
ZIP_FILE="dist/${APP_NAME}-${VERSION}-windows-x64.zip"

echo "🔨 Building Windows release executable (${TARGET})..."
cargo xwin build --release --target "${TARGET}"

echo "📦 Assembling release package in ${DIST_DIR}..."
rm -rf "${DIST_DIR}" "${ZIP_FILE}"
mkdir -p "${DIST_DIR}"

cp "target/${TARGET}/release/${APP_NAME}.exe" "${DIST_DIR}/"

if [ -f "README.md" ]; then
    cp "README.md" "${DIST_DIR}/"
fi

if [ -f "lib/x64/PCANBasic.dll" ]; then
    cp "lib/x64/PCANBasic.dll" "${DIST_DIR}/"
    echo "✅ Bundled PCANBasic.dll from lib/x64/"
else
    echo "⚠️  Note: lib/x64/PCANBasic.dll not found (Windows PCs will use C:\\Windows\\System32\\PCANBasic.dll)."
fi

if [ -f "lib/x64/PLinApi.dll" ]; then
    cp "lib/x64/PLinApi.dll" "${DIST_DIR}/"
    echo "✅ Bundled PLinApi.dll from lib/x64/"
else
    echo "⚠️  Note: lib/x64/PLinApi.dll not found (LIN requires the PEAK LIN driver or PLinApi.dll beside the application)."
fi

echo "🗜️  Creating ${ZIP_FILE}..."
(cd dist && zip -r "${APP_NAME}-${VERSION}-windows-x64.zip" "${APP_NAME}-${VERSION}-windows-x64")

echo "🎉 Done! Ready to upload: ${ZIP_FILE}"
