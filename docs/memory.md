# Memory and garbage collection

[Documentation index](README.md) · [Architecture](architecture.md)

## PyBoard memory budget

| Region | Current budget | What lives there |
|---|---:|---|
| Python object arena | 4 KiB | Garbage-collected objects, including lists, dictionary pages, instances, and bound methods |
| VM metadata allocator | 4 KiB | Decoded tables, module namespaces, frame and handler vectors, and value slots |

They are separate limits on STM32F405. The [firmware](../pyboard/src/main.rs) supplies both buffers statically. Object headers and allocation headers use space within their respective buffers; static control fields and the processor stack are additional. The standalone firmware embeds `.mpy` bytes in flash. The RAM probe has its own placement cost because the whole probe image lives in RAM alongside stock MicroPython. See [building and verifying](verification.md) for how these builds are measured.

A program can hit either limit while the other region still has space. The separation is deliberate: dictionary pages used to be stored in a growable object arena sharing the metadata allocator. A resize could fail for lack of a contiguous block while the old arena was still live. A fixed object arena removes that allocation and copy. The [capacity fixture](../tests/fixtures/dictionaries/capacity.py) locks in room for at least 448 integer pairs in one otherwise small program on the emulated target. That is not a guarantee for a VM with other live objects.

## How an object stays alive

A `Value` is one machine word. Small integers and singletons are immediate values, strings and some other values index decoded tables, and heap references encode word offsets instead of Rust pointers. [`heap.rs`](../src/heap.rs) gives each object block a header and payload. A collection starts from the exact root sources enumerated by [`roots` in `vm.rs`](../src/vm.rs):

```mermaid
flowchart LR
    Slots["VM slots: operands, locals, hidden return values"] --> Roots["Roots"]
    Globals["Module global values"] --> Roots
    Exceptions["Exceptions saved by handlers"] --> Roots
    Roots --> Mark["Mark reachable arena blocks"]
    Mark --> Follow["Follow references in object payloads"]
    Follow --> Mark
    Mark -->|When the mark worklist is empty| Sweep["Sweep and coalesce dead blocks"]
```

Collection does not move live objects. Allocation sites borrow their existing roots; the shared allocator visits them only when it needs to collect. Marking uses links stored in block headers rather than allocating a worklist or recursing on the processor stack. Sweeping coalesces dead neighbours and makes trailing space available again. Cycles are collectible if nothing reachable points to them.

A captured local uses one two-word arena block: a header and the current value. The enclosing frame and nested functions share a reference to that block. When the frame returns, any surviving closure keeps the cell and its value live through ordinary GC tracing. Locals that aren't captured still occupy only their normal frame slot.

A generator reserves one traced block when called, sized for its locals, operands, and exception handlers. Resuming restores those values to the ordinary VM stacks; yielding saves them back and clears the active frame. While running, only the active frame is traced; while suspended, the collector follows only the saved values, not unused capacity. Delegation does not recurse on the processor stack. Completed generators release their saved frame and retain only a three-word handle, including the block header.

## Review an allocation

- **Find the owner and the peak.** Which budget pays for this data? Does a resize temporarily require both the old and new buffers? Can a view borrow the `.mpy` bytes instead of copying them?
- **Check the roots.** `Heap::allocate` can collect. Keep any heap values needed across it in an existing traced slot or another root; a Rust local holding a `Value` is not a root by itself. For example, container-building opcodes leave their operands on the VM stack until allocation succeeds.
- **Check failure and reuse.** Use fallible allocation for VM-controlled growth. Exercise OOM and recovery against a 32-bit workload, not just a successful host run. Increasing a budget should be an explicit tradeoff, not the default fix.

The quality gate checks static RAM, dictionary capacity, and selected allocation failure paths. Its [opt-in Cortex-M4 profile](verification.md#profile-runtime-ram) also shows peak metadata occupancy, fragmentation, live object bytes after GC, and observed stack high-water. A smaller ELF or unchanged static RAM does not on its own demonstrate a lower peak.
