mod call;
mod generator;
mod imports;
mod iterable;
mod objects;
mod unwind;

use alloc::{string::String, vec::Vec};
use core::{fmt, mem};

use crate::{
    exception::{Failure, Fault, Kind, StepResult},
    format,
    heap::{Heap, Marker, Roots},
    mpy::{Program, Reader},
    Error, ModuleSource, ObjectArena, Result, Value,
};
use call::{Entry, ReturnTo};
use generator::Input;
use imports::Loaded;
use unwind::{Action, Exit, Handler};

const MAX_FRAMES: usize = 128;
// Bytecode v6 reserves four operand slots for an inline iterator.
const ITER_SLOTS: usize = 4;

struct Frame<'a> {
    code: usize,
    reader: Reader<'a>,
    handler_base: usize,
    return_to: ReturnTo,
    base: usize,
    sp: usize,
    end: usize,
}

impl Frame<'_> {
    fn push(&mut self, slots: &mut [Value], value: Value) -> Result<()> {
        if self.sp == self.end {
            return Err(Error::Invalid("operand stack overflow"));
        }
        slots[self.sp] = value;
        self.sp += 1;
        Ok(())
    }

    fn pop(&mut self, slots: &mut [Value]) -> Result<Value> {
        self.sp = self.operands_start(1)?;
        Ok(mem::replace(&mut slots[self.sp], Value::UNBOUND))
    }

    fn operands_start(&self, count: usize) -> Result<usize> {
        self.sp
            .checked_sub(count)
            .filter(|&start| start >= self.base)
            .ok_or(Error::Invalid("operand stack underflow"))
    }

    fn discard_from(&mut self, slots: &mut [Value], start: usize) {
        slots[start..self.sp].fill(Value::UNBOUND);
        self.sp = start;
    }

    fn top(&self, slots: &[Value]) -> Result<Value> {
        if self.sp == self.base {
            return Err(Error::Invalid("operand stack underflow"));
        }
        Ok(slots[self.sp - 1])
    }

    fn class_scope(&self, slots: &[Value]) -> Option<Value> {
        if let ReturnTo::Class = self.return_to {
            Some(slots[self.end])
        } else {
            None
        }
    }

    fn local(&self, index: usize) -> Result<usize> {
        if index >= self.end - self.base {
            return Err(Error::Invalid("local index"));
        }
        Ok(self.end - 1 - index)
    }
}

struct Vm<'a, 'arena> {
    program: Program<'a>,
    modules: Vec<Loaded<'a>>,
    source: Option<&'a dyn ModuleSource>,
    frames: Vec<Frame<'a>>,
    handlers: Vec<Handler>,
    slots: Vec<Value>,
    heap: Heap<'arena>,
}

pub(crate) fn run<'a>(
    data: &'a [u8],
    source: Option<&'a dyn ModuleSource>,
    arena: &mut ObjectArena,
    output: &mut dyn fmt::Write,
) -> Result<()> {
    let mut program = Program::default();
    let mut modules = Vec::new();
    modules
        .try_reserve_exact(1)
        .map_err(|_| Error::OutOfMemory)?;
    modules.push(Loaded::load(&mut program, data, 0, "__main__", false)?);
    Vm {
        program,
        modules,
        source,
        frames: Vec::new(),
        handlers: Vec::new(),
        slots: Vec::new(),
        heap: Heap::new(arena),
    }
    .execute(output)
}

