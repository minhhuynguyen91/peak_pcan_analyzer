#!/usr/bin/env bash
set -euo pipefail

VERSION="v0.1.0"
REQUESTED_PLATFORMS=()

usage() {
    cat <<'EOF'
Usage: ./package_all.sh [VERSION] [PLATFORM ...]

Builds release packages for the requested platforms.

Arguments:
  VERSION     Package version tag (default: v0.1.0)
  PLATFORM    One or more of: macos, linux, windows, all
              When omitted, selects the platforms buildable on this host:
                macOS  -> macos windows
                Linux  -> linux windows
                Windows -> windows
              Linux can also be requested on macOS with cross and Docker installed.

Examples:
  ./package_all.sh
  ./package_all.sh v0.1.0
  ./package_all.sh v0.1.0 all
  ./package_all.sh v0.1.0 macos windows

Environment:
  PACKAGE_ALL_FAIL_FAST=1  Stop on the first packaging failure (default: 1)
EOF
}

is_platform_name() {
    case "$1" in
        macos|linux|windows|all) return 0 ;;
        *) return 1 ;;
    esac
}

# Parse arguments: optional version followed by optional platform names.
if [ "$#" -gt 0 ] && ! is_platform_name "$1"; then
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            echo "❌ Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            VERSION="$1"
            shift
            ;;
    esac
fi

while [ "$#" -gt 0 ]; do
    if ! is_platform_name "$1"; then
        echo "❌ Unknown platform or argument: $1" >&2
        usage >&2
        exit 2
    fi
    REQUESTED_PLATFORMS+=("$1")
    shift
done

HOST_KERNEL="$(uname -s)"
HOST_OS="unknown"
case "${HOST_KERNEL}" in
    Darwin) HOST_OS="macos" ;;
    Linux) HOST_OS="linux" ;;
    MINGW*|MSYS*|CYGWIN*) HOST_OS="windows" ;;
esac

if [ "${#REQUESTED_PLATFORMS[@]}" -eq 0 ]; then
    case "${HOST_OS}" in
        macos)
            REQUESTED_PLATFORMS=("macos" "windows")
            ;;
        linux)
            REQUESTED_PLATFORMS=("linux" "windows")
            ;;
        windows)
            REQUESTED_PLATFORMS=("windows")
            ;;
        *)
            echo "❌ Unsupported host platform: ${HOST_KERNEL}" >&2
            exit 1
            ;;
    esac
fi

# Expand "all" into the concrete package scripts.
PLATFORMS=()
for platform in "${REQUESTED_PLATFORMS[@]}"; do
    if [ "${platform}" = "all" ]; then
        for candidate in macos linux windows; do
            already_added=false
            for existing in "${PLATFORMS[@]:-}"; do
                if [ "${existing}" = "${candidate}" ]; then
                    already_added=true
                    break
                fi
            done
            if [ "${already_added}" = false ]; then
                PLATFORMS+=("${candidate}")
            fi
        done
    else
        already_added=false
        for existing in "${PLATFORMS[@]:-}"; do
            if [ "${existing}" = "${platform}" ]; then
                already_added=true
                break
            fi
        done
        if [ "${already_added}" = false ]; then
            PLATFORMS+=("${platform}")
        fi
    fi
done

platform_supported() {
    case "$1" in
        macos)
            [ "${HOST_OS}" = "macos" ]
            ;;
        linux)
            [ "${HOST_OS}" = "linux" ] || [ "${HOST_OS}" = "macos" ]
            ;;
        windows)
            [ "${HOST_OS}" = "macos" ] || [ "${HOST_OS}" = "linux" ] || [ "${HOST_OS}" = "windows" ]
            ;;
        *)
            false
            ;;
    esac
}

platform_script() {
    case "$1" in
        macos) printf '%s\n' "package_macos.sh" ;;
        linux) printf '%s\n' "package_linux.sh" ;;
        windows) printf '%s\n' "package_windows.sh" ;;
    esac
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${script_dir}"
fail_fast="${PACKAGE_ALL_FAIL_FAST:-1}"

echo "🚀 PCAN-USB Pro FD Analysis multi-platform packager"
echo "   Version: ${VERSION}"
echo "   Host:    ${HOST_KERNEL} (${HOST_OS})"
echo "   Targets: ${PLATFORMS[*]}"
echo

PACKAGED=()
SKIPPED=()
FAILED=()

for platform in "${PLATFORMS[@]}"; do
    script="$(platform_script "${platform}")"
    script_path="${script_dir}/${script}"

    if ! platform_supported "${platform}"; then
        echo "⏭️  Skipping ${platform}: requires a ${platform} host (current host: ${HOST_OS})."
        SKIPPED+=("${platform}")
        continue
    fi

    if [ ! -f "${script_path}" ]; then
        echo "❌ Missing packaging script: ${script_path}" >&2
        FAILED+=("${platform}")
        if [ "${fail_fast}" = "1" ]; then
            exit 1
        fi
        continue
    fi

    echo "📦 Packaging ${platform} (${script})..."
    if bash "${script_path}" "${VERSION}"; then
        PACKAGED+=("${platform}")
    else
        echo "❌ Packaging failed for ${platform}." >&2
        FAILED+=("${platform}")
        if [ "${fail_fast}" = "1" ]; then
            exit 1
        fi
    fi
    echo
done

echo "📋 Packaging summary (${VERSION})"
if [ "${#PACKAGED[@]}" -gt 0 ]; then
    echo "   Packaged: ${PACKAGED[*]}"
fi
if [ "${#SKIPPED[@]}" -gt 0 ]; then
    echo "   Skipped:  ${SKIPPED[*]}"
fi
if [ "${#FAILED[@]}" -gt 0 ]; then
    echo "   Failed:   ${FAILED[*]}"
fi

if [ -d "${script_dir}/dist" ]; then
    echo "   Artifacts in dist/:"
    find "${script_dir}/dist" -maxdepth 1 -mindepth 1 \( -name "pcan_pro_fd_analysis-${VERSION}-*" -o -name "PCAN-USB Pro FD Analysis.app" \) -print | sort | sed 's|^|     - |'
fi

if [ "${#FAILED[@]}" -gt 0 ]; then
    exit 1
fi

exit 0
