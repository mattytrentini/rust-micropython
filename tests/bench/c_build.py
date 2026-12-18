import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

UPSTREAM_REV = '453ff80f681d418b80b2a1c2ba3ba5eaf6869033'
C_BUILD_IMAGE = (
    'micropython/build-micropython-arm'
    '@sha256:a098e1eeae85830e0ed9a068934937933972c58df8fc1ba57c37d60c2b35b5d2'
)
RECIPE = Path(__file__).with_name('c')


def stage_source(upstream: Path, work: Path) -> Path:
    source = work / f'source-{UPSTREAM_REV}'
    if not source.is_dir():
        # Extract tracked files at the pin, not the user's possibly dirty tree.
        # mpy-cross is needed by mpbuild even though the inputs are already compiled.
        with tempfile.TemporaryDirectory(dir=work) as tmp, tempfile.TemporaryFile() as archive:
            subprocess.run([
                'git', '-C', upstream, 'archive', UPSTREAM_REV, 'py', 'shared', 'extmod',
                'mpy-cross', 'ports/bare-arm/mphalport.h', 'ports/stm32/boards/PYBV11/board.json',
            ], stdout=archive, check=True)
            archive.seek(0)
            with tarfile.open(fileobj=archive) as tar:
                tar.extractall(tmp, filter='data')
            Path(tmp).rename(source)
    return source


def registered_files(root: Path, prefix: str = ''):
    entries = sorted(root.iterdir())
    packages = {
        path.name for path in entries
        if not path.is_symlink() and path.is_dir() and '.' not in path.name
        and (path / '__init__.mpy').is_file()
    }
    for path in entries:
        if path.is_symlink():
            continue
        name = prefix + path.name
        if path.name in packages:
            yield name, None
            yield name + '/__init__.mpy', path / '__init__.mpy'
            yield from registered_files(path, name + '/')
        elif (path.is_file() and path.suffix == '.mpy' and '.' not in path.stem
                and path.stem != '__init__' and path.stem not in packages):
            yield name, path


def c_array(name: str, path: Path) -> str:
    data = path.read_bytes()
    rows = ('    ' + ', '.join(f'0x{byte:02x}' for byte in data[i:i + 16]) + ',\n'
            for i in range(0, len(data), 16))
    return f'static const uint8_t {name}[] = {{\n' + ''.join(rows) + '};\n'


def mpy_header(entry: Path, modules: Path | None) -> bytes:
    arrays = [c_array('benchmark_entry', entry)]
    table = ['static const rom_file_t rom_files[] = {\n']
    if modules is not None:
        for i, (name, path) in enumerate(registered_files(modules)):
            # Three-digit octal escapes cannot consume any following path bytes.
            path_literal = ''.join(f'\\{byte:03o}' for byte in name.encode('utf-8'))
            if path is None:
                table.append(f'    {{"{path_literal}", NULL, 0}},\n')
            else:
                symbol = f'module_{i}'
                arrays.append(c_array(symbol, path))
                table.append(f'    {{"{path_literal}", {symbol}, sizeof({symbol})}},\n')
    table.append('    {NULL, NULL, 0},\n};\n')
    return ''.join(arrays + table).encode('ascii')


def write_if_changed(path: Path, data: bytes) -> None:
    if not path.exists() or path.read_bytes() != data:
        path.write_bytes(data)


def build_c(upstream: Path, work: Path, entry: Path, modules: Path | None) -> Path:
    """Build a standalone ELF without modifying upstream or deploying firmware."""
    work = work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    source = stage_source(upstream, work)
    port = source / 'ports' / 'bare-arm'
    port.mkdir(exist_ok=True)
    for filename in ('Makefile', 'main.c', 'mpconfigport.h', 'stm32f405.ld', 'system.c'):
        write_if_changed(port / filename, (RECIPE / filename).read_bytes())
    write_if_changed(source / 'ports' / 'stm32' / 'Makefile', (RECIPE / 'stm32.mk').read_bytes())
    write_if_changed(port / 'benchmark_mpy.h', mpy_header(entry, modules))

    log = work / 'mpbuild.log'
    with log.open('wb') as output:
        result = subprocess.run([
            'mpbuild', 'build', '--build-container', C_BUILD_IMAGE, 'PYBV11',
        ], cwd=source, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
            env=os.environ | {'MICROPY_DIR': str(source)})
    elf = port / 'build' / 'firmware.elf'
    if result.returncode or not elf.is_file():
        raise RuntimeError(f'C firmware build failed ({log}):\n{log.read_text(errors="replace")}')
    return elf