impl Vm<'_, '_> {
    fn execute(&mut self, output: &mut dyn fmt::Write) -> Result<()> {
        self.enter(0, Entry::Main)
            .map_err(|failure| match failure {
                Failure::Fatal(error) => error,
                Failure::Fault(fault) => fault.into(),
            })?;
        loop {
            let result = match self.step() {
                Ok(Action::Next) => continue,
                Ok(Action::Raise(value)) => {
                    self.unwind_exception(value)?;
                    continue;
                }
                Ok(Action::Exit(exit)) => {
                    if self.unwind_exit(exit)? {
                        return Ok(());
                    }
                    continue;
                }
                Ok(Action::Import { opcode, retry_at }) => self.step_import(opcode, retry_at),
                Ok(Action::Call(opcode)) => self.step_call(opcode, output),
                Ok(Action::Yield(value)) => self.generator_yield(value).map_err(Into::into),
                Ok(Action::Delegate) => self.yield_from(),
                Ok(Action::ResumeFor { generator, target }) => self.resume_generator(
                    generator,
                    Input::Send(Value::NONE),
                    ReturnTo::GenFor(target),
                ),
                Err(failure) => Err(failure),
            };
            match result {
                Ok(()) => {}
                Err(Failure::Fatal(error)) => return Err(error),
                Err(Failure::Fault(fault)) => self.unwind_exception(fault.instance())?,
            }
        }
    }

