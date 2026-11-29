#!/bin/bash
# SPDX-License-Identifier: MIT
# Builds, tests and packages ArcVu for Linux (x86_64 or aarch64): VST3, CLAP and LV2 in a tarball.
#   installer/build_linux.sh
# Build dependencies (Debian/Ubuntu): ninja-build, ALSA, X11 and related -dev packages, Freetype, fontconfig, GL, Xvfb, Rust.
# JUCE is expected at ../audiogridder/JUCE (see README).
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^project(ArcVu VERSION \([0-9.]*\)).*/\1/p' CMakeLists.txt)
ARCH=$(uname -m)
BUILD=${BUILD:-build/release-linux}
OUT=${OUT:-dist/linux}
ART="$BUILD/ArcVu_artefacts/Release"
export PATH="$HOME/.cargo/bin:$PATH"

CARGO_TARGET_DIR="$BUILD-test" cargo test --locked --release --manifest-path dsp/Cargo.toml --lib
cmake -S . -B "$BUILD" -G Ninja -DCMAKE_BUILD_TYPE=Release -DARCVU_BUILD_AAX=OFF -DARCVU_BUILD_QA=ON
cmake --build "$BUILD" --config Release
for mode in --state-test --realtime-test --keys-test; do
  log=$(xvfb-run -a "$BUILD/ArcVu_QA_artefacts/Release/ArcVu_QA" "$mode" 2>&1) || true
  echo "$log" | tail -3
  echo "$log" | grep -q "^FAILURES 0" || { echo "$log"; echo "$mode failed" >&2; exit 1; }
done
python3 -c 'import reportlab, PIL' 2>/dev/null || python3 -m pip install --quiet reportlab pillow
python3 tools/build_user_manual.py

NAME="ArcVu-$VERSION-linux-$ARCH"
ROOTFS="$OUT/root"; DOC="$ROOTFS/usr/share/doc/arcvu"
rm -rf "$OUT"; mkdir -p "$ROOTFS/usr/lib/vst3" "$ROOTFS/usr/lib/clap" "$ROOTFS/usr/lib/lv2" "$DOC"
cp -R "$ART/VST3/ArcVu.vst3" "$ROOTFS/usr/lib/vst3/"
cp -R "$ART/CLAP/ArcVu.clap" "$ROOTFS/usr/lib/clap/"
cp -R "$ART/LV2/ArcVu.lv2" "$ROOTFS/usr/lib/lv2/"
python3 tools/collect_licenses.py "$BUILD" "$DOC/Licenses/third-party" linux
cp LICENSE BINARY_LICENSE.txt THIRD_PARTY_LICENSES.md CHANGELOG.md output/pdf/ArcVu-User-Manual.pdf "$DOC/"
cat > "$DOC/INSTALL.txt" <<TXT
ArcVu $VERSION for Linux ($ARCH)

System install, from the folder that holds usr/:   sudo cp -R usr/. /usr/
Per-user install:
  mkdir -p ~/.vst3 ~/.clap ~/.lv2
  cp -R usr/lib/vst3/ArcVu.vst3 ~/.vst3/
  cp -R usr/lib/clap/ArcVu.clap ~/.clap/
  cp -R usr/lib/lv2/ArcVu.lv2 ~/.lv2/
AAX is not built for Linux.
TXT
if find "$ROOTFS" -iname '*.aaxplugin' | grep -q .; then echo "AAX found in package" >&2; exit 1; fi
echo "newest glibc symbol needed: $(find "$ROOTFS/usr/lib" -name '*.so' -o -name '*.clap' -type f | xargs objdump -T | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1)"
tar -czf "$OUT/$NAME.tar.gz" -C "$ROOTFS" usr
(cd "$OUT" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256" && cat "$NAME.tar.gz.sha256")
