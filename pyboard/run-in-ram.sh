#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    echo "usage: bash $0 DEVICE FILE.mpy" >&2
    exit 2
fi

board=$1
bytecode=$(realpath -- "$2")
crate=$(cd -- "$(dirname -- "$0")" && pwd)
target=thumbv7em-none-eabihf
host=$(rustc -vV | sed -n 's/^host: //p')
tools="$(rustc --print sysroot)/lib/rustlib/$host/bin"
elf="$crate/target/ram/$target/release/mpy-pyboard"
work=$(mktemp -d)
reserved=0
cleanup() {
    if [[ $reserved == 1 ]]; then
        mpremote connect "$board" resume exec 'globals().pop("_rust_mpy_image", None)' >/dev/null || true
    fi
    rm -r -- "$work"
}
trap cleanup EXIT

build_probe() {
    MPY_FILE="$bytecode" MPY_RAM_BASE="$1" cargo build --locked --manifest-path "$crate/Cargo.toml" \
        --target "$target" --target-dir "$crate/target/ram" --release --no-default-features --features ram-probe
}

image_size() {
    local hex
    hex=$("$tools/llvm-nm" --format=posix "$elf" | awk '$1 == "__ram_image_size" { print $3 }')
    [[ $hex =~ ^[0-9a-fA-F]+$ ]] || return 1
    printf '%d\n' "$((16#$hex))"
}

# Include the zero-filled .bss when sizing the temporary REPL buffer. Link
# again at its actual address and keep the same REPL session for execution.
build_probe 0x20000000
size=$(image_size)
if ! base=$(mpremote connect "$board" resume exec "
import gc, os, uctypes
assert os.uname().machine == 'PYBv1.1 with STM32F405RG'
gc.collect()
_rust_mpy_image = bytearray($((size + 7)))
print(hex((uctypes.addressof(_rust_mpy_image) + 7) & ~7))
" | tr -d '\r'); then
    printf '%s\n' "$base" >&2
    exit 1
fi
reserved=1
build_probe "$base"
relocated_size=$(image_size)
if (( relocated_size > size )); then
    echo "RAM probe grew after relocation" >&2
    exit 1
fi
"$tools/llvm-objcopy" -O binary "$elf" "$work/image.bin"

cat > "$work/run.py" <<'PY'
import gc
import os
import uctypes
import micropython


@micropython.asm_thumb
def _rust_mpy_call(r0):
    data(2, 0x4780)  # blx r0; inline assembler supplies the ABI-aligned prologue.


def _rust_mpy_run(image):
    address = uctypes.addressof(image)
    align = (-address) & 7
    size = os.stat('/remote/image.bin')[6]
    with open('/remote/image.bin', 'rb') as f:
        assert f.readinto(memoryview(image)[align:align + size]) == size
    base = address + align
    entry = uctypes.struct(base, {'entry': uctypes.UINT32}).entry
    assert entry & 1 and base + 4 <= (entry & ~1) < base + size
    output = _rust_mpy_call(entry)
    assert base <= output <= base + len(image) - align - 516
    length = uctypes.struct(output, {'length': uctypes.INT32}).length
    count = length if length >= 0 else -length - 1
    assert count <= 512
    text = uctypes.bytes_at(output + 4, count).decode()
    if length < 0:
        raise RuntimeError(text)
    print(text, end='')


try:
    _rust_mpy_run(_rust_mpy_image)
finally:
    del _rust_mpy_image, _rust_mpy_run, _rust_mpy_call
    gc.collect()
PY
mpremote connect "$board" resume mount "$work" run "$work/run.py" |
    awk -v notice="Local directory $work is mounted at /remote" '
        { sub(/\r$/, "") }
        NR == 1 && $0 == notice { print > "/dev/stderr"; next }
        { print }
    '
reserved=0
