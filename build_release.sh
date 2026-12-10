#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [ -d "$HOME/.cargo/bin" ]; then
    case ":$PATH:" in
        *":$HOME/.cargo/bin:"*) ;;
        *) export PATH="$HOME/.cargo/bin:$PATH" ;;
    esac
fi

ARCH="$(uname -m 2>/dev/null || echo x86_64)"
case "$ARCH" in
    aarch64|arm64)
        FFMPEG_ARCH="arm64"
        ;;
    *)
        FFMPEG_ARCH="amd64"
        ;;
esac

# 0. Check and download FFmpeg binary if missing
if [ ! -f "third_party/ffmpeg/linux/ffmpeg" ]; then
    echo "[FFmpeg] Linux binary not found in third_party/ffmpeg/linux/ffmpeg. Downloading ($FFMPEG_ARCH)..."
    mkdir -p "third_party/ffmpeg/linux"
    
    DL_URL="https://ffmpeg.martin-riedl.de/redirect/latest/linux/${FFMPEG_ARCH}/release/ffmpeg.zip"
    ZIP_PATH="third_party/ffmpeg/linux/ffmpeg.zip"
    TMP_DIR="third_party/ffmpeg/linux/tmp"
    
    if command -v curl >/dev/null 2>&1; then
        curl --fail -L --retry 2 -o "$ZIP_PATH" "$DL_URL" || true
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$ZIP_PATH" "$DL_URL" || true
    fi
    
    if [ -f "$ZIP_PATH" ]; then
        rm -rf "$TMP_DIR"
        mkdir -p "$TMP_DIR"
        if command -v unzip >/dev/null 2>&1; then
            unzip -q -o "$ZIP_PATH" -d "$TMP_DIR"
        elif command -v python3 >/dev/null 2>&1; then
            python3 -m zipfile -e "$ZIP_PATH" "$TMP_DIR"
        fi
        
        BIN_FOUND="$(find "$TMP_DIR" -type f -name "ffmpeg" 2>/dev/null | head -n 1)"
        if [ -n "$BIN_FOUND" ] && [ -f "$BIN_FOUND" ]; then
            mv -f "$BIN_FOUND" "third_party/ffmpeg/linux/ffmpeg"
            chmod +x "third_party/ffmpeg/linux/ffmpeg"
        fi
        rm -rf "$TMP_DIR" "$ZIP_PATH"
    fi
fi

# 0b. Check and prepare EOS SDK binary if missing
find_eos_linux_bin() {
    for p in \
        "third_party/eos/linux/libEOSSDK-Linux-Shipping.so" \
        "third_party/eos/libEOSSDK-Linux-Shipping.so" \
        "libEOSSDK-Linux-Shipping.so"; do
        if [ -f "$p" ]; then
            echo "$p"
            return 0
        fi
    done
    return 1
}

if ! find_eos_linux_bin >/dev/null; then
    if [ -n "${ANTERIO_EOS_SDK_DIR:-}" ] && [ -d "${ANTERIO_EOS_SDK_DIR}" ]; then
        FOUND_SO="$(find "${ANTERIO_EOS_SDK_DIR}" -type f -name "libEOSSDK-Linux-Shipping.so" 2>/dev/null | head -n 1 || true)"
        if [ -n "$FOUND_SO" ] && [ -f "$FOUND_SO" ]; then
            mkdir -p "third_party/eos/linux"
            cp -f "$FOUND_SO" "third_party/eos/linux/libEOSSDK-Linux-Shipping.so"
            chmod +x "third_party/eos/linux/libEOSSDK-Linux-Shipping.so"
        fi
    fi
fi