    // Release the dispatch frame before loading a module or binding arguments.
    #[inline(never)]
    fn step(&mut self) -> StepResult<Action> {
        let frame = self.frames.last_mut().unwrap();
        let slots = &mut self.slots;
        let program = &self.program;
        let current = program.codes[frame.code].module;
        let image = &self.modules[current].image;
        let opcode_at = frame.reader.position();
        let op = frame.reader.byte()?;
        // Encodings and compact opcode ranges: MicroPython py/bc0.h.
        match op {
            0x1b | 0x1c | 0x69 => {
                return Ok(Action::Import {
                    opcode: op,
                    retry_at: opcode_at,
                })
            }
            0x50..=0x52 => frame.push(
                slots,
                [Value::FALSE, Value::NONE, Value::TRUE][usize::from(op - 0x50)],
            )?,
            0x53 => frame.push(slots, Value::UNBOUND)?,
            0x54 => frame.push(slots, Value::BUILD_CLASS)?,
            0x22 => {
                let value = Value::int(frame.reader.signed()?)?;
                frame.push(slots, value)?;
            }
            0x10 => {
                let value = image.qstr(frame.reader.uint()?)?;
                frame.push(slots, value)?;
            }
            0x23 => {
                let value = *at(&image.constants, frame.reader.uint()?)?;
                frame.push(slots, value)?;
            }
            0x70..=0xaf => frame.push(slots, Value::int(isize::from(op) - 0x80)?)?,
            0x24 | 0x25 | 0xb0..=0xbf => {
                let index = if op < 0xb0 {
                    frame.reader.uint()?
                } else {
                    usize::from(op - 0xb0)
                };
                let mut value = slots[frame.local(index)?];
                if op == 0x25 {
                    value = *self.heap.cell(value)?;
                }
                if value == Value::UNBOUND {
                    return Err(Fault::UnboundLocal.into());
                }
                frame.push(slots, value)?;
            }
            0x26 | 0x27 | 0xc0..=0xcf => {
                let index = if op < 0xc0 {
                    frame.reader.uint()?
                } else {
                    usize::from(op - 0xc0)
                };
                let local = frame.local(index)?;
                let value = frame.pop(slots)?;
                if op == 0x27 {
                    *self.heap.cell(slots[local])? = value;
                } else {
                    slots[local] = value;
                }
            }
            0x11 | 0x12 => {
                let name = program.text(image.qstr(frame.reader.uint()?)?).unwrap();
                let local = if op == 0x11 {
                    frame
                        .class_scope(slots)
                        .and_then(|class| self.heap.own_attr(class, program, name))
                } else {
                    None
                };
                let value = match local.or_else(|| self.modules[current].globals.get(name).copied())
                {
                    Some(value) => value,
                    None => match name {
                        "print" => Value::PRINT,
                        "len" => Value::LEN,
                        "range" => Value::RANGE,
                        "iter" => Value::ITER,
                        "next" => Value::NEXT,
                        "object" => Value::OBJECT,
                        "__build_class__" => Value::BUILD_CLASS,
                        _ => Kind::named(name).ok_or(Fault::UndefinedName)?.class(),
                    },
                };
                frame.push(slots, value)?;
            }
            0x13 | 0x14 => {
                let name = image.qstr(frame.reader.uint()?)?;
                self.attribute(name, op == 0x14)?;
            }
            0x16 | 0x17 => {
                let key = image.qstr(frame.reader.uint()?)?;
                if let Some(class) = frame.class_scope(slots).filter(|_| op == 0x16) {
                    let value = frame.top(slots)?;
                    self.heap.set_attr(
                        class,
                        program,
                        key,
                        value,
                        &roots(slots, &self.modules, &self.handlers),
                    )?;
                    frame.pop(slots)?;
                } else {
                    let name = program.text(key).unwrap();
                    self.modules[current]
                        .globals
                        .insert(name, frame.pop(slots)?)?;
                }
            }
            0x18 => {
                let key = image.qstr(frame.reader.uint()?)?;
                let start = frame.operands_start(2)?;
                let (value, object) = (slots[start], slots[start + 1]);
                if let Some(index) = object.module_index() {
                    let name = program.text(key).unwrap();
                    if value == Value::UNBOUND {
                        self.modules[index]
                            .globals
                            .remove(name)
                            .ok_or(Fault::ModuleAttribute)?;
                    } else {
                        self.modules[index].globals.insert(name, value)?;
                    }
                } else {
                    self.heap.set_attr(
                        object,
                        program,
                        key,
                        value,
                        &roots(slots, &self.modules, &self.handlers),
                    )?;
                }
                frame.discard_from(slots, start);
            }
            0x19 | 0x1a => {
                let key = image.qstr(frame.reader.uint()?)?;
                if let Some(class) = frame.class_scope(slots).filter(|_| op == 0x19) {
                    self.heap
                        .set_attr(
                            class,
                            program,
                            key,
                            Value::UNBOUND,
                            &roots(slots, &self.modules, &self.handlers),
                        )
                        .map_err(|_| Fault::UndefinedName)?;
                } else {
                    self.modules[current]
                        .globals
                        .remove(program.text(key).unwrap())
                        .ok_or(Fault::UndefinedName)?;
                }
            }
            0x28 | 0x29 => {
                let index = frame.reader.uint()?;
                let slot = frame.local(index)?;
                let local = if op == 0x29 {
                    self.heap.cell(slots[slot])?
                } else {
                    &mut slots[slot]
                };
                if mem::replace(local, Value::UNBOUND) == Value::UNBOUND {
                    return Err(Fault::UnboundLocal.into());
                }
            }
            0x2a | 0x2b => {
                let count = frame.reader.uint()?;
                let start = frame.operands_start(count)?;
                // Keep operands rooted until allocation finishes.
                let items = &slots[start..frame.sp];
                let roots = &roots(slots, &self.modules, &self.handlers);
                let result = if op == 0x2b {
                    self.heap.list(items, roots)?
                } else {
                    self.heap.tuple(items, roots)?
                };
                frame.discard_from(slots, start);
                frame.push(slots, result)?;
            }
            0x2c => {
                let count = frame.reader.uint()?;
                let dict = self
                    .heap
                    .dict(count, &roots(slots, &self.modules, &self.handlers))?;
                frame.push(slots, dict)?;
            }
            0x62 | 0x2f => {
                let start = frame.operands_start(2)?;
                let depth = if op == 0x62 {
                    3
                } else {
                    let arg = frame.reader.uint()?;
                    if arg & 3 != 1 {
                        return Err(Error::Unsupported("non-dictionary comprehension").into());
                    }
                    (arg >> 2) + 1
                };
                let dict = slots[frame.operands_start(depth)?];
                if self.heap.dict_len(dict).is_none() {
                    return Err(Error::Invalid("dictionary store target").into());
                }
                self.heap.dict_set(
                    dict,
                    program,
                    slots[start + 1],
                    slots[start],
                    &roots(slots, &self.modules, &self.handlers),
                )?;
                frame.discard_from(slots, start);
            }
            0x55 | 0x56 => {
                let load = op == 0x55;
                let start = frame.operands_start(if load { 2 } else { 3 })?;
                let object = slots[frame.sp - 2];
                let index = slots[frame.sp - 1];
                let value = if load { Value::UNBOUND } else { slots[start] };
                let result = if self.heap.dict_len(object).is_some() {
                    // Keep object, key, and value on the traced stack through
                    // page growth or creation of a KeyError.
                    let live = &roots(slots, &self.modules, &self.handlers);
                    let result = if load {
                        self.heap.dict_get(object, program, index)?
                    } else if value == Value::UNBOUND {
                        self.heap
                            .dict_remove(object, program, index)?
                            .then_some(Value::NONE)
                    } else {
                        self.heap.dict_set(object, program, index, value, live)?;
                        Some(Value::NONE)
                    };
                    let Some(result) = result else {
                        return Ok(Action::Raise(self.heap.new_exception(
                            Kind::KeyError,
                            &[index],
                            live,
                        )?));
                    };
                    result
                } else if load {
                    if let Some(items) = program.tuple(object) {
                        let index = Heap::index_offset(index.number()?, items.len())
                            .ok_or(Fault::TupleIndex)?;
                        items[index]
                    } else {
                        self.heap.get(object, index)?
                    }
                } else {
                    if value == Value::UNBOUND {
                        return Err(Error::Unsupported("non-dictionary item deletion").into());
                    }
                    self.heap.set(object, index, value)?;
                    Value::NONE
                };
                frame.discard_from(slots, start);
                if load {
                    frame.push(slots, result)?;
                }
            }
            0x57 => {
                let value = frame.top(slots)?;
                frame.push(slots, value)?;
            }
            0x58 => {
                let start = frame.operands_start(2)?;
                let [a, b] = [slots[start], slots[start + 1]];
                frame.push(slots, a)?;
                frame.push(slots, b)?;
            }
            0x59 => {
                frame.pop(slots)?;
            }
            0x5a => {
                let start = frame.operands_start(2)?;
                slots.swap(start, start + 1);
            }
            0x5b => {
                let start = frame.operands_start(3)?;
                // [a, b, c] -> [c, a, b], with no variable-length rotation.
                slots.swap(start + 1, start + 2);
                slots.swap(start, start + 1);
            }
            0x5e => {
                let index = frame.operands_start(1)?;
                let value = slots[index];
                let iterator = self.get_iter(value)?;
                self.slots[index] = iterator;
            }
            0x5f => {
                let start = frame.operands_start(1)?;
                let end = start + ITER_SLOTS;
                if end > frame.end {
                    return Err(Error::Invalid("iterator stack overflow").into());
                }
                let value = slots[start];
                let state = if self.heap.is_generator(value) || self.heap.iterator(value).is_some()
                {
                    [Value::UNBOUND, value, Value::UNBOUND, Value::UNBOUND]
                } else {
                    iterable::start(program, &self.heap, value)?
                };
                slots[start..end].copy_from_slice(&state);
                frame.sp = end;
            }
            0x4b => {
                let offset = frame.reader.offset(false)?;
                let start = frame.operands_start(ITER_SLOTS)?;
                let item = if slots[start] == Value::UNBOUND {
                    // Generator expressions emit this same out-of-line layout.
                    let iterator = slots[start + 1];
                    if self.heap.is_generator(iterator) {
                        return Ok(Action::ResumeFor {
                            generator: iterator,
                            target: frame.reader.target(offset)?,
                        });
                    }
                    generator::iterator_next(program, &mut self.heap, iterator)?
                } else {
                    let state = (&mut slots[start..frame.sp]).try_into().unwrap();
                    iterable::next(program, &self.heap, state)?
                };
                if let Some(item) = item {
                    frame.push(slots, item)?;
                } else {
                    frame.discard_from(slots, start);
                    frame.reader.jump(offset)?;
                }
            }
            0x40 => {
                let offset = frame.reader.offset(true)?;
                let target = frame.reader.target(offset)?;
                let flags = frame.reader.byte()?;
                return Ok(Action::Exit(Exit::Jump {
                    target,
                    depth: flags & 0x7f,
                    pop_iter: flags & 0x80 != 0,
                }));
            }
            0x48 | 0x49 => {
                let offset = frame.reader.offset(false)?;
                let target = frame.reader.target(offset)?;
                self.push_handler(target, op == 0x49)?;
            }
            0x4a => {
                let offset = frame.reader.offset(false)?;
                frame.reader.jump(offset)?;
                self.pop_handler()?;
            }
            0x5d => return Ok(self.end_finally()?),
            0x42..=0x44 => {
                let offset = frame.reader.offset(true)?;
                if op == 0x42 || truth(program, &self.heap, frame.pop(slots)?) == (op == 0x43) {
                    frame.reader.jump(offset)?;
                }
            }
            0x45 | 0x46 => {
                let offset = frame.reader.offset(false)?;
                if truth(program, &self.heap, frame.top(slots)?) == (op == 0x45) {
                    frame.reader.jump(offset)?;
                } else {
                    frame.pop(slots)?;
                }
            }
            0x30 | 0x31 => {
                let count = frame.reader.uint()?;
                if op == 0x31 && count > usize::from(u16::MAX) {
                    return Err(Error::Invalid("starred unpack count").into());
                }
                self.unpack(count, op == 0x31)?;
            }
            0x20 | 0x21 | 0x32 | 0x33 => self.make_function(op)?,
            0x34..=0x37 => return Ok(Action::Call(op)),
            0x63 => return Ok(Action::Exit(Exit::Return(frame.pop(slots)?))),
            0x64 => return Ok(Action::Raise(self.active_exception()?)),
            0x65 | 0x66 => {
                if op == 0x66 {
                    // Like MicroPython, do not attach a chained exception.
                    frame.pop(slots)?;
                }
                let value = frame.pop(slots)?;
                return Ok(Action::Raise(raise_object(&self.heap, value)?));
            }
            0x67 => return Ok(Action::Yield(frame.top(slots)?)),
            0x68 => return Ok(Action::Delegate),
            0xd0..=0xd3 => {
                let operand = frame.pop(slots)?;
                let value = match op {
                    0xd0 => Value::int(operand.number()?)?,
                    0xd1 => Value::int(-operand.number()?)?,
                    0xd2 => Value::int(!operand.number()?)?,
                    _ => Value::boolean(!truth(program, &self.heap, operand)),
                };
                frame.push(slots, value)?;
            }
            0xd7..=0xf9 => {
                let rhs = frame.pop(slots)?;
                let lhs = frame.pop(slots)?;
                let result = match op - 0xd7 {
                    6 if self.heap.dict_len(rhs).is_some() => {
                        Value::boolean(self.heap.dict_get(rhs, program, lhs)?.is_some())
                    }
                    7 => Value::boolean(lhs == rhs),
                    8 => Value::boolean(exception_matches(program, &self.heap, lhs, rhs)?),
                    binary_op @ (2 | 5) if lhs.tag() == Value::TEXT || rhs.tag() == Value::TEXT => {
                        Value::boolean((program.text(lhs) == program.text(rhs)) == (binary_op == 2))
                    }
                    binary_op => binary(binary_op, lhs, rhs)?,
                };
                frame.push(slots, result)?;
            }
            _ => return Err(Error::Opcode(op).into()),
        }
        Ok(Action::Next)
    }

