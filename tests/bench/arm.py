"""Measure the standalone ELF, from reset to an idle instruction, without flashing."""

from dataclasses import dataclass
from functools import cached_property
import re
import struct

from quality import SRAM_END, SRAM_START, run


FLASH = 0x08000000
FLASH_END = FLASH + 0x100000
UART4 = 0x40004C00
STACK_FILL = 0xA5


@dataclass(frozen=True)
class Load:
    offset: int
    virtual: int
    physical: int
    stored: int
    live: int


class Firmware:
    def __init__(self, path, tools):
        self.path = path
        self.tools = tools
        self.data = path.read_bytes()
        headers = run(['readelf', '-lW', path], capture=True).stdout.decode()
        self.loads = [Load(*(int(n, 16) for n in cols[1:6]))
                      for row in headers.splitlines() if (cols := row.split()) and cols[0] == 'LOAD']
        self.flash = 0
        self.static = 0
        self.static_end = SRAM_START
        for load in self.loads:
            if FLASH <= load.physical < FLASH_END and load.stored:
                end = load.physical + load.stored
                if not (end <= FLASH + 0x4000 or FLASH + 0x20000 <= load.physical < end <= FLASH_END):
                    raise ValueError(f'{path}: flash segment crosses a region boundary')
                self.flash += load.stored
            if SRAM_START <= load.virtual < SRAM_END:
                self.static += load.live
                self.static_end = max(self.static_end, load.virtual + load.live)
        if not (self.flash and SRAM_START < self.static_end < SRAM_END):
            raise ValueError(f'{path}: missing standalone flash or RAM load segments')

    @cached_property
    def symbols(self):
        rows = run([self.tools / 'llvm-nm', '--format=posix', '--print-size', '--demangle', self.path],
                   capture=True).stdout.decode().splitlines()
        symbols = []
        for row in rows:
            fields = row.rsplit(maxsplit=3)
            if len(fields) == 4 and len(fields[1]) == 1:
                name, _, addr, size = fields
                symbols.append((name, int(addr, 16), int(size, 16)))
        return symbols

    @cached_property
    def idle(self):
        disassembly = run([self.tools / 'llvm-objdump', '-d', '--no-show-raw-insn', self.path],
                          capture=True).stdout.decode()
        addresses = re.findall(r'^\s*([0-9a-f]+):\s+wfi\s*$', disassembly, re.MULTILINE)
        if not addresses:
            raise ValueError(f'{self.path}: no firmware idle instruction')
        return [int(addr, 16) for addr in addresses]

    def largest_flash_symbols(self, count):
        return sorted(((size, name) for name, addr, size in self.symbols if FLASH <= addr < FLASH_END and size),
                      reverse=True)[:count]

    def measure(self, c_heap=None):
        from unicorn import Uc, UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS, UC_MODE_THUMB
        from unicorn.arm_const import UC_ARM_REG_SP, UC_CPU_ARM_CORTEX_M4

        cpu = Uc(UC_ARCH_ARM, UC_MODE_MCLASS | UC_MODE_THUMB)
        cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M4)
        cpu.mem_map(FLASH, FLASH_END - FLASH)
        cpu.mem_map(SRAM_START, SRAM_END - SRAM_START)
        cpu.mem_map(0x40000000, 0x30000)  # GPIOA, RCC, and UART4.
        cpu.mem_map(0xE000E000, 0x1000)  # System control block.
        cpu.mem_write(UART4, b'\xc0\0\0\0')  # Transmitter ready, transmit complete.
        cpu.mem_write(self.static_end, bytes([STACK_FILL]) * (SRAM_END - self.static_end))
        for load in self.loads:
            if load.stored and FLASH <= load.physical < FLASH_END:
                cpu.mem_write(load.physical, self.data[load.offset:load.offset + load.stored])
        if c_heap is not None:
            # Patch the initial .data value at its load address, before startup copies it.
            (address,) = [addr for name, addr, size in self.symbols if name == 'benchmark_heap_bytes' and size == 4]
            (load,) = [load for load in self.loads if load.virtual <= address <= load.virtual + load.stored - 4]
            cpu.mem_write(load.physical + address - load.virtual, struct.pack('<I', c_heap))
        sp, entry = struct.unpack('<II', cpu.mem_read(FLASH, 8))
        if sp != SRAM_END or not (FLASH < entry < FLASH_END and entry & 1):
            raise ValueError(f'{self.path}: invalid reset vectors {sp:#x}, {entry:#x}')
        cpu.reg_write(UC_ARM_REG_SP, sp)
        stopped = False
        output = bytearray()

        def idle(cpu, _address, _size, _data):
            nonlocal stopped
            stopped = True
            cpu.emu_stop()

        def tx(cpu, _access, _address, _size, value, _data):
            output.append(value & 0xff)
            if len(output) > 1024:
                cpu.emu_stop()

        cpu.hook_add(UC_HOOK_MEM_WRITE, tx, begin=UART4 + 4, end=UART4 + 4)
        for address in self.idle:
            cpu.hook_add(UC_HOOK_CODE, idle, begin=address, end=address)
        cpu.emu_start(entry, FLASH_END, count=10_000_000)
        if not stopped:
            raise RuntimeError(f'{self.path}: did not reach idle; UART output {bytes(output)!r}')
        stack = cpu.mem_read(self.static_end, SRAM_END - self.static_end)
        untouched = next((i for i, value in enumerate(stack) if value != STACK_FILL), len(stack))
        if untouched == 0:
            raise RuntimeError(f'{self.path}: stack reached static data')
        return bytes(output).replace(b'\r\n', b'\n'), len(stack) - untouched
