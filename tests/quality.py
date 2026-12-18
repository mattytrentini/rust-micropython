"""Check the Rust port against a built upstream checkout and the STM32 budget."""

import argparse
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = Path(__file__).resolve().parent / 'fixtures'
BOARD = ROOT / 'pyboard'
TARGET = 'thumbv7em-none-eabihf'
SRAM_START, SRAM_END = 0x20000000, 0x20020000
PROBE_BASE = 0x20006008
PROBE_OUTPUT_BYTES = 512
# Intentional increases need review, not an automatic budget bump.
FLASH_BUDGET = 47216
STATIC_RAM_BUDGET = 8228
IMPORT_STACK_BUDGET = 1280


def run(argv, *, env=None, cwd=None, capture=False, check=True):
    return subprocess.run(argv, env=env, cwd=cwd, capture_output=capture, check=check, timeout=90)


def expect(actual, expected, context):
    if actual != expected:
        raise AssertionError(f'{context}: expected {expected!r}, got {actual!r}')


def cargo(manifest, target_dir, *args, env=None):
    run(['cargo', args[0], '--manifest-path', manifest, '--target-dir', target_dir,
         '--locked', *args[1:]], env=env)


def build_env(entry, modules=None, base=None):
    env = os.environ.copy()
    env.pop('MPY_MODULE_DIR', None)
    env.pop('MPY_RAM_BASE', None)
    env['MPY_FILE'] = str(entry)
    if modules is not None:
        env['MPY_MODULE_DIR'] = str(modules)
    if base is not None:
        env['MPY_RAM_BASE'] = hex(base)
    return env


def llvm_tools():
    version = run(['rustc', '-vV'], capture=True).stdout.decode()
    host = next(line.removeprefix('host: ') for line in version.splitlines() if line.startswith('host: '))
    sysroot = Path(os.fsdecode(run(['rustc', '--print', 'sysroot'], capture=True).stdout.strip()))
    return sysroot / 'lib' / 'rustlib' / host / 'bin'


def flash_footprint(elf):
    headers = run(['readelf', '-lW', elf], capture=True).stdout.decode().splitlines()
    flash = ram = 0
    for line in headers:
        cols = line.split()
        if cols and cols[0] == 'LOAD':
            va, pa, stored, live = (int(n, 16) for n in cols[2:6])
            if 0x08000000 <= pa < 0x08100000:
                if not (pa + stored <= 0x08004000 or pa >= 0x08020000):
                    raise AssertionError('flash image overlaps the PyBoard filesystem')
                flash += stored
            if SRAM_START <= va < SRAM_END:
                ram += live
    if not (0 < flash <= FLASH_BUDGET and 0 < ram <= STATIC_RAM_BUDGET):
        raise AssertionError(f'firmware exceeds budget: flash {flash}/{FLASH_BUDGET} B, static RAM {ram}/{STATIC_RAM_BUDGET} B')
    print(f'Standalone STM32: {flash} B flash, {ram} B static RAM (excluding stack)', flush=True)


def probe_output(image, span, profile_layout=None):
    from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB
    from unicorn.arm_const import UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0, UC_ARM_REG_SP

    entry, = struct.unpack_from('<I', image)
    if not (len(image) <= span <= SRAM_END - PROBE_BASE and entry & 1
            and PROBE_BASE + 4 <= (entry & ~1) < PROBE_BASE + len(image)):
        raise AssertionError('invalid RAM probe layout or entry pointer')
    cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    cpu.mem_map(SRAM_START, SRAM_END - SRAM_START)
    cpu.mem_write(PROBE_BASE, image)
    observer = None
    if profile_layout is not None:
        from ram_profile import RamObserver

        observer = RamObserver(cpu, profile_layout, PROBE_BASE, PROBE_BASE + span, SRAM_END)
    cpu.reg_write(UC_ARM_REG_SP, SRAM_END)
    cpu.reg_write(UC_ARM_REG_LR, SRAM_START | 1)
    cpu.emu_start(entry, SRAM_START, count=150_000_000)
    expect(cpu.reg_read(UC_ARM_REG_PC), SRAM_START, 'RAM probe return PC')
    output = cpu.reg_read(UC_ARM_REG_R0)
    if not PROBE_BASE <= output <= PROBE_BASE + span - 4 - PROBE_OUTPUT_BYTES:
        raise AssertionError(f'RAM probe returned an out-of-image buffer: {output:#x}')
    length, = struct.unpack('<i', cpu.mem_read(output, 4))
    count = length if length >= 0 else -length - 1
    if count > PROBE_OUTPUT_BYTES:
        raise AssertionError(f'invalid RAM probe output length: {length}')
    profile = observer.summary() if observer is not None else None
    return length >= 0, bytes(cpu.mem_read(output + 4, count)), profile


