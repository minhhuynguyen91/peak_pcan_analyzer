#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-v0.1.0}"
APP_NAME="pcan_pro_fd_analysis"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOST_KERNEL="$(uname -s)"
TARGET=""

cd "${SCRIPT_DIR}"

if [ "${HOST_KERNEL}" = "Linux" ]; then
    ARCH="$(uname -m)"
    BIN_PATH="target/release/${APP_NAME}"
elif [ "${HOST_KERNEL}" = "Darwin" ]; then
    TARGET="x86_64-unknown-linux-gnu"
    ARCH="x86_64"
    if ! command -v cross >/dev/null 2>&1; then
        echo "❌ Cross-compiling Linux packages from macOS requires 'cross' and Docker." >&2
        echo "   Install cross with: cargo install cross --locked" >&2
        exit 1
    fi
    BIN_PATH="target/${TARGET}/release/${APP_NAME}"
else
    echo "❌ Linux packaging requires a Linux host or macOS with cross and Docker." >&2
    exit 1
fi

STAGE_NAME="${APP_NAME}-${VERSION}-linux-${ARCH}"
DIST_DIR="dist/${STAGE_NAME}"
TAR_FILE="dist/${STAGE_NAME}.tar.gz"

if [ -n "${TARGET}" ]; then
    echo "🔨 Cross-compiling Linux release executable (${TARGET})..."
    CARGO_PROFILE_RELEASE_STRIP=symbols cross build --release --target "${TARGET}"
else
    echo "🔨 Building Linux release executable..."
    CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --release
fi

echo "📦 Assembling Linux package in ${DIST_DIR}..."
rm -rf "${DIST_DIR}" "${TAR_FILE}"
mkdir -p "${DIST_DIR}/docs"

cp "${BIN_PATH}" "${DIST_DIR}/${APP_NAME}"

chmod +x "${DIST_DIR}/${APP_NAME}"

if [ "${HOST_KERNEL}" = "Linux" ] && ldd "${DIST_DIR}/${APP_NAME}" 2>/dev/null | grep -q "libpcanbasic"; then
    echo "❌ Release binary must not link against libpcanbasic.so (PCAN-Basic is loaded at runtime)." >&2
    exit 1
fi

cp "README.md" "${DIST_DIR}/README.md"
if [ -f "LICENSE" ]; then
    cp "LICENSE" "${DIST_DIR}/LICENSE"
fi

cp "docs/CONTROL_API.md" "docs/PANEL_DESIGNER.md" "${DIST_DIR}/docs/"
cp -R "docs/examples" "docs/scripts" "${DIST_DIR}/docs/"

cat > "${DIST_DIR}/${APP_NAME}.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=PCAN-USB Pro FD Analysis
Comment=Analyze CAN, CAN FD, and LIN traffic from PEAK PCAN-USB Pro FD hardware
Exec=pcan_pro_fd_analysis
Icon=applications-engineering
Terminal=false
Categories=Development;Utility;
StartupWMClass=pcan_pro_fd_analysis
EOF

cat > "${DIST_DIR}/install_desktop.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_NAME="pcan_pro_fd_analysis"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
DOC_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/doc/${APP_NAME}"

mkdir -p "${BIN_DIR}" "${APPS_DIR}" "${DOC_DIR}"
install -m 755 "${SCRIPT_DIR}/${APP_NAME}" "${BIN_DIR}/${APP_NAME}"

sed "s|^Exec=.*|Exec=${BIN_DIR}/${APP_NAME}|" \
    "${SCRIPT_DIR}/${APP_NAME}.desktop" > "${APPS_DIR}/${APP_NAME}.desktop"
chmod 644 "${APPS_DIR}/${APP_NAME}.desktop"

if [ -d "${SCRIPT_DIR}/docs" ]; then
    cp -R "${SCRIPT_DIR}/docs/." "${DOC_DIR}/"
fi
if [ -f "${SCRIPT_DIR}/README.md" ]; then
    cp "${SCRIPT_DIR}/README.md" "${DOC_DIR}/README.md"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APPS_DIR}" >/dev/null 2>&1 || true
fi

echo "Installed ${APP_NAME} to ${BIN_DIR}/${APP_NAME}"
echo "Desktop entry installed at ${APPS_DIR}/${APP_NAME}.desktop"
EOF
chmod +x "${DIST_DIR}/install_desktop.sh"

echo "🗜️  Creating ${TAR_FILE}..."
tar -czf "${TAR_FILE}" -C dist "${STAGE_NAME}"

echo "🎉 Done! Ready to upload: ${TAR_FILE}"