    fn uncaught(&self, value: Value) -> Error {
        if let Some(fault) = value.fault() {
            return fault.into();
        }
        if let Some(kind) = value.empty_exception() {
            return Error::Runtime(kind.name());
        }
        if let Some((kind, args)) = self.heap.exception(value) {
            let mut message = Diagnostic(String::new());
            let _ = print_args(&self.program, &mut message, args);
            return Error::Uncaught(kind.name(), message.0);
        }
        Error::Invalid("expected exception instance")
    }
}

struct VmRoots<'a, 'code> {
    slots: &'a [Value],
    modules: &'a [Loaded<'code>],
    handlers: &'a [Handler],
}

fn roots<'a, 'code>(
    slots: &'a [Value],
    modules: &'a [Loaded<'code>],
    handlers: &'a [Handler],
) -> VmRoots<'a, 'code> {
    VmRoots {
        slots,
        modules,
        handlers,
    }
}

impl Roots for VmRoots<'_, '_> {
    fn trace(&self, marker: &mut Marker<'_, '_>) {
        for &value in self.slots {
            marker.mark(value);
        }
        for module in self.modules {
            for &value in module.globals.values() {
                marker.mark(value);
            }
        }
        for handler in self.handlers {
            marker.mark(handler.exception());
        }
    }
}