if ! find_eos_linux_bin >/dev/null; then
    EOS_ZIP=""
    EOS_ZIP_TEMP=0

    if [ -n "${ANTERIO_EOS_SDK_ZIP:-}" ] && [ -f "${ANTERIO_EOS_SDK_ZIP}" ]; then
        EOS_ZIP="${ANTERIO_EOS_SDK_ZIP}"
    else
        EOS_ZIP="$(find "third_party/eos" -maxdepth 1 -type f \( -name "EOS-SDK*.zip" -o -name "*EOSSDK*.zip" -o -name "*.zip" \) 2>/dev/null | head -n 1 || true)"
        if [ -z "$EOS_ZIP" ]; then
            EOS_ZIP="$(find "." -maxdepth 1 -type f \( -name "EOS-SDK*.zip" -o -name "*EOSSDK*.zip" \) 2>/dev/null | head -n 1 || true)"
        fi
    fi

    if [ -z "$EOS_ZIP" ] && [ -n "${ANTERIO_EOS_SDK_URL:-}" ]; then
        echo "[EOS SDK] Downloading EOS SDK archive from ANTERIO_EOS_SDK_URL..."
        mkdir -p "third_party/eos"
        EOS_DL="third_party/eos/eos_sdk_download.zip"
        if command -v curl >/dev/null 2>&1; then
            curl --fail -L --retry 2 -o "$EOS_DL" "${ANTERIO_EOS_SDK_URL}" || true
        elif command -v wget >/dev/null 2>&1; then
            wget -q -O "$EOS_DL" "${ANTERIO_EOS_SDK_URL}" || true
        fi
        if [ -f "$EOS_DL" ]; then
            if [ -n "${ANTERIO_EOS_SDK_SHA256:-}" ] && command -v sha256sum >/dev/null 2>&1; then
                GOT_SHA="$(sha256sum "$EOS_DL" | awk '{print $1}')"
                if [ "${GOT_SHA,,}" != "${ANTERIO_EOS_SDK_SHA256,,}" ]; then
                    echo "ERROR: EOS SDK SHA-256 mismatch! Expected ${ANTERIO_EOS_SDK_SHA256}, got ${GOT_SHA}"
                    rm -f "$EOS_DL"
                    exit 1
                fi
            fi
            EOS_ZIP="$EOS_DL"
            EOS_ZIP_TEMP=1
        fi
    fi

    if [ -n "$EOS_ZIP" ] && [ -f "$EOS_ZIP" ]; then
        echo "[EOS SDK] Extracting EOS SDK binaries from ${EOS_ZIP}..."
        EOS_TMP="third_party/eos/tmp"
        rm -rf "$EOS_TMP"
        mkdir -p "$EOS_TMP"
        if command -v unzip >/dev/null 2>&1; then
            unzip -q -o "$EOS_ZIP" -d "$EOS_TMP"
        elif command -v python3 >/dev/null 2>&1; then
            python3 -m zipfile -e "$EOS_ZIP" "$EOS_TMP"
        fi

        FOUND_SO="$(find "$EOS_TMP" -type f -name "libEOSSDK-Linux-Shipping.so" 2>/dev/null | head -n 1 || true)"
        if [ -n "$FOUND_SO" ] && [ -f "$FOUND_SO" ]; then
            mkdir -p "third_party/eos/linux"
            mv -f "$FOUND_SO" "third_party/eos/linux/libEOSSDK-Linux-Shipping.so"
            chmod +x "third_party/eos/linux/libEOSSDK-Linux-Shipping.so"
        fi
        FOUND_DLL="$(find "$EOS_TMP" -type f -name "EOSSDK-Win64-Shipping.dll" 2>/dev/null | head -n 1 || true)"
        if [ -n "$FOUND_DLL" ] && [ -f "$FOUND_DLL" ]; then
            mkdir -p "third_party/eos/windows"
            mv -f "$FOUND_DLL" "third_party/eos/windows/EOSSDK-Win64-Shipping.dll"
        fi
        rm -rf "$EOS_TMP"
        if [ "$EOS_ZIP_TEMP" -eq 1 ]; then
            rm -f "$EOS_ZIP"
        fi
    fi
fi

echo ""
echo "[1/3] Checking tools..."
if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: cargo not found in PATH. Install Rust via https://rustup.rs/"
    exit 1
fi

if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
    echo "ERROR: C compiler/linker (cc/gcc/clang) not found in PATH."
    echo "Install build tools (e.g. 'sudo apt install build-essential' on Debian/Ubuntu)."
    exit 1
fi

if [ -f "third_party/ffmpeg/linux/ffmpeg" ]; then
    echo "[FFmpeg] Embedding Linux static binary from third_party/ffmpeg/linux/ffmpeg"
else
    echo "[FFmpeg] Optional third_party/ffmpeg/linux/ffmpeg not found; runtime will look next to binary or in PATH."
fi

EOS_LINUX_BIN="$(find_eos_linux_bin || true)"
if [ -n "$EOS_LINUX_BIN" ]; then
    echo "[EOS SDK] Embedding Linux EOS SDK from ${EOS_LINUX_BIN}"
else
    echo "[EOS SDK] Optional EOS SDK not found; building without embedded EOS."
    echo "          To enable EOS: download EOS C SDK zip from https://dev.epicgames.com/portal into third_party/eos/ (or set ANTERIO_EOS_SDK_URL)."
fi

echo ""
echo "[2/3] Building Linux release (x86_64-unknown-linux-gnu)..."
cargo build --release

echo ""
echo "[3/3] Collecting standalone binary into dist/..."
mkdir -p dist
cp -f "target/release/anterio" "dist/anterio"
chmod +x "dist/anterio"

OUT_SIZE="$(wc -c < "dist/anterio" | tr -d '[:space:]')"
echo ""
echo "Done! Standalone single-file release is ready:"
echo "  - dist/anterio (${OUT_SIZE} bytes)"
echo "Run with: ./dist/anterio"