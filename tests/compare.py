"""Compare compiler-free PyBoard firmware on the same stock .mpy workloads."""

import argparse
from functools import cache
import hashlib
import os
from pathlib import Path
import shutil
import sys

from bench.arm import Firmware
from bench.c_build import UPSTREAM_REV, build_c
from quality import BOARD, ROOT, TARGET, build_env, cargo, llvm_tools, run


WORKLOADS = Path(__file__).resolve().parent / 'bench' / 'workloads'
NAMES = ('sum_squares', 'dictionaries', 'imports')
ARENA = 4096
STEP = 256


def compile_workload(upstream, work, name):
    mpy_cross = upstream / 'mpy-cross/build/mpy-cross'
    tree = work / name / 'bytecode'
    modules = work / name / 'modules' if name == 'imports' else None
    source_dir = WORKLOADS / name if modules else WORKLOADS
    sources = (sorted(source_dir.rglob('*.py')) if modules else
               [ROOT / 'examples/sum_squares.py' if name == 'sum_squares' else WORKLOADS / 'dictionaries.py'])
    for source in sources:
        rel = source.relative_to(source_dir) if modules else Path(source.name)
        out = (tree / rel).with_suffix('.mpy')
        out.parent.mkdir(parents=True, exist_ok=True)
        run([mpy_cross, '-msmall-int-bits=31', '-s', rel.as_posix(), '-o', out, source])
        if modules and rel != Path('main.py'):
            dest = (modules / rel).with_suffix('.mpy')
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(out, dest)
    return tree / ('main.mpy' if modules else f'{name}.mpy'), modules


def rust_elf(target, entry, modules, objects, metadata):
    env = build_env(entry, modules)
    if (objects, metadata) == (ARENA, ARENA):
        env.pop('MPY_OBJECT_BYTES', None)
        env.pop('MPY_METADATA_BYTES', None)
    else:
        env.update(MPY_OBJECT_BYTES=str(objects), MPY_METADATA_BYTES=str(metadata))
    cargo(BOARD / 'Cargo.toml', target, 'build', '--target', TARGET, '--release', env=env)
    return target / TARGET / 'release/mpy-pyboard'


def try_image(firmware, expected, label, c_heap=None):
    output, stack = firmware.measure(c_heap)
    if output == expected:
        return stack
    if b'MemoryError:' in output:
        return None
    raise AssertionError(f'{label}: expected {expected!r}, got {output!r}')


def first_fit(limit, trial):
    # Sweep upward rather than assuming that GC timing and fragmentation
    # make success monotonic as an arena grows.
    for size in range(STEP, limit + 1, STEP):
        if trial(size) is not None:
            return size
    raise AssertionError(f'no {STEP} B budget through {limit} B passed')


def check_bytecode(firmware, entry, modules):
    files = [entry, *sorted(modules.rglob('*.mpy'))] if modules else [entry]
    for path in files:
        if path.read_bytes() not in firmware.data:
            raise AssertionError(f'{firmware.path}: missing exact bytes of {path.name}')


def compare(upstream, work, name, tools):
    entry, modules = compile_workload(upstream, work, name)
    reference = upstream / 'ports/unix/build-standard/micropython'
    expected = run([reference, '-m', entry.stem], cwd=entry.parent,
                   env=os.environ | {'MICROPYPATH': str(entry.parent)}, capture=True).stdout
    if not expected:
        raise AssertionError(f'{name}: reference did not print a checksum')

    c = Firmware(build_c(upstream, work / 'c', entry, modules), tools)
    target = work / 'rust'
    rust = Firmware(rust_elf(target, entry, modules, ARENA, ARENA), tools)
    for image, label in ((c, 'c'), (rust, 'rust')):
        check_bytecode(image, entry, modules)
        shutil.copyfile(image.path, work / name / f'{label}.elf')
    print(f'{name}: {len(entry.read_bytes())} B entry, {hashlib.sha256(entry.read_bytes()).hexdigest()}',
          file=sys.stderr, flush=True)

    c_stack_default = try_image(c, expected, f'{name}/C default')

    @cache
    def c_trial(heap):
        if heap == 2 * ARENA:
            return c_stack_default
        return try_image(c, expected, f'{name}/C with {heap} B GC heap', heap)

    @cache
    def rust_trial(objects, metadata):
        image = (rust if (objects, metadata) == (ARENA, ARENA) else
                 Firmware(rust_elf(target, entry, modules, objects, metadata), tools))
        stack = try_image(image, expected, f'{name}/Rust with {objects} B objects and {metadata} B metadata')
        return None if stack is None else (stack, image.static)

    rust_default = rust_trial(ARENA, ARENA)
    if c_stack_default is None or rust_default is None:
        raise AssertionError(f'{name}: default firmware did not complete')
    # Cache symbol diagnostics while both paths still name the default binaries.
    if name == 'sum_squares':
        for image, label in ((c, 'C'), (rust, 'Rust')):
            print(f'{label} largest flash symbols: {image.largest_flash_symbols(6)}', file=sys.stderr)

    c_heap = first_fit(2 * ARENA, c_trial)
    metadata = first_fit(ARENA, lambda size: rust_trial(ARENA, size))
    objects = first_fit(ARENA, lambda size: rust_trial(size, metadata))
    # The floor is a measured setting, not just the sum of two independent estimates.
    rust_pass = rust_trial(objects, metadata)
    c_stack = c_trial(c_heap)
    assert c_stack is not None and rust_pass is not None
    rust_stack, rust_static = rust_pass
    c_fixed = c.static - 2 * ARENA
    return (
        (name, 'C', c.flash, c.static, c_stack_default, str(c_heap), c_stack, c_fixed + c_heap + c_stack),
        (name, 'Rust', rust.flash, rust.static, rust_default[0], f'{objects} + {metadata}',
         rust_stack, rust_static + rust_stack),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--upstream', type=Path, default=ROOT.parent / 'upstream')
    parser.add_argument('--workload', choices=NAMES, action='append', help='default: all three workloads')
    options = parser.parse_args()
    upstream = options.upstream.resolve()
    revision = run(['git', '-C', upstream, 'rev-parse', 'HEAD'], capture=True).stdout.decode().strip()
    if revision != UPSTREAM_REV:
        parser.error(f'need upstream {UPSTREAM_REV}, found {revision}')
    for exe in ('mpy-cross/build/mpy-cross', 'ports/unix/build-standard/micropython'):
        if not (upstream / exe).is_file():
            parser.error(f'missing reference tool: {upstream / exe}')
    work = ROOT / 'target' / 'compare'
    work.mkdir(parents=True, exist_ok=True)
    tools = llvm_tools()
    rows = [row for name in options.workload or NAMES for row in compare(upstream, work, name, tools)]
    print('| Workload | VM | Flash | Static RAM | Stack at default | Passing heap(s) | Stack at passing setting | Passing RAM + observed stack |')
    print('|---|---|---:|---:|---:|---:|---:|---:|')
    for row in rows:
        print('| ' + ' | '.join(map(str, row)) + ' |')


if __name__ == '__main__':
    main()
