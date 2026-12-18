# Building and verifying

[Documentation index](README.md) · [Memory budget](memory.md)

Run the commands below from the `rust-micropython` directory unless otherwise noted. The [CI workflow](../.github/workflows/quality.yml) pins the reference MicroPython revision and Rust toolchain for reproducibility.

## Prepare the reference tools

With a checkout of upstream MicroPython at `../upstream` (or set `MPY_UPSTREAM`), GNU Make, and `mpbuild` with Docker:

```sh
UPSTREAM=$(realpath "${MPY_UPSTREAM:-../upstream}")
make -C "$UPSTREAM/mpy-cross"
(cd "$UPSTREAM" && mpbuild build unix standard)
```

The check harness uses `mpy-cross/build/mpy-cross` and `ports/unix/build-standard/micropython` in that checkout. The [quickstart](README.md#run-the-smallest-example) only needs the cross-compiler, not the Unix interpreter.

## Run the quality gate

The host-only mode needs Python 3 and Rust with `rustfmt` and Clippy. The full gate also needs the Thumb target, LLVM tools, GNU `readelf`, and Unicorn. The example uses `uv` to provide the same Unicorn version as CI:

```sh
python3 tests/quality.py --upstream "$UPSTREAM" --host-only

rustup target add thumbv7em-none-eabihf
rustup component add rustfmt clippy llvm-tools
uv run --no-project --with 'unicorn==2.1.4' \
    python tests/quality.py --upstream "$UPSTREAM"
```

[`tests/quality.py`](../tests/quality.py) compiles fixtures with stock `mpy-cross` and compares their output and selected exception types against C MicroPython. The full gate also runs the Rust probe in Cortex-M4 emulation and checks the standalone flash and static RAM budgets. An emulator result is not a hardware test. The gate does not write to a board.

Both Cargo manifests forbid project-owned `unsafe` code, including in their binaries and build scripts. That lint does not audit dependency internals. Malformed-loader tests and the compatibility checks complement the lint; they do not certify execution of hostile bytecode.

## Profile runtime RAM

Run the full gate with `--ram-profile` to report RAM for imports, classes, dictionary operations and capacity, starred calls and assignments, and closures and generators under GC pressure:

```sh
uv run --no-project --with 'unicorn==2.1.4' \
    python tests/quality.py --upstream "$UPSTREAM" --ram-profile
```

The profiler observes the ordinary RAM-probe image from the emulator. It adds no code, counters, or buffers to firmware. The [CI workflow](../.github/workflows/quality.yml) runs this mode and enforces a 1,280 B observed stack budget for the imports fixture. Use CI's pinned toolchain and dependency versions; the observer checks their allocator and collector layouts and rejects unknown ones.

- **Metadata peak** includes live allocator blocks, their headers and padding, including any overlap during a resize. Compare **minimum largest free block** with **total free at that sample** to spot fragmentation. Free sizes are block payload bytes before any alignment adjustment.
- **Live after GC** includes object headers and payloads, not holes. The reported peak and last sample are taken at completed collections, not an all-time object-occupancy peak.
- **Stack high-water (observed)** uses the lowest stack address that changed from its initial fill pattern. It is a lower bound: it misses reserved-but-unwritten stack and writes that match the fill pattern. It does not include the stock MicroPython or interrupt stacks, which are not emulated.

## Build the standalone PyBoard image

After compiling the [quickstart](README.md#run-the-smallest-example) bytecode:

```sh
MPY_FILE="$PWD/target/quickstart/sum_squares.mpy" \
    cargo build --locked --manifest-path pyboard/Cargo.toml \
    --target thumbv7em-none-eabihf --release
```

This builds an ELF; it does not flash anything. The firmware writes to UART4 TX on PyBoard X1 (PA0), configured for 115200 baud. `MPY_MODULE_DIR` optionally points to a tree of compiled dependencies to embed. Keep the entry image separate from the dependency tree. The [linker layout](../pyboard/memory.x) leaves a gap for the PyBoard filesystem. Do not turn the standalone ELF into a flat flash image spanning that gap.

## Run on a PyBoard without flashing

Use a PyBoard v1.1 (STM32F405RG) already running stock MicroPython with USB REPL access. Install `mpremote`, discover the serial device, and substitute its path below:

```sh
mpremote connect list
bash pyboard/run-in-ram.sh /dev/ttyACM0 target/quickstart/sum_squares.mpy
```

The [runner](../pyboard/run-in-ram.sh) sizes a temporary buffer, reserves it in the existing MicroPython session, links the probe at that address, runs it, and releases the buffer. It needs a contiguous free RAM block large enough for the linked image, not just enough total free memory. It uses `MPY_MODULE_DIR` when set, just like the standalone build. The program's output comes back over USB; the standalone firmware and its UART are not used. No flash is written.
