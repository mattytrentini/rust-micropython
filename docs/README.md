# Rust MicroPython interpreter

This project runs a subset of MicroPython's version 6 `.mpy` bytecode in Rust. It uses upstream `mpy-cross` to compile Python and does not include a source compiler. The VM is shared by the host runner and the STM32F405 PyBoard v1.1 prototype.

- [Architecture](architecture.md): follow an image from loading to execution, then see how calls and imports resume.
- [Memory and garbage collection](memory.md): see what lives in RAM, what keeps objects alive, and how to review new allocations.
- [Building and verifying](verification.md): run the compatibility gate, build the firmware, or try the PyBoard RAM probe without flashing.
- [PyBoard footprint comparison](pyboard-comparison.md): reproduce the C and Rust flash and RAM measurements on the same bytecode.

## Run the smallest example

From the `rust-micropython` directory, with [upstream `mpy-cross` built](verification.md#prepare-the-reference-tools) in `../upstream`:

```sh
UPSTREAM=${MPY_UPSTREAM:-../upstream}
mkdir -p target/quickstart
"$UPSTREAM/mpy-cross/build/mpy-cross" -msmall-int-bits=31 -s sum_squares.py \
    -o target/quickstart/sum_squares.mpy examples/sum_squares.py
cargo run --locked --release -- target/quickstart/sum_squares.mpy
```

The program prints `sum of squares: 385`. Use `-msmall-int-bits=31` for bytecode you plan to run on both the host and the 32-bit PyBoard target.

## Current scope

The [compatibility fixtures](../tests/fixtures) are the most useful examples after [sum of squares](../examples/sum_squares.py). They cover lists, ranges and loops, exceptions, `.mpy` imports and packages, Python function defaults and keyword calls, basic classes and bound methods, and dictionaries. Python functions support keyword-only parameters, `*args`, `**kwargs`, and expansion at the call site. Starred calls and unpacking assignments support lists, tuples, ranges, and dictionary keys. The port does not execute native `.mpy` code, compile `.py` at runtime, or provide a MicroPython REPL or hardware module API.

Nested functions can share and update captured variables with `nonlocal`, including after the enclosing function returns. See the [closure fixture](../tests/fixtures/closures.py).

Generator functions and expressions support `for`, `iter`, `next`, `yield from`, `send`, `throw`, and `close` in the default host and PyBoard builds. Starred calls and unpacking assignments do not consume generators. See the [generator fixture](../tests/fixtures/generators.py).

Only use bytecode from a trusted source. The loader checks image structure, but the interpreter is not a sandbox for arbitrary bytecode.
