"""Read VM memory at stable boundaries in the linked Cortex-M4 probe.

The layout checks describe the pinned ARM build and emballoc 0.3.0, not a
public allocator or Rust ABI. Reject unexpected layouts before reporting data.
"""

from dataclasses import dataclass
import re
import struct

from unicorn import UC_HOOK_CODE, UC_HOOK_MEM_WRITE
from unicorn.arm_const import UC_ARM_REG_R0


WORD = struct.Struct('<I')
HEAP = struct.Struct('<II')
ARENA_BYTES = 4096
STACK_FILL = 0xa5


@dataclass
class RamProfile:
    metadata_peak: int = 0
    largest_free_min: int = ARENA_BYTES
    free_at_min: int = ARENA_BYTES
    gc_count: int = 0
    gc_live_peak: int = 0
    gc_live_last: int = 0
    stack_observed: int = 0


def profile_layout(nm_output, disassemble):
    symbols = {}
    for line in nm_output.splitlines():
        fields = line.rsplit(maxsplit=3)
        if len(fields) == 4:
            name, kind, address, size = fields
            if kind in ('b', 'B', 't', 'T'):
                name = re.sub(r'::h[0-9a-f]{16}$', '', name)
                symbols.setdefault(name, set()).add((int(address, 16), int(size, 16)))
    collectors = symbols.get('mpy_run::heap::Heap::collect', set())
    returns = set()
    for address, size in collectors:
        start = address & ~1
        found = re.findall(
            r'^\s*([0-9a-f]+):\s*(?:pop(?:\.w)?\s+\{[^}\n]*\bpc\}|bx\s+lr\b)',
            disassemble(start, start + size), re.MULTILINE,
        )
        if not found:
            raise AssertionError('unrecognized Cortex-M collector return instruction')
        returns.update(int(pc, 16) for pc in found)
    return symbols, returns


def metadata_blocks(arena):
    """Return (occupied incl. headers/padding, free payload, largest payload)."""
    occupied = free = largest = start = 0
    while start < len(arena):
        header, = WORD.unpack_from(arena, start)
        payload = header >> 1
        end = start + WORD.size + payload
        if payload % WORD.size or end > len(arena):
            raise AssertionError('unexpected emballoc block layout')
        if header & 1:
            occupied += end - start
        else:
            free += payload
            largest = max(largest, payload)
        start = end
    return occupied, free, largest


def post_gc_live_bytes(arena):
    live = start = 0
    while start < len(arena):
        header, = WORD.unpack_from(arena, start)
        span = ((header >> 6) & 0x7ff) * WORD.size
        if not span or start + span > len(arena) or header >> 17 or header & 2:
            raise AssertionError('unexpected object block layout after GC')
        if not header & 1:
            live += span
        start += span
    return live


class RamObserver:
    def __init__(self, cpu, layout, image_base, image_end, stack_top):
        self.cpu = cpu
        self.result = RamProfile()
        self.stack_base = image_end
        self.stack_top = stack_top
        self.heap = None
        symbols, returns = layout
        locks = symbols.get('mpy_pyboard::ALLOCATOR', set())
        objects = symbols.get('mpy_pyboard::OBJECTS', set())
        collectors = symbols.get('mpy_run::heap::Heap::collect', set())
        if len(locks) != 1 or len(objects) != 1 or not collectors:
            raise AssertionError('RAM profiler needs allocator, object arena, and GC symbols')
        (self.lock, allocator_size), = locks
        (self.objects, self.objects_size), = objects
        self.arena = self.lock + WORD.size
        if (allocator_size != ARENA_BYTES + WORD.size or self.objects_size != allocator_size
                or not image_base <= self.lock <= image_end - allocator_size
                or not image_base <= self.objects <= image_end - self.objects_size):
            raise AssertionError('RAM profiler does not recognize this arena layout')
        cpu.mem_write(image_end, bytes([STACK_FILL]) * (stack_top - image_end))
        cpu.hook_add(UC_HOOK_MEM_WRITE, self._unlock, begin=self.lock, end=self.lock)
        for addr, callback in [
            *((address & ~1, self._enter_gc) for address, _ in collectors),
            *((address, self._leave_gc) for address in returns),
        ]:
            if not image_base <= addr < image_end:
                raise AssertionError('invalid GC symbol')
            cpu.hook_add(UC_HOOK_CODE, callback, begin=addr, end=addr)

    def _unlock(self, cpu, _access, _address, size, value, _data):
        # The spin lock is at the allocator symbol; the arena follows it.
        # The hook fires before the unlock store itself, after the heap edits.
        if size != 1 or value not in (0, 1):
            raise AssertionError('unexpected allocator lock write')
        if value == 0:
            occupied, free, largest = metadata_blocks(cpu.mem_read(self.arena, ARENA_BYTES))
            if occupied == 0 and free < WORD.size:
                raise AssertionError('allocator arena was not initialized')
            result = self.result
            result.metadata_peak = max(result.metadata_peak, occupied)
            if largest < result.largest_free_min:
                result.largest_free_min, result.free_at_min = largest, free

    def _enter_gc(self, cpu, _address, _size, _data):
        # The pinned ARM collector takes &mut Heap in r0. Its two words hold
        # the borrowed object arena and the used-word count.
        if self.heap is not None:
            raise AssertionError('previous GC did not publish its sweep result')
        heap = cpu.reg_read(UC_ARM_REG_R0)
        words, used = HEAP.unpack(cpu.mem_read(heap, HEAP.size))
        if (not self.objects <= words <= self.objects + self.objects_size - ARENA_BYTES
                or used > ARENA_BYTES // WORD.size):
            raise AssertionError('RAM profiler does not recognize this Heap layout')
        self.heap = (heap, words, used)

    def _leave_gc(self, cpu, _address, _size, _data):
        if self.heap is None:
            raise AssertionError('collector returned without an observed entry')
        heap, words, old_used = self.heap
        actual_words, used = HEAP.unpack(cpu.mem_read(heap, HEAP.size))
        if actual_words != words or used > old_used:
            raise AssertionError('unexpected post-GC heap bound')
        live = post_gc_live_bytes(cpu.mem_read(words, used * WORD.size))
        self.result.gc_count += 1
        self.result.gc_live_last = live
        self.result.gc_live_peak = max(self.result.gc_live_peak, live)
        self.heap = None

    def summary(self):
        stack = self.cpu.mem_read(self.stack_base, self.stack_top - self.stack_base)
        first_changed = next((i for i, value in enumerate(stack) if value != STACK_FILL), len(stack))
        if first_changed == 0:
            raise AssertionError('Cortex-M stack watermark reached the RAM image')
        self.result.stack_observed = len(stack) - first_changed
        if self.heap is not None or not (self.result.metadata_peak and self.result.stack_observed):
            raise AssertionError('RAM profile was not fully observed')
        occupied, _, _ = metadata_blocks(self.cpu.mem_read(self.arena, ARENA_BYTES))
        if occupied:
            raise AssertionError(f'probe returned with {occupied} B still allocated for VM metadata')
        return self.result
