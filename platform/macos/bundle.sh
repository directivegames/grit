#!/usr/bin/env bash
# Builds target/macos/grit.app: the app and its icon, signed ad hoc (or with
# $SIGN_IDENTITY).
#
#   platform/macos/bundle.sh [--universal]
#
# --universal  builds for Apple silicon and Intel (needs both Rust targets:
#              rustup target add aarch64-apple-darwin x86_64-apple-darwin);
#              otherwise only for this Mac's architecture.
#
# Environment:
#   BUNDLE_ID      bundle identifier (default io.github.directivegames.grit)
#   SIGN_IDENTITY  codesign identity (default "-": ad hoc, this Mac only)
#
# Needs Rust and the Xcode command line tools (codesign, lipo, plutil).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
BUNDLE_ID="${BUNDLE_ID:-io.github.directivegames.grit}"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
export MACOSX_DEPLOYMENT_TARGET=11.0

universal=0
for arg in "$@"; do
    case "$arg" in
        --universal) universal=1 ;;
        -h|--help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done

if [[ $universal == 1 ]]; then
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
else
    case "$(uname -m)" in
        arm64) targets=(aarch64-apple-darwin) ;;
        x86_64) targets=(x86_64-apple-darwin) ;;
        *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
    esac
fi

version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")"
app="$root/target/macos/grit.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

binaries=()
for target in "${targets[@]}"; do
    echo "== Rust ($target)"
    cargo build --manifest-path "$root/Cargo.toml" --release --locked --target "$target" -p grit
    binaries+=("$root/target/$target/release/grit")
done

echo "== Bundle"
lipo -create "${binaries[@]}" -output "$app/Contents/MacOS/grit"
sed -e "s/@BUNDLE_ID@/$BUNDLE_ID/g" -e "s/@VERSION@/$version/g" \
    "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp "$root/crates/grit/resources/grit.icns" "$app/Contents/Resources/grit.icns"
printf 'APPL????' > "$app/Contents/PkgInfo"

echo "== Sign ($SIGN_IDENTITY)"
# Ad hoc: no timestamp. A real identity (Developer ID, for notarization)
# also gets the hardened runtime and a secure timestamp.
if [[ $SIGN_IDENTITY == - ]]; then
    sign_opts=(--timestamp=none)
else
    sign_opts=(--timestamp --options runtime)
fi
codesign --force --sign "$SIGN_IDENTITY" "${sign_opts[@]}" "$app"
codesign --verify --strict --deep "$app"

echo
echo "Built $app ($(lipo -archs "$app/Contents/MacOS/grit"))"
