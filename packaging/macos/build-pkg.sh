#!/bin/bash
# Assemble a universal macOS installer; optionally sign and notarize it.
set -euo pipefail

usage() {
    printf '%s\n' \
        "Usage: $0 [--sign | --notarize]" \
        '  no flag     Build an unsigned test package.' \
        '  --sign      Sign with DEVELOPER_ID_APPLICATION and DEVELOPER_ID_INSTALLER.' \
        '  --notarize  Sign, submit using NOTARYTOOL_PROFILE, and staple the accepted package.'
}

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

case "${1:-}" in
    "") mode=unsigned ;;
    --sign) mode=signed ;;
    --notarize) mode=notarized ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || fail "expected at most one option"
[[ "$(uname -s)" == Darwin ]] || fail "the macOS installer must be built on a Mac"

if [[ "$mode" != unsigned ]]; then
    : "${DEVELOPER_ID_APPLICATION:?set your Developer ID Application identity}"
    : "${DEVELOPER_ID_INSTALLER:?set your Developer ID Installer identity}"
fi
if [[ "$mode" == notarized ]]; then
    : "${NOTARYTOOL_PROFILE:?set the notarytool Keychain profile}"
    xcrun --find notarytool >/dev/null
    xcrun --find stapler >/dev/null
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"
version="$(cargo metadata --locked --no-deps --format-version 1 | plutil -extract packages.0.version raw -o - -- -)"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "expected a numeric release version in Cargo.toml; got $version"

export MACOSX_DEPLOYMENT_TARGET=11.0
build_dir="$root/target/macos-pkg-build"
out_dir="$root/target/macos-installer"
mkdir -p "$out_dir"
stage="$(mktemp -d "$out_dir/.pkg-build.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT

for triple in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --locked --release --target "$triple" --target-dir "$build_dir"
done

payload="$stage/payload"
mkdir -p "$payload"
binary="$payload/everything-to-reaper"
lipo -create \
    "$build_dir/aarch64-apple-darwin/release/everything-to-reaper" \
    "$build_dir/x86_64-apple-darwin/release/everything-to-reaper" \
    -output "$binary"
archs="$(lipo -archs "$binary")"
case "$archs" in
    'arm64 x86_64'|'x86_64 arm64') ;;
    *) fail "expected arm64 and x86_64 in the binary; got $archs" ;;
esac
chmod 755 "$binary"
install -m 644 "$root/reaper/Import project to REAPER.lua" "$payload/"

if [[ "$mode" == unsigned ]]; then
    # Apple Silicon requires at least an ad hoc signature to execute the merged binary.
    codesign --force --sign - "$binary"
else
    codesign --force --options runtime --timestamp --sign "$DEVELOPER_ID_APPLICATION" "$binary"
fi
codesign --verify --strict --all-architectures "$binary"

pkgbuild --root "$payload" \
    --identifier io.github.maxeliseyev.everything-to-reaper \
    --version "$version" \
    --install-location '/Library/Application Support/REAPER/Scripts/Everything to REAPER' \
    "$stage/converter.pkg"

product_options=()
suffix="-$mode"
if [[ "$mode" != unsigned ]]; then
    product_options=(--sign "$DEVELOPER_ID_INSTALLER" --timestamp)
fi
if [[ "$mode" == notarized ]]; then suffix=""; fi
name="Everything-to-REAPER-${version}-macOS-universal${suffix}.pkg"
pkg="$stage/$name"
productbuild --distribution "$here/Distribution.xml" --package-path "$stage" \
    --resources "$here/resources" "${product_options[@]+"${product_options[@]}"}" "$pkg"

if [[ "$mode" != unsigned ]]; then
    pkgutil --check-signature "$pkg"
fi
if [[ "$mode" == notarized ]]; then
    result="$stage/notary-result.json"
    submitted=0
    xcrun notarytool submit "$pkg" --keychain-profile "$NOTARYTOOL_PROFILE" \
        --wait --output-format json >"$result" || submitted=$?
    if ! id="$(plutil -extract id raw -o - "$result" 2>/dev/null)" ||
       ! status="$(plutil -extract status raw -o - "$result" 2>/dev/null)"; then
        fail "notarytool did not return a result (exit status $submitted)"
    fi
    printf 'Notarization: %s (%s)\n' "$status" "$id"
    if [[ "$submitted" != 0 || "$status" != Accepted ]]; then
        printf 'Details: xcrun notarytool log %q --keychain-profile %q\n' "$id" "$NOTARYTOOL_PROFILE" >&2
        fail "the package was not accepted; no release package was written"
    fi
    xcrun stapler staple "$pkg"
    xcrun stapler validate "$pkg"
fi

mv -f "$pkg" "$out_dir/$name"
printf 'Installer: %s\n' "$out_dir/$name"