class BoardChecks:
    def __init__(self, target_dir, work, ram_profile):
        self.target_dir = target_dir
        self.work = work
        self.tools = llvm_tools()
        self.manifest = BOARD / 'Cargo.toml'
        self.flags = ('--target', TARGET, '--release')
        self.probe_flags = (*self.flags, '--no-default-features', '--features', 'ram-probe')
        self.ram_profile = ram_profile
        self.profiles = {}

    def lint_and_size(self, baseline):
        env = build_env(baseline)
        cargo(self.manifest, self.target_dir / 'flash', 'clippy', *self.flags, '--', '-D', 'warnings', env=env)
        cargo(self.manifest, self.target_dir / 'flash', 'build', *self.flags, env=env)
        flash_footprint(self.target_dir / 'flash' / TARGET / 'release' / 'mpy-pyboard')
        cargo(self.manifest, self.target_dir / 'ram', 'clippy', *self.probe_flags, '--', '-D', 'warnings',
              env=build_env(baseline, base=PROBE_BASE))

    def execute(self, entry, modules=None, profile_label=None):
        target = self.target_dir / 'ram'
        cargo(self.manifest, target, 'build', *self.probe_flags, env=build_env(entry, modules, PROBE_BASE))
        elf = target / TARGET / 'release' / 'mpy-pyboard'
        symbols = run([self.tools / 'llvm-nm', '--format=posix', '--print-size', '--demangle', elf],
                      capture=True).stdout.decode()
        span = next(int(line.split()[2], 16) for line in symbols.splitlines() if line.startswith('__ram_image_size '))
        image = self.work / 'probe.bin'
        run([self.tools / 'llvm-objcopy', '-O', 'binary', elf, image])
        observed = None
        if self.ram_profile and profile_label is not None:
            from ram_profile import profile_layout

            def disassemble(start, stop):
                return run([self.tools / 'llvm-objdump', '-d', '--no-show-raw-insn',
                            f'--start-address={start}', f'--stop-address={stop}', elf],
                           capture=True).stdout.decode()

            observed = profile_layout(symbols, disassemble)
        success, data, profile = probe_output(image.read_bytes(), span, observed)
        if profile is not None:
            if not profile.gc_count:
                raise AssertionError(f'{profile_label}: profiling fixture did not collect')
            if profile_label == 'imports' and profile.stack_observed > IMPORT_STACK_BUDGET:
                raise AssertionError(f'{profile_label}: observed stack {profile.stack_observed}/{IMPORT_STACK_BUDGET} B')
            self.profiles[profile_label] = profile
        return success, data

    def print_profiles(self):
        if not self.profiles:
            return
        print('\nCortex-M4 RAM profile (bytes, except GC count):')
        print('| Workload | Metadata peak | Min largest free block | Total free at that sample |'
              ' GC count | Peak live after GC | Last live after GC | Stack high-water (observed) |')
        print('|---|---:|---:|---:|---:|---:|---:|---:|')
        for name, profile in self.profiles.items():
            print(f'| {name} | {profile.metadata_peak} | {profile.largest_free_min} |'
                  f' {profile.free_at_min} | {profile.gc_count} | {profile.gc_live_peak} |'
                  f' {profile.gc_live_last} | {profile.stack_observed} |')


