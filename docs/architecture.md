# Architecture

[Documentation index](README.md)

## From `.mpy` to output

```mermaid
flowchart LR
    Cross["Upstream mpy-cross"] --> Entry["Entry .mpy image"]
    Entry --> Loader["Loader"]
    Source["ModuleSource: host files or bundled images"] --> Loader
    Loader --> Program["Program: decoded metadata and borrowed bytecode"]
    Program --> VM["VM dispatch loop"]
    VM --> Output["Host stdout or PyBoard output"]
```

Start at [`src/lib.rs`](../src/lib.rs). `run` executes an entry image as `__main__` without imports; `run_with_modules` adds a `ModuleSource`. A caller with a tight stack can invoke `ObjectArena::run_with_modules` with its own backing storage, as the PyBoard firmware does.

[`src/mpy.rs`](../src/mpy.rs) validates and decodes image metadata. `Program` owns the decoded tables, but code records borrow instruction bytes and source info from the original image. Each `Image` owns its constant table and identifies its own qstr range and root code record. Code records retain their defining module index, so calling a function imported elsewhere doesn't change where it resolves globals.

[`src/vm.rs`](../src/vm.rs) dispatches instructions. A frame carries its bytecode reader and describes a region of the VM's shared value slots: operands grow up from `base`, fast locals are addressed down from `end`. Python calls push VM frames, not recursive Rust interpreter calls. Exception handlers live in their own vector and track the frame's protected regions and saved operand positions.

The [host runner](../src/main.rs) lazily reads imports from beside the entry file. [`module_files.rs`](../src/module_files.rs) maps a file such as `pkg/sub.mpy` to `pkg.sub` if `pkg/__init__.mpy` exists; packages take precedence over same-named files. The [PyBoard build script](../pyboard/build.rs) uses the same discovery rules to embed a registry from `MPY_MODULE_DIR`. It does not look up files at runtime.

## What happens when a frame returns?

The caller does not always receive the frame's Python return value. [`vm/call.rs`](../src/vm/call.rs) sets a `ReturnTo` continuation when entering a frame. [`vm/unwind.rs`](../src/vm/unwind.rs) runs pending `finally` handlers before applying it.

```mermaid
sequenceDiagram
    participant Caller as Caller frame
    participant Callee as New frame
    participant Unwind as Return or unwind
    alt Ordinary function
        Caller->>Callee: Bind arguments and execute
        Callee->>Unwind: Return a Python value
        Unwind-->>Caller: Push that value
    else Class body or initializer
        Caller->>Callee: Execute with a rooted class or instance
        Callee->>Unwind: Return from the body or initializer
        Unwind-->>Caller: Push the class or instance
    else First import of a module
        Caller->>Callee: Cache a loading module and execute its body
        Callee->>Unwind: Return from the module body
        Unwind-->>Caller: Mark ready and retry the import instruction
    end
```

An initializer must return `None`; a different value raises `TypeError`. Class bodies and initializers keep the result in a hidden value slot past the bytecode-visible frame, so it remains a GC root even if an initializer reassigns `self`. Direct instance method calls pass the receiver in a slot. Loading a method as a first-class value instead creates a heap object that retains the receiver.

The binder reads named arguments directly from the caller's slots. Starred positional arguments use the same cursors as `for`; `**dict` walks dictionary pages. Neither path allocates a flattened argument array. A callee that declares `*args` gets a tuple containing its surplus positional values and shares the immutable empty tuple when there are none. A callee that declares `**kwargs` gets a fresh dictionary for unclaimed keywords. Keyword-only and positional defaults stay with the function object that was created, and mutable defaults retain their values across calls.

Unpacking an assignment writes directly to operand slots in the order needed by the following stores. Only the result list for a starred target uses arena space.

[`vm/imports.rs`](../src/vm/imports.rs) leaves the original import operands in place while the module body runs. A circular import can resolve the cached, partially initialized module. If initialization raises, unwinding clears that module's namespace and propagates the exception rather than retrying the instruction. A later import can retry initialization.
