#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod exception;
mod format;
mod heap;
mod mpy;
mod packed_strings;
mod qstr;
mod range;
mod vm;

use core::fmt;
pub use heap::ObjectArena;

type Result<T, E = Error> = core::result::Result<T, E>;

/// A load or execution error in the bytecode-only runtime.
#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Invalid(&'static str),
    Unsupported(&'static str),
    Opcode(u8),
    OutOfMemory,
    Runtime(&'static str),
    /// An uncaught VM fault: exception class and message.
    Fault(&'static str, &'static str),
    Uncaught(&'static str, alloc::string::String),
    Output,
}

impl Error {
    /// Write the diagnostic without allocating a string or using a format template.
    pub fn write_to(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        let (prefix, message) = match self {
            Self::Invalid(msg) => ("invalid bytecode: ", *msg),
            Self::Unsupported(msg) => ("unsupported: ", *msg),
            Self::Opcode(op) => {
                out.write_str("unsupported opcode 0x")?;
                return format::hex_byte(out, *op);
            }
            Self::OutOfMemory => {
                return out.write_str("MemoryError: bytecode metadata allocation failed")
            }
            Self::Runtime(msg) => return out.write_str(msg),
            Self::Fault(kind, message) => return write_exception(out, kind, message),
            Self::Uncaught(kind, message) => return write_exception(out, kind, message),
            Self::Output => return out.write_str("could not write output"),
        };
        out.write_str(prefix)?;
        out.write_str(message)
    }
}

fn write_exception(out: &mut dyn fmt::Write, kind: &str, message: &str) -> fmt::Result {
    out.write_str(kind)?;
    if !message.is_empty() {
        out.write_str(": ")?;
        out.write_str(message)?;
    }
    Ok(())
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_to(f)
    }
}

/// A named bytecode image. Packages provide their `__init__.mpy` image.
pub struct ModuleImage<'a> {
    pub name: &'a str,
    pub bytecode: &'a [u8],
    pub package: bool,
}

/// Supplies bytecode by its absolute dotted module name.
pub trait ModuleSource {
    /// Return `None` for a missing module. Returned images must keep their bytes
    /// alive for as long as this source is borrowed.
    fn load(&self, name: &str) -> Result<Option<ModuleImage<'_>>>;
}

impl ModuleSource for &[ModuleImage<'_>] {
    fn load(&self, name: &str) -> Result<Option<ModuleImage<'_>>> {
        Ok(self
            .iter()
            .find(|image| image.name == name)
            .map(|image| ModuleImage {
                name: image.name,
                bytecode: image.bytecode,
                package: image.package,
            }))
    }
}

/// Runs bytecode-only v6 `.mpy` as `__main__` without an external module source.
pub fn run(data: &[u8], output: &mut dyn fmt::Write) -> Result<()> {
    vm::run(data, None, &mut ObjectArena::new(), output)
}

/// Runs `__main__` with a source for its `.mpy` imports.
pub fn run_with_modules(
    data: &[u8],
    source: &dyn ModuleSource,
    output: &mut dyn fmt::Write,
) -> Result<()> {
    ObjectArena::new().run_with_modules(data, source, output)
}

impl ObjectArena {
    /// Runs `__main__` using this object arena instead of allocating it on the
    /// stack. The arena is reusable; no Python objects survive between runs.
    pub fn run_with_modules(
        &mut self,
        data: &[u8],
        source: &dyn ModuleSource,
        output: &mut dyn fmt::Write,
    ) -> Result<()> {
        vm::run(data, Some(source), self, output)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Value(usize);

impl Value {
    const INT_BITS: u32 = usize::BITS - 1;
    const UNBOUND: Self = Self(0);
    const NONE: Self = Self(8);
    const FALSE: Self = Self(16);
    const TRUE: Self = Self(24);
    const PRINT: Self = Self(32);
    const LEN: Self = Self(40);
    const RANGE: Self = Self(48);
    const RANGE_ITER: Self = Self(56);
    const OBJECT: Self = Self(64);
    const BUILD_CLASS: Self = Self(72);
    const EMPTY_TUPLE: Self = Self(80);
    const ITER: Self = Self(88);
    const NEXT: Self = Self(96);
    const SEND: Self = Self(104);
    const THROW: Self = Self(112);
    const CLOSE: Self = Self(120);
    // Tag zero holds singletons and builtins first, then stable heap word offsets.
    const HEAP_BASE: usize = exception::HEAP_BASE;
    const TEXT: usize = 2;
    const FUNCTION: usize = 6;
    // The tag-4 values use one more bit to distinguish module references
    // from immutable tuples held in the bytecode constant pool.
    const MODULE: usize = 4;
    const CONSTANT_TUPLE: usize = 12;

    fn int(n: isize) -> Result<Self> {
        let tagged = Self::from_small_int(n);
        if tagged.small_int() != n {
            return Err(Error::Unsupported("integer exceeds small-int range"));
        }
        Ok(tagged)
    }

    fn from_small_int(n: isize) -> Self {
        Self(((n as usize) << 1) | 1)
    }

    fn small_int(self) -> isize {
        (self.0 as isize) >> 1
    }

    fn number(self) -> Result<isize, exception::Fault> {
        if self.0 & 1 != 0 {
            Ok(self.small_int())
        } else if self == Self::FALSE || self == Self::TRUE {
            Ok(isize::from(self == Self::TRUE))
        } else {
            Err(exception::Fault::NotInteger)
        }
    }

    fn boolean(value: bool) -> Self {
        if value {
            Self::TRUE
        } else {
            Self::FALSE
        }
    }

    fn indexed(tag: usize, index: usize) -> Self {
        // Indices address code or string table entries, each at least 8 bytes on x86-64
        // (and a str reference is 8 bytes on 32-bit). They fit in the payload bits.
        Self((index << 3) | tag)
    }

    fn module(index: usize) -> Self {
        Self((index << 4) | Self::MODULE)
    }

    fn module_index(self) -> Option<usize> {
        (self.0 & 15 == Self::MODULE).then_some(self.0 >> 4)
    }

    fn constant_tuple(index: usize) -> Self {
        Self((index << 4) | Self::CONSTANT_TUPLE)
    }

    fn constant_tuple_index(self) -> Option<usize> {
        (self.0 & 15 == Self::CONSTANT_TUPLE).then_some(self.0 >> 4)
    }

    fn heap_ref(index: usize) -> Self {
        Self(Self::HEAP_BASE + (index << 3))
    }

    fn heap_index(self) -> Option<usize> {
        if self.tag() == 0 && self.0 >= Self::HEAP_BASE {
            Some((self.0 - Self::HEAP_BASE) >> 3)
        } else {
            None
        }
    }

    fn tag(self) -> usize {
        self.0 & 7
    }

    fn index(self) -> usize {
        self.0 >> 3
    }
}