def check(upstream, host_only, ram_profile):
    cross = upstream / 'mpy-cross' / 'build' / 'mpy-cross'
    reference = upstream / 'ports' / 'unix' / 'build-standard' / 'micropython'
    target = ROOT / 'target' / 'quality'
    runner = target / 'host' / 'release' / 'mpy-run'
    for path in (cross, reference):
        if not path.is_file():
            raise SystemExit(f'missing reference executable: {path}')
    for crate in (ROOT, BOARD):
        run(['cargo', 'fmt', '--manifest-path', crate / 'Cargo.toml', '--check'])
    run(['bash', '-n', BOARD / 'run-in-ram.sh'])
    cargo(ROOT / 'Cargo.toml', target / 'host', 'clippy', '--all-targets', '--', '-D', 'warnings')
    cargo(ROOT / 'Cargo.toml', target / 'host', 'test', '--lib')
    cargo(ROOT / 'Cargo.toml', target / 'host', 'build', '--release')

    def compile_mpy(source, out, source_name=None):
        out.parent.mkdir(parents=True, exist_ok=True)
        run([cross, '-msmall-int-bits=31', '-s', source_name or source.name, '-o', out, source])

    def compare(label, entry, modules=None, error=None, c_options=(), profile=False):
        env = os.environ | {'MICROPYPATH': str(entry.parent)}
        c = run([reference, *c_options, '-m', entry.stem], env=env, cwd=entry.parent, capture=True, check=False)
        rust = run([runner, entry], capture=True, check=False)
        expect(c.returncode != 0, error is not None, f'{label}: C exit status ({c.stderr!r})')
        expect(rust.returncode != 0, error is not None, f'{label}: Rust exit status ({rust.stderr!r})')
        expect(rust.stdout, c.stdout, f'{label}: x86 stdout')
        if error is not None and (error not in c.stderr or error not in rust.stderr):
            raise AssertionError(f'{label}: C stderr {c.stderr!r}, Rust stderr {rust.stderr!r}')
        if board is not None:
            success, data = board.execute(entry, modules, profile_label=label if profile else None)
            expect(success, error is None, f'{label}: Cortex-M4 status ({data!r})')
            if error is None:
                expect(data, c.stdout, f'{label}: Cortex-M4 stdout')
            elif not (data.startswith(c.stdout) and error in data[len(c.stdout):]):
                raise AssertionError(f'{label}: unexpected Cortex-M4 diagnostic {data!r}')
        print(f'{label}: matched C MicroPython', flush=True)

    with tempfile.TemporaryDirectory(prefix='mpy-quality-') as temp:
        work = Path(temp)
        board = None if host_only else BoardChecks(target, work, ram_profile)
        baseline = work / 'sum_squares.mpy'
        compile_mpy(ROOT / 'examples' / 'sum_squares.py', baseline)
        if board is not None:
            board.lint_and_size(baseline)
        compare('sum_squares', baseline)
        for name in ('imports', 'functions', 'classes', 'dictionaries', 'keywords'):
            tree, deps = work / name, work / (name + '-deps')
            for source in sorted((FIXTURES / name).rglob('*.py')):
                rel = source.relative_to(FIXTURES / name)
                if rel.name == 'capacity.py':
                    continue
                artifact = tree / rel.with_suffix('.mpy')
                compile_mpy(source, artifact, rel.as_posix())
                if rel != Path('main.py'):
                    dependency = deps / rel.with_suffix('.mpy')
                    dependency.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(artifact, dependency)
            compare(name, tree / 'main.mpy', deps, profile=name in ('imports', 'classes', 'dictionaries'))

        for name, error in (('exceptions', None), ('range_loop', None), ('keyword_gc', None),
                            ('list_gc', None), ('star_calls', None), ('formatting', None),
                            ('namespace_mutations', None), ('closures', None),
                            ('generators', None), ('generator_gc', None), ('generator_reuse', None),
                            ('exception_uncaught', b"ValueError: ('uncaught', 3)"),
                            ('range_zero_step', b'ValueError:'), ('list_invalid', b'IndexError:')):
            entry = work / (name + '.mpy')
            compile_mpy(FIXTURES / (name + '.py'), entry)
            compare(name, entry, error=error,
                    profile=name in ('keyword_gc', 'star_calls', 'closures', 'generator_gc'))

        # Constrain the C heap too when the test requires MemoryError to occur.
        for name, error in (('exception_gc', None), ('iter_unpack', None), ('list_oom', b'MemoryError:')):
            entry = work / (name + '.mpy')
            compile_mpy(FIXTURES / (name + '.py'), entry)
            compare(name, entry, error=error, c_options=('-X', 'heapsize=32k'), profile=name == 'iter_unpack')

        if board is not None:
            capacity = work / 'capacity.mpy'
            compile_mpy(FIXTURES / 'dictionaries' / 'capacity.py', capacity)
            success, data = board.execute(capacity, profile_label='dictionary capacity')
            first, empty, replacement = data.splitlines()
            inserted, last, missing = first.split()
            if not (success and 448 <= int(inserted) < 1024 and int(last) == int(inserted) - 1
                    and missing == b'True' and empty == b'0' and replacement == b'42'):
                raise AssertionError(f'dictionary capacity or recovery failed: {data!r}')
            print(f'Cortex-M4: dictionary OOM at {int(inserted)} entries, then reused memory', flush=True)

            # A valid stock image whose qstr table does not fit the MCU heap.
            oom_dir = work / 'oversize'
            oom_dir.mkdir()
            source = oom_dir / 'oversized.py'
            source.write_text(''.join(f'value_{i} = 0\n' for i in range(1200)), encoding='utf-8')
            heavy = oom_dir / 'oversized.mpy'
            compile_mpy(source, heavy)
            source.unlink()
            run([runner, heavy], capture=True)
            expect(board.execute(heavy), (False, b'mpy: MemoryError: bytecode metadata allocation failed\n'), 'Cortex-M4 loader OOM')
            source = work / 'import_oom.py'
            source.write_text('try:\n    import oversized\nexcept MemoryError:\n    print("import OOM caught")\n', encoding='utf-8')
            entry = source.with_suffix('.mpy')
            compile_mpy(source, entry)
            expect(board.execute(entry, oom_dir), (True, b'import OOM caught\n'), 'Cortex-M4 import OOM')
            print('Cortex-M4: loader and import OOM returned cleanly', flush=True)
            board.print_profiles()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--upstream', type=Path, default=ROOT.parent / 'upstream')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--host-only', action='store_true', help='skip Cortex-M4 checks (CI runs both)')
    mode.add_argument('--ram-profile', action='store_true', help='profile RAM on selected Cortex-M4 fixtures')
    args = parser.parse_args()
    check(args.upstream.resolve(), args.host_only, args.ram_profile)
