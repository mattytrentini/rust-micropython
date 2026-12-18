# PyBoard: C and Rust bytecode firmware

[Documentation index](README.md) · [Building and verifying](verification.md)

## Reproduce

Follow the [reference-tool setup](verification.md#prepare-the-reference-tools) with MicroPython at `453ff80f681d418b80b2a1c2ba3ba5eaf6869033`. Use Rust 1.91.1 with `llvm-tools` and the `thumbv7em-none-eabihf` target, GNU `readelf`, and mpbuild 1.2.0 with Docker. From `rust-micropython`:

```sh
RUSTUP_TOOLCHAIN=1.91.1 uv run --no-project --with 'unicorn==2.1.4' \
    python tests/compare.py --upstream ../upstream
```

Add `--workload sum_squares`, `--workload dictionaries`, or `--workload imports` to run a single workload. The script saves both default ELFs and the input bytecode in `target/compare/<workload>/`. It prints the largest flash symbols for the integer-loop build and keeps the latest C linker map in `target/compare/c/` under the staged checkout. It does not modify upstream or flash a board.

## What is matched

Both builds start from reset on STM32F405 and send output to UART4. Both have GC and load embedded bytecode, including package imports. Neither has a source compiler, REPL, USB stack, or mounted filesystem. One `mpy-cross` invocation per file produces the exact input for both builds, including each imported file. Both firmware runs must match the pinned Unix C MicroPython output.

The [C build recipe](../tests/bench/c/) uses the minimum ROM level, enables external imports from an embedded read-only table, and builds with GCC 14.2.1, `-Os` and LTO in a digest-pinned mpbuild image. Rust uses `-Oz` and LTO. This is a matched workload and firmware configuration, not exact feature parity: C retains core object behavior not configurable at that granularity, and its reset vector is smaller than the Rust target's interrupt table. Neither the size gap nor the RAM numbers isolate a language or compiler effect.

The workloads are an [integer loop](../examples/sum_squares.py), a [192-entry dictionary](../tests/bench/workloads/dictionaries.py) that grows, deletes, reinserts, and checks every value, and [package imports](../tests/bench/workloads/imports/main.py) that exercise loader metadata, retained objects, and module caching.

## Measured footprint

All values are bytes. All six standalone images matched the C reference in Cortex-M4 emulation.

| Workload | VM | Flash | Static RAM at default | Stack at default | Passing heap(s) | Stack at passing setting | Passing RAM + observed stack |
|---|---|---:|---:|---:|---:|---:|---:|
| Integer loop | C | 43,416 | 8,580 | 880 | 512 | 880 | 1,780 |
| Integer loop | Rust | 47,052 | 8,204 | 1,016 | 256 + 768 | 1,016 | 2,052 |
| Dictionary | C | 43,440 | 8,580 | 548 | 4,608 | 548 | 5,544 |
| Dictionary | Rust | 47,076 | 8,204 | 888 | 1,792 + 768 | 888 | 3,460 |
| Imports | C | 44,000 | 8,580 | 2,072 | 1,024 | 2,072 | 3,484 |
| Imports | Rust | 47,340 | 8,204 | 1,184 | 256 + 1,536 | 1,184 | 2,988 |

- **Flash** is the linked load payload, not ELF file size. Static RAM includes the default 8 KiB reservation and excludes stack.
- **Passing heap(s)** are the first passing settings on a 256 B grid. For C, the emulator limits the GC arena before startup; the default ELF still reserves 8 KiB. For Rust, the harness first sweeps the metadata allocator with a 4 KiB object arena, then sweeps the object arena at that metadata setting and runs the resulting pair. The table lists **object + metadata**. This is not an exhaustive search over splits or a claim about allocations below 256 B. The trials use the real allocators, so bookkeeping, growth overlap, and fragmentation count against the budgets.
- **Passing RAM + observed stack** charges the passing heap capacities, fixed static RAM, and the lowest stack address overwritten in emulation. It is a workload result, not a production RAM guarantee: unused stack reservations and interrupts are not measured. The C figure substitutes the passing capacity for its full backing reservation; the Rust figure uses the resized ELF. No hardware timings were taken.

## Decision

Rust uses 3,340–3,636 B more flash (7.6–8.4%) on these workloads. Generator support is enabled in the firmware, but the workloads above do not create generators. RAM is workload-dependent: the Rust loop needs more, while the tested dictionary and imports need less at their passing settings. Keep both flash and RAM as separate gates when choosing a target.

Opcodes share allocation and GC retry code instead of compiling separate copies for each root provider. Handling call opcodes after the dispatcher returns keeps the dispatch frame from overlapping with argument binding. The combined change saves 3,344 B of linked flash per Rust image without changing the passing arena capacities.

The static qstr table stores its text and 16-bit offsets in flash. The loader borrows these strings without allocating or changing their bytecode IDs. Packing saves 572–576 B of linked flash. In the integer-loop image, read-only data shrinks by 684 B and code grows by 108 B; static RAM and passing arena sizes are unchanged.

Writing diagnostic names and messages separately, and emitting decimal integers and hex escapes directly, saves 2,184–2,188 B of flash. The standalone integer-loop ELF no longer links the general formatting engine. Its code shrinks by 984 B and its read-only data by 1,200 B; static RAM and passing arena sizes are unchanged.

Namespace insertions and deletions preserve sorted order by moving entries in place, and the three-slot stack rotation uses two swaps. No standalone Rust image links `memmove` with these changes. Each saves 1,760 B of flash; static RAM and passing arena sizes are unchanged.

The integer loop makes no object arena allocations. Its metadata peaks at 680 B, including allocator overhead and overlapping blocks during vector growth. The processor stack also peaks during that growth, on entry to a Python function. Separating builtin handling from Python function entry saves 80 B of observed stack on that workload for 24 B of flash per image, with no change to passing arena sizes or dictionary and import stack use.

With closures added, compact exception tables and ASCII separator scans for module names more than offset the new code: each Rust image is 996 B smaller than before. Passing arena sizes are unchanged. The separate starred-call GC fixture uses 1,264 B of observed stack, up from 1,168 B.

Enabling generators by default initially added 5,236–5,240 B of flash. Static RAM and passing arena sizes were unchanged; observed stack rose by 24–40 B on these three workloads. The separate generator GC fixture observed 1,040 B of stack during two collections.

Using the STM32F405 interrupt table instead of the generic Cortex-M table saves 632 B per build. Packing exception text like the qstr table and writing quoted UTF-8 in spans saves another 452–456 B. Static RAM, passing arenas, and observed stack in the matched workloads are unchanged.

Sharing frame teardown and tracing only the valid part of a generator snapshot saves 108 B per build, with the same measured RAM on the matched workloads. The integer-loop CI ceiling is now 47,216 B. Safe slice copies remain; other paths also use the linked copy routines.

In the integer-loop ELFs, Rust `Vm::step`, `Vm::step_call`, and `Vm::call_non_function` account for 8,644 B, 480 B, and 2,292 B respectively; C `mp_execute_bytecode` is 6,000 B. These are linked symbol sizes, not equivalent call graphs. Moving code into another symbol is not itself a saving; use whole-image flash and stack measurements to judge further simplifications.
