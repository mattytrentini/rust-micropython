use crate::{
    packed_strings::{packed_strings, PackedStrings},
    Error, Value,
};

macro_rules! kinds {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Eq, PartialEq)]
        pub(crate) enum Kind { $($name),+ }
        impl Kind {
            const ALL: &[Self] = &[$(Self::$name),+];
            const NAMES: PackedStrings = packed_strings!($(stringify!($name)),+);

            pub fn named(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|kind| kind.name() == name)
            }

            pub fn name(self) -> &'static str {
                Self::NAMES.get(self as usize).unwrap()
            }
        }
    };
}

kinds!(
    BaseException,
    Exception,
    ArithmeticError,
    LookupError,
    ZeroDivisionError,
    OverflowError,
    IndexError,
    KeyError,
    ValueError,
    TypeError,
    NameError,
    AttributeError,
    RuntimeError,
    MemoryError,
    AssertionError,
    ImportError,
    OSError,
    StopIteration,
    KeyboardInterrupt,
    SystemExit,
    GeneratorExit,
);

impl Kind {
    pub fn matches(self, class: Self) -> bool {
        let mut current = Some(self);
        while let Some(kind) = current {
            if kind == class {
                return true;
            }
            current = match kind {
                Self::BaseException => None,
                Self::Exception
                | Self::SystemExit
                | Self::KeyboardInterrupt
                | Self::GeneratorExit => Some(Self::BaseException),
                Self::ZeroDivisionError | Self::OverflowError => Some(Self::ArithmeticError),
                Self::IndexError | Self::KeyError => Some(Self::LookupError),
                _ => Some(Self::Exception),
            };
        }
        false
    }

    pub fn class(self) -> Value {
        Value((CLASS_BASE + self as usize) << 3)
    }

    pub fn instance(self) -> Value {
        Value((INSTANCE_BASE + self as usize) << 3)
    }
}

macro_rules! faults {
    ($($fault:ident: $kind:ident => $message:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) enum Fault { $($fault),+ }
        impl Fault {
            const ALL: &[Self] = &[$(Self::$fault),+];
            const KINDS: &[Kind] = &[$(Kind::$kind),+];
            const MESSAGES: PackedStrings = packed_strings!($($message),+);

            pub fn kind(self) -> Kind {
                Self::KINDS[self as usize]
            }

            pub fn message(self) -> &'static str {
                Self::MESSAGES.get(self as usize).unwrap()
            }
        }
    };
}

faults!(
    HeapExhausted: MemoryError => "object heap exhausted",
    RangeIndexType: TypeError => "range index must be an integer",
    RangeIndex: IndexError => "range index out of range",
    ExpectedList: TypeError => "expected a list",
    ListIndexType: TypeError => "list index must be an integer",
    ListIndex: IndexError => "list index out of range",
    TupleIndex: IndexError => "tuple index out of range",
    RangeArity: TypeError => "range expects one to three arguments",
    RangeArgument: TypeError => "range arguments must be integers",
    ZeroStep: ValueError => "zero step",
    NotInteger: TypeError => "non-integer operand",
    Arity: TypeError => "wrong number of positional arguments",
    MissingArgument: TypeError => "function missing a required argument",
    MissingKeywordOnly: TypeError => "function missing a required keyword-only argument",
    KeywordName: TypeError => "keywords must be strings",
    KeywordMapping: TypeError => "** argument must be a dictionary",
    DuplicateKeyword: TypeError => "function got multiple values for an argument",
    UnknownKeyword: TypeError => "unexpected keyword argument",
    Recursion: RuntimeError => "recursion limit exceeded",
    GeneratorRunning: ValueError => "generator already executing",
    GeneratorSend: TypeError => "can't send non-None value to a just-started generator",
    GeneratorStop: RuntimeError => "generator raised StopIteration",
    GeneratorIgnoredExit: RuntimeError => "generator ignored GeneratorExit",
    UnboundLocal: NameError => "unbound local",
    UndefinedName: NameError => "undefined name",
    NotIterable: TypeError => "object is not iterable",
    UnpackLength: ValueError => "wrong number of values to unpack",
    LenArity: TypeError => "len expects one argument",
    LenType: TypeError => "len requires a list, tuple, range, or dictionary",
    NotCallable: TypeError => "object is not callable",
    DivisionByZero: ZeroDivisionError => "integer division by zero",
    NoActiveException: RuntimeError => "no active exception to reraise",
    InvalidRaise: TypeError => "exceptions must derive from BaseException",
    InvalidMatch: TypeError => "exception handler requires an exception class",
    ModuleNotFound: ImportError => "module not found",
    RelativeImport: ImportError => "relative import has no matching parent package",
    ImportName: ImportError => "cannot import name",
    ImportRead: ImportError => "cannot read module",
    ImportVersion: ValueError => "incompatible .mpy file",
    ModuleAttribute: AttributeError => "module attribute not found",
    Attribute: AttributeError => "attribute not found",
    ClassName: TypeError => "class name must be a string",
    ClassBase: TypeError => "base must be a class",
    InitReturn: TypeError => "__init__() should return None",
    DictKeyType: TypeError => "dictionary keys must be strings or small integers",
);

impl Fault {
    pub fn instance(self) -> Value {
        Value((FAULT_BASE + self as usize) << 3)
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault.kind().name(), fault.message())
    }
}

// Tag-zero immediates, directly following builtins and before the heap handles.
const CLASS_BASE: usize = (Value::CLOSE.0 >> 3) + 1;
const INSTANCE_BASE: usize = CLASS_BASE + Kind::ALL.len();
const FAULT_BASE: usize = INSTANCE_BASE + Kind::ALL.len();
pub(crate) const HEAP_BASE: usize = (FAULT_BASE + Fault::ALL.len()) << 3;

impl Value {
    pub(crate) fn exception_class(self) -> Option<Kind> {
        self.immediate_at(CLASS_BASE, Kind::ALL)
    }

    pub(crate) fn empty_exception(self) -> Option<Kind> {
        self.immediate_at(INSTANCE_BASE, Kind::ALL)
    }

    pub(crate) fn fault(self) -> Option<Fault> {
        self.immediate_at(FAULT_BASE, Fault::ALL)
    }

    fn immediate_at<T: Copy>(self, base: usize, table: &[T]) -> Option<T> {
        if self.tag() == 0 {
            table.get(self.index().wrapping_sub(base)).copied()
        } else {
            None
        }
    }
}

pub(crate) enum Failure {
    Fatal(Error),
    Fault(Fault),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Fatal(error)
    }
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

pub(crate) type StepResult<T> = Result<T, Failure>;
