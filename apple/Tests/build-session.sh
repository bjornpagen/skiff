#!/bin/sh
# Exercise the device input checks without a compiler, SDK, or network.
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/skiff-inputs.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export PLATFORM_NAME=iphoneos TEMP_DIR="$work/no scratch"
export SKIFF_VIEWER_RUSTC="$work/rustc" libs="$work/target libs"
unset SKIFF_VIEWER_RLIBS
cat > "$SKIFF_VIEWER_RUSTC" <<'EOF'
#!/bin/sh
test "$*" = "--target aarch64-apple-ios --print target-libdir" || exit 42
echo "$libs"
EOF
chmod +x "$SKIFF_VIEWER_RUSTC"

reject() {
    if ./build-session "$1" >"$work/log" 2>&1; then
        echo "expected failure for $2" >&2
        exit 1
    fi
    grep -Fq "$2" "$work/log" || { cat "$work/log" >&2; exit 1; }
}

# A real build must fail before scratch allocation and preserve any prior archive.
out="$work/old.a"
echo previous > "$out"
reject "$out" "Missing aarch64-apple-ios core"
test "$(cat "$out")" = previous
mkdir "$libs"
reject --preflight "Missing aarch64-apple-ios core"
echo core > "$libs/libcore-abc.rlib"
: > "$libs/libcompiler_builtins-def.rlib"
reject --preflight "Missing aarch64-apple-ios compiler_builtins"
echo builtins > "$libs/libcompiler_builtins-def.rlib"
./build-session --preflight >/dev/null

# Explicit rlibs must not fall through to the compiler's installed libraries.
export SKIFF_VIEWER_RLIBS="$libs"
reject --preflight "Missing aarch64-apple-ios core"
echo core > "$libs/libcore.rlib"
reject --preflight "Missing aarch64-apple-ios compiler_builtins"
echo builtins > "$libs/libcompiler_builtins.rlib"
./build-session --preflight >/dev/null
export SKIFF_VIEWER_RUSTC="$work/absent"
reject --preflight "Missing local compiler"
export PLATFORM_NAME=iphonesimulator
reject --preflight "Missing local compiler"
./build-session "$out"
test "$(cat "$out")" = previous
echo "Viewer build input checks passed"
