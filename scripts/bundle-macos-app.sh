#!/usr/bin/env bash
set -euo pipefail

# Packages a native Apple Silicon macOS bundle `dist/OpenMAO.app` matching the single-binary
# Spatial Workspace architecture (Metal/wgpu `mao` + signed `mao-server` + 9 Agent Skills).

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Building release binaries (mao & mao-server)..."
cargo build --release --workspace

APP_NAME="OpenMAO"
BUNDLE_DIR="$ROOT_DIR/dist/${APP_NAME}.app"
CONTENTS_DIR="$BUNDLE_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
REMOTE_DIR="$RESOURCES_DIR/remote-server/darwin-arm64"
SKILLS_DIR="$RESOURCES_DIR/agent-skills"

rm -rf "$BUNDLE_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR" "$REMOTE_DIR" "$SKILLS_DIR"

echo "==> Copying release binaries..."
cp "$ROOT_DIR/target/release/mao" "$MACOS_DIR/mao"
chmod 755 "$MACOS_DIR/mao"

cp "$ROOT_DIR/target/release/mao-server" "$REMOTE_DIR/mao-server"
chmod 755 "$REMOTE_DIR/mao-server"

echo "==> Signing & verifying bundled remote-server artifact (Ed25519)..."
SIGN_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/openmao-sign.XXXXXX")"
trap 'rm -rf "$SIGN_STAGE"' EXIT
OPENMAO_HOME="$SIGN_STAGE" "$REMOTE_DIR/mao-server" --sign-artifact "$REMOTE_DIR/mao-server"
OPENMAO_HOME="$SIGN_STAGE" "$REMOTE_DIR/mao-server" --verify-artifact "$REMOTE_DIR/mao-server"

echo "==> Installing 9 clean-room agent skills into bundle Resources..."
OPENMAO_HOME="$SIGN_STAGE" "$MACOS_DIR/mao" skills install --dir "$SKILLS_DIR"

cat > "$RESOURCES_DIR/install-agent-skills.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TARGET_ROOT="${1:-$HOME/.openmao/agent-skills}"
mkdir -p "$TARGET_ROOT"
cp -R "$SCRIPT_DIR/agent-skills/"* "$TARGET_ROOT/"
echo "Installed OpenMAO agent skills into $TARGET_ROOT"
EOF
chmod 755 "$RESOURCES_DIR/install-agent-skills.sh"

echo "==> Generating Satin macOS application icon (OpenMAO.icns)..."
ICONSET_DIR="$SIGN_STAGE/OpenMAO.iconset"
mkdir -p "$ICONSET_DIR"
BASE_PNG="$SIGN_STAGE/icon_1024.png"

python3 - "$BASE_PNG" <<'PY'
import struct, sys, zlib, math

out_path = sys.argv[1]
W = H = 1024

def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)

rows = bytearray()
for y in range(H):
    rows.append(0)
    fy = y / H
    for x in range(W):
        fx = x / W
        # Rounded Satin squircle mask
        dx = abs(fx - 0.5) * 2.0
        dy = abs(fy - 0.5) * 2.0
        margin = 0.08
        if dx > 1.0 - margin or dy > 1.0 - margin:
            rows.extend((0, 0, 0, 0))
            continue
        corner = 0.22
        qx = max(dx - (1.0 - margin - corner), 0.0) / corner
        qy = max(dy - (1.0 - margin - corner), 0.0) / corner
        if qx * qx + qy * qy > 1.0:
            rows.extend((0, 0, 0, 0))
            continue

        # Satin dark canvas base (#111318 -> #1b1e26 subtle vertical sheen)
        r = int(17 + 10 * (1.0 - fy))
        g = int(19 + 11 * (1.0 - fy))
        b = int(24 + 14 * (1.0 - fy))

        # Subtle dot grid
        gx = (x % 64) - 32
        gy = (y % 64) - 32
        if gx * gx + gy * gy <= 9:
            r, g, b = min(255, r + 22), min(255, g + 24), min(255, b + 30)

        # Diagonal wire connecting Coral node (top-left) to Satin Blue node (bottom-right)
        # Line from (0.34, 0.36) to (0.66, 0.64)
        vx, vy = 0.66 - 0.34, 0.64 - 0.36
        wx, wy = fx - 0.34, fy - 0.36
        t = max(0.0, min(1.0, (wx * vx + wy * vy) / (vx * vx + vy * vy)))
        px, py = 0.34 + t * vx, 0.36 + t * vy
        dist_line = math.hypot(fx - px, fy - py)
        if dist_line < 0.016:
            r = int(70 * t + 255 * (1.0 - t))
            g = int(133 * t + 120 * (1.0 - t))
            b = int(254 * t + 80 * (1.0 - t))

        # Top-left Orchestrator node (#FF7850 Coral)
        if abs(fx - 0.33) < 0.13 and abs(fy - 0.35) < 0.10:
            r, g, b = 30, 33, 41
            if fy < 0.29:
                r, g, b = 255, 120, 80

        # Bottom-right Builder node (#4685FE Satin Blue)
        if abs(fx - 0.67) < 0.14 and abs(fy - 0.65) < 0.10:
            r, g, b = 30, 33, 41
            if fy < 0.59:
                r, g, b = 70, 133, 254

        rows.extend((r, g, b, 255))

png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(bytes(rows), 6))
png += chunk(b"IEND", b"")
with open(out_path, "wb") as f:
    f.write(png)
PY

for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$BASE_PNG" --out "$ICONSET_DIR/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$BASE_PNG" --out "$ICONSET_DIR/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/OpenMAO.icns"

echo "==> Writing Info.plist..."
cat > "$CONTENTS_DIR/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>mao</string>
    <key>CFBundleIdentifier</key><string>dev.openmao.spatial</string>
    <key>CFBundleName</key><string>OpenMAO</string>
    <key>CFBundleDisplayName</key><string>OpenMAO</string>
    <key>CFBundleIconFile</key><string>OpenMAO</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.18.26</string>
    <key>CFBundleVersion</key><string>0.18.26</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Agents you run in OpenMAO, such as Claude Code, Antigravity and Codex, use the microphone for voice dictation.</string>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
EOF

echo "==> Ad-hoc code signing ${BUNDLE_DIR}..."
codesign --force --deep --sign - "$BUNDLE_DIR"
codesign --verify --deep --strict "$BUNDLE_DIR"

echo "==> Successfully packaged: $BUNDLE_DIR"
