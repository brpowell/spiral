#!/usr/bin/env bash
# Builds SpiralCoreFFI.xcframework and the Swift bindings for it into the
# local Swift package at libs/ffi/swift. See libs/ffi/README.md.
#
#   libs/ffi/build-xcframework.sh [--debug] [--intel-sim]
#
# --debug      dev profile (fast build, big library) instead of `ffi`.
# --intel-sim  also build x86_64-apple-ios, for Intel Macs' simulators.
set -euo pipefail

profile=ffi
intel_sim=0
for arg in "$@"; do
  case "$arg" in
    --debug) profile=dev ;;
    --intel-sim) intel_sim=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
package="$here/swift"
lib=libspiral_core.a
# The FFI module name the generated Swift imports (`<namespace>FFI`).
ffi_module=spiral_coreFFI

cd "$root"
target_dir="$(cargo metadata --format-version 1 --no-deps |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
profile_dir="$profile"
[ "$profile" = dev ] && profile_dir=debug

export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"

targets=(aarch64-apple-ios aarch64-apple-ios-sim)
[ "$intel_sim" = 1 ] && targets+=(x86_64-apple-ios)
for target in "${targets[@]}"; do
  rustup target add "$target" >/dev/null
  cargo build -p spiral-ffi --lib --profile "$profile" --target "$target"
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Bindings come from the metadata in the built library, so they always match it.
cargo run -q -p spiral-ffi --features bindgen --bin uniffi-bindgen -- generate \
  --library "$target_dir/aarch64-apple-ios/$profile_dir/$lib" \
  --language swift --out-dir "$work/gen"

mkdir -p "$work/headers"
cp "$work/gen/$ffi_module.h" "$work/headers/"
cp "$work/gen/$ffi_module.modulemap" "$work/headers/module.modulemap"

mkdir -p "$work/device" "$work/sim"
cp "$target_dir/aarch64-apple-ios/$profile_dir/$lib" "$work/device/$lib"
if [ "$intel_sim" = 1 ]; then
  lipo -create "$target_dir/aarch64-apple-ios-sim/$profile_dir/$lib" \
    "$target_dir/x86_64-apple-ios/$profile_dir/$lib" -output "$work/sim/$lib"
else
  cp "$target_dir/aarch64-apple-ios-sim/$profile_dir/$lib" "$work/sim/$lib"
fi
# Rust's std ships with debug info; dropping it takes each library from ~25 MB to ~6 MB.
if [ "$profile" != dev ]; then
  strip -S "$work/device/$lib" "$work/sim/$lib" 2>/dev/null
fi

rm -rf "$package/SpiralCoreFFI.xcframework"
xcodebuild -create-xcframework \
  -library "$work/device/$lib" -headers "$work/headers" \
  -library "$work/sim/$lib" -headers "$work/headers" \
  -output "$package/SpiralCoreFFI.xcframework" >/dev/null

# Git keeps no empty folders: on a fresh checkout Sources/SpiralCore doesn't exist yet.
mkdir -p "$package/Sources/SpiralCore"
cp "$work/gen/spiral_core.swift" "$package/Sources/SpiralCore/spiral_core.swift"
# The smoke test reads the same snapshot as the Rust tests.
mkdir -p "$package/Tests/SpiralCoreTests/Fixtures"
cp "$here/tests/fixtures/snapshot.json" "$package/Tests/SpiralCoreTests/Fixtures/"

echo "Built $package/SpiralCoreFFI.xcframework ($(du -sh "$package/SpiralCoreFFI.xcframework" | cut -f1))"
echo "and $package/Sources/SpiralCore/spiral_core.swift"