struct CallRoots<'a, 'code> {
    caller: VmRoots<'a, 'code>,
    callee: &'a [Value],
    receiver: Value,
}

impl Roots for CallRoots<'_, '_> {
    fn trace(&self, marker: &mut Marker<'_, '_>) {
        self.caller.trace(marker);
        for &value in self.callee {
            marker.mark(value);
        }
        marker.mark(self.receiver);
    }
}

fn raise_object(heap: &Heap<'_>, value: Value) -> Result<Value, Fault> {
    if let Some(kind) = value.exception_class() {
        Ok(kind.instance())
    } else if exception_kind(heap, value).is_some() {
        Ok(value)
    } else {
        Err(Fault::InvalidRaise)
    }
}

fn exception_kind(heap: &Heap<'_>, value: Value) -> Option<Kind> {
    value
        .empty_exception()
        .or_else(|| value.fault().map(Fault::kind))
        .or_else(|| heap.exception(value).map(|(kind, _)| kind))
}

fn tuple_items<'a>(
    program: &'a Program<'_>,
    heap: &'a Heap<'_>,
    value: Value,
) -> Option<&'a [Value]> {
    program.tuple(value).or_else(|| heap.tuple_items(value))
}

fn exception_matches(
    program: &Program<'_>,
    heap: &Heap<'_>,
    value: Value,
    class: Value,
) -> Result<bool, Fault> {
    let kind = exception_kind(heap, value).ok_or(Fault::InvalidMatch)?;
    if let Some(class) = class.exception_class() {
        return Ok(kind.matches(class));
    }
    let classes = tuple_items(program, heap, class).ok_or(Fault::InvalidMatch)?;
    for class in classes {
        if kind.matches(class.exception_class().ok_or(Fault::InvalidMatch)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

struct Diagnostic(String);

impl fmt::Write for Diagnostic {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

fn at<T>(values: &[T], index: usize) -> Result<&T> {
    values.get(index).ok_or(Error::Invalid("table index"))
}

fn sequence<'a>(program: &'a Program<'_>, heap: &'a Heap<'_>, value: Value) -> Option<&'a [Value]> {
    program.tuple(value).or_else(|| heap.sequence_items(value))
}

fn truth(program: &Program<'_>, heap: &Heap<'_>, value: Value) -> bool {
    if let Some(range) = heap.as_range(value) {
        !range.is_empty()
    } else if let Some(len) = heap.dict_len(value) {
        len != 0
    } else if let Some(items) = sequence(program, heap, value) {
        !items.is_empty()
    } else if let Some(text) = program.text(value) {
        !text.is_empty()
    } else if let Ok(n) = value.number() {
        n != 0
    } else {
        value != Value::NONE
    }
}

fn print(
    module: &Program<'_>,
    heap: &Heap<'_>,
    output: &mut dyn fmt::Write,
    args: impl Iterator<Item = Result<Value>>,
) -> Result<()> {
    for (i, arg) in args.enumerate() {
        let arg = arg?;
        if i != 0 {
            output.write_str(" ").map_err(|_| Error::Output)?;
        }
        if let Some(fault) = arg.fault() {
            output
                .write_str(fault.message())
                .map_err(|_| Error::Output)?;
        } else if let Some((_, args)) = heap.exception(arg) {
            print_args(module, output, args)?;
        } else if arg.empty_exception().is_none() {
            print_scalar(module, output, arg, false)?;
        }
    }
    output.write_str("\n").map_err(|_| Error::Output)
}

fn print_args(module: &Program<'_>, output: &mut dyn fmt::Write, args: &[Value]) -> Result<()> {
    if let [one] = args {
        return print_scalar(module, output, *one, false);
    }
    output.write_str("(").map_err(|_| Error::Output)?;
    for (index, value) in args.iter().enumerate() {
        if index != 0 {
            output.write_str(", ").map_err(|_| Error::Output)?;
        }
        print_scalar(module, output, *value, true)?;
    }
    output.write_str(")").map_err(|_| Error::Output)
}

fn print_scalar(
    module: &Program<'_>,
    output: &mut dyn fmt::Write,
    value: Value,
    repr: bool,
) -> Result<()> {
    if value.0 & 1 != 0 {
        return format::decimal(output, value.small_int()).map_err(|_| Error::Output);
    }
    let text = match value {
        Value::NONE => "None",
        Value::FALSE => "False",
        Value::TRUE => "True",
        _ => {
            let text = module
                .text(value)
                .ok_or(Error::Unsupported("printing this value"))?;
            if repr {
                return quote(output, text).map_err(|_| Error::Output);
            }
            text
        }
    };
    output.write_str(text).map_err(|_| Error::Output)
}

fn quote(out: &mut dyn fmt::Write, text: &str) -> fmt::Result {
    let (quote, delimiter, escaped) =
        if text.bytes().any(|b| b == b'\'') && !text.bytes().any(|b| b == b'"') {
            (b'"', "\"", "\\\"")
        } else {
            (b'\'', "'", "\\'")
        };
    out.write_str(delimiter)?;
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        let escape = match byte {
            b'\\' => Some("\\\\"),
            b'\n' => Some("\\n"),
            b'\r' => Some("\\r"),
            b'\t' => Some("\\t"),
            b if b == quote => Some(escaped),
            b if b.is_ascii_control() => None,
            _ => continue,
        };
        // Escapes are ASCII, so each split is a UTF-8 character boundary.
        if start < index {
            out.write_str(&text[start..index])?;
        }
        if let Some(escape) = escape {
            out.write_str(escape)?;
        } else {
            out.write_str("\\x")?;
            format::hex_byte(out, byte)?;
        }
        start = index + 1;
    }
    if start < text.len() {
        out.write_str(&text[start..])?;
    }
    out.write_str(delimiter)
}

#[test]
fn quoted_text_preserves_utf8_next_to_hex_escapes() {
    let mut quoted = String::new();
    quote(&mut quoted, "é\x1b").unwrap();
    assert_eq!(quoted, "'é\\x1b'");
}

fn binary(op: u8, lhs: Value, rhs: Value) -> StepResult<Value> {
    // Operator order is part of bytecode v6 (py/runtime0.h).
    let (a, b) = (lhs.number()?, rhs.number()?);
    let n = match op {
        0 => return Ok(Value::boolean(a < b)),
        1 => return Ok(Value::boolean(a > b)),
        2 => return Ok(Value::boolean(a == b)),
        3 => return Ok(Value::boolean(a <= b)),
        4 => return Ok(Value::boolean(a >= b)),
        5 => return Ok(Value::boolean(a != b)),
        9 | 22 => Some(a | b),
        10 | 23 => Some(a ^ b),
        11 | 24 => Some(a & b),
        14 | 27 => a.checked_add(b),
        15 | 28 => a.checked_sub(b),
        16 | 29 => a.checked_mul(b),
        18 | 20 | 31 | 33 => {
            if b == 0 {
                return Err(Fault::DivisionByZero.into());
            }
            let rem = a % b;
            let adjust = rem != 0 && (rem < 0) != (b < 0);
            if op == 18 || op == 31 {
                Some(a / b - isize::from(adjust))
            } else {
                Some(if adjust { rem + b } else { rem })
            }
        }
        _ => return Err(Error::Unsupported("binary operator").into()),
    };
    Ok(Value::int(n.ok_or(Error::Unsupported(
        "integer exceeds small-int range",
    ))?)?)
}
