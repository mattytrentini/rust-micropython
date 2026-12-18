use core::{fmt, ops::Range};

use crate::{
    exception::{Fault, StepResult},
    heap::Fill,
    mpy::Reader,
    range::IntRange,
    Error, Result, Value,
};

use super::{
    iterable::{self, Positional},
    print, roots, tuple_items, CallRoots, Frame, Vm, MAX_FRAMES,
};

#[derive(Clone, Copy)]
pub(super) struct CallSite {
    pub start: usize,
    pub args_start: usize,
    pub positional: usize,
    pub keywords: usize,
    // Bit i expands caller positional operand i. The receiver isn't counted.
    pub starred: usize,
}

pub(super) enum Entry {
    Main,
    Call {
        site: CallSite,
        receiver: Value,
        function: Value,
        init: bool,
    },
    Class {
        start: usize,
        class: Value,
        function: Value,
    },
    Import(usize),
}

#[derive(Clone, Copy)]
pub(super) enum ReturnTo {
    Caller,
    Import(usize),
    Class,
    Init,
    GenNext,
    GenFor(usize),
    GenDelegate,
    GenClose,
}

impl Vm<'_, '_> {
    #[inline(never)]
    pub(super) fn make_function(&mut self, op: u8) -> StepResult<()> {
        let frame = self.frames.last_mut().unwrap();
        let child = self.program.child(frame.code, frame.reader.uint()?)?;
        let captures = if op < 0x32 {
            usize::from(frame.reader.byte()?)
        } else {
            0
        };
        let has_defaults = op & 1 != 0;
        let start = frame.operands_start(captures + 2 * usize::from(has_defaults))?;
        let body = &self.program.codes[child];
        let mut first = start;
        if has_defaults {
            let pos = self.slots[start];
            let kw = self.slots[start + 1];
            let count = usize::from(body.defaults);
            let kw_defaults = body.has_keyword_defaults();
            let valid_pos = if count == 0 {
                pos == Value::UNBOUND
            } else {
                tuple_items(&self.program, &self.heap, pos).map(<[Value]>::len) == Some(count)
            };
            let valid_kw = if kw_defaults {
                self.heap.dict_len(kw).is_some()
            } else {
                kw == Value::UNBOUND
            };
            if !valid_pos || !valid_kw || (count == 0 && !kw_defaults) {
                return Err(Error::Invalid("function default arguments").into());
            }
            // Compact the bundles before the captures, keeping the operands
            // rooted until the function and its environment are allocated.
            if !kw_defaults {
                self.slots[start + 1] = pos;
            }
            first += usize::from(count == 0 || !kw_defaults);
        } else if body.default_bundles() != 0 {
            return Err(Error::Invalid("missing function defaults").into());
        }
        let function = self.heap.new_function(
            child,
            &self.slots[first..frame.sp],
            &roots(&self.slots, &self.modules, &self.handlers),
        )?;
        frame.discard_from(&mut self.slots, start);
        frame.push(&mut self.slots, function)?;
        Ok(())
    }

    pub(super) fn enter(&mut self, code: usize, entry: Entry) -> StepResult<()> {
        let body = &self.program.codes[code];
        let (start, args, receiver, npos, starred, function, return_to, result) = match entry {
            Entry::Call {
                site,
                receiver,
                function,
                init,
            } => (
                Some(site.start),
                site.args_start..self.frames.last().unwrap().sp,
                receiver,
                site.positional,
                site.starred,
                function,
                if init {
                    ReturnTo::Init
                } else {
                    ReturnTo::Caller
                },
                if init { receiver } else { Value::UNBOUND },
            ),
            Entry::Class {
                start,
                class,
                function,
            } => (
                Some(start),
                0..0,
                Value::UNBOUND,
                0,
                0,
                function,
                ReturnTo::Class,
                class,
            ),
            Entry::Main | Entry::Import(_) => (
                None,
                0..0,
                Value::UNBOUND,
                0,
                0,
                Value::UNBOUND,
                if let Entry::Import(retry) = entry {
                    ReturnTo::Import(retry)
                } else {
                    ReturnTo::Caller
                },
                Value::UNBOUND,
            ),
        };
        let has_receiver = receiver != Value::UNBOUND;
        let keywords = args.start + npos..args.end;
        let args = args.start..keywords.start;
        let positional = iterable::positional_len(
            &self.program,
            &self.heap,
            &self.slots[args.clone()],
            starred,
        )?
        .saturating_add(usize::from(has_receiver));
        let defaults_count = body.default_bundles();
        let (defaults, captures) = self
            .heap
            .function_args(function)
            .split_at_checked(defaults_count)
            .ok_or(Error::Invalid("missing function defaults"))?;
        let total_pos = usize::from(body.positional);
        let pos_params = total_pos
            .checked_sub(captures.len())
            .filter(|&count| count >= usize::from(body.defaults))
            .ok_or(Error::Invalid("closure argument count"))?;
        let defaults = [
            defaults.first().copied().unwrap_or(Value::UNBOUND),
            defaults.get(1).copied().unwrap_or(Value::UNBOUND),
        ];
        let frame_slots = usize::from(body.slots);
        let ops = body.ops();
        let varargs = body.captures_positionals();
        let vararg_slot = varargs.then(|| frame_slots - body.named_params() - 1);
        if positional > pos_params && !varargs {
            return Err(Fault::Arity.into());
        }
        if keywords.is_empty() && positional < pos_params - usize::from(body.defaults) {
            return Err(Fault::MissingArgument.into());
        }
        if self.frames.len() == MAX_FRAMES {
            return Err(Fault::Recursion.into());
        }

        self.frames
            .try_reserve(1)
            .map_err(|_| Fault::HeapExhausted)?;
        self.slots
            .try_reserve(frame_slots + usize::from(result != Value::UNBOUND))
            .map_err(|_| Fault::HeapExhausted)?;
        let base = self.slots.len();
        let end = base + frame_slots;
        self.slots.resize(end, Value::UNBOUND);
        // Bytecode allocates the leading positional locals to free variables.
        for (slot, &capture) in self.slots[end - captures.len()..]
            .iter_mut()
            .rev()
            .zip(captures)
        {
            *slot = capture;
        }
        let needs_keywords = !keywords.is_empty()
            || positional < pos_params
            || body.keyword_only != 0
            || body.captures_keywords();
        let binding = (|| {
            let (caller, callee) = self.slots.split_at_mut(base);
            let locals =
                &mut callee[frame_slots - total_pos..frame_slots - (total_pos - pos_params)];
            let args = &caller[args];
            if starred == 0 && vararg_slot.is_none() {
                // The usual call copies directly into fast locals.
                let values = has_receiver
                    .then_some(receiver)
                    .into_iter()
                    .chain(args.iter().copied());
                for (slot, value) in locals.iter_mut().rev().zip(values) {
                    *slot = value;
                }
            } else {
                let mut values = Positional::new(args, starred, receiver);
                for slot in locals.iter_mut().rev().take(positional) {
                    *slot = values.take(&self.program, &self.heap)?;
                }
                if let Some(slot) = vararg_slot {
                    let extra = positional.saturating_sub(pos_params);
                    let tuple = self.heap.generate(
                        extra,
                        Fill::Tuple,
                        &CallRoots {
                            caller: roots(caller, &self.modules, &self.handlers),
                            callee,
                            // In __init__(*args) the receiver may not have a local yet.
                            receiver,
                        },
                        |heap| values.take(&self.program, heap),
                    )?;
                    callee[slot] = tuple;
                }
            }
            if needs_keywords {
                self.bind(code, end, keywords, defaults)?;
            }
            // Class-body and __init__ continuations own a hidden, traced slot
            // just past the bytecode-visible locals and operand stack.
            if result != Value::UNBOUND {
                self.slots.push(result);
            }
            if self.program.codes[code].has_cells() {
                self.init_cells(code, end)?;
            }
            Ok(())
        })();
        if let Err(error) = binding {
            // Keep the caller's stack intact for the exception unwind.
            self.slots.truncate(base);
            return Err(error);
        }
        if self.program.codes[code].is_generator() {
            let value = self.make_generator(code, base);
            self.slots.truncate(base);
            let value = value?;
            if matches!(return_to, ReturnTo::Init) {
                return Err(Fault::InitReturn.into());
            }
            let start = start.ok_or(Error::Invalid("generator entry"))?;
            self.finish_call(start, value)?;
            return Ok(());
        }
        if let Some(start) = start {
            self.frames
                .last_mut()
                .unwrap()
                .discard_from(&mut self.slots, start);
        }
        self.frames.push(Frame {
            code,
            reader: Reader::new(ops),
            handler_base: self.handlers.len(),
            return_to,
            base,
            sp: base,
            end,
        });
        Ok(())
    }

    // Run after binding; captures of parameters start with their bound value.
    #[inline(never)]
    fn init_cells(&mut self, code: usize, end: usize) -> StepResult<()> {
        for &local in self.program.codes[code].cells() {
            let slot = end - 1 - usize::from(local);
            self.slots[slot] = self.heap.new_cell(
                self.slots[slot],
                &roots(&self.slots, &self.modules, &self.handlers),
            )?;
        }
        Ok(())
    }

    fn bind(
        &mut self,
        code: usize,
        end: usize,
        keywords: Range<usize>,
        defaults: [Value; 2],
    ) -> StepResult<()> {
        // Read the arguments directly from the caller. For **d, walk d's
        // pages without flattening them into a temporary argument array.
        for index in keywords.step_by(2) {
            let (key, value) = (self.slots[index], self.slots[index + 1]);
            if key == Value::UNBOUND {
                self.heap.dict_len(value).ok_or(Fault::KeywordMapping)?;
                let (mut page, mut offset) = (value, 0);
                while let Some(([key, value], next_page, next_offset)) =
                    self.heap.dict_next(page, offset)
                {
                    self.bind_keyword(code, end, key, value)?;
                    (page, offset) = (next_page, next_offset);
                }
            } else {
                self.bind_keyword(code, end, key, value)?;
            }
        }

        let body = &self.program.codes[code];
        let pos_params = usize::from(body.positional);
        let positional = &mut self.slots[end - pos_params..end];
        let defaults_count = usize::from(body.defaults);
        let (optional, required) = positional.split_at_mut(defaults_count);
        if required.contains(&Value::UNBOUND) {
            return Err(Fault::MissingArgument.into());
        }
        if defaults_count != 0 {
            let defaults = tuple_items(&self.program, &self.heap, defaults[0])
                .ok_or(Error::Invalid("positional defaults"))?;
            for (slot, &default) in optional.iter_mut().rev().zip(defaults) {
                if *slot == Value::UNBOUND {
                    *slot = default;
                }
            }
        }

        let params = body.named_params();
        let keyword_only = &mut self.slots[end - params..end - pos_params];
        if keyword_only.contains(&Value::UNBOUND) {
            if !body.has_keyword_defaults() {
                return Err(Fault::MissingKeywordOnly.into());
            }
            let map = defaults[usize::from(defaults_count != 0)];
            let image = &self.modules[body.module].image;
            let mut names = Reader::new(body.info());
            for _ in 0..=pos_params {
                names.uint()?;
            }
            for slot in keyword_only.iter_mut().rev() {
                let key = image.qstr(names.uint()?)?;
                if *slot == Value::UNBOUND {
                    *slot = self
                        .heap
                        .dict_get(map, &self.program, key)?
                        .ok_or(Fault::MissingKeywordOnly)?;
                }
            }
        }

        if body.captures_keywords() {
            let extra = end - params - 1 - usize::from(body.captures_positionals());
            if self.slots[extra] == Value::UNBOUND {
                self.slots[extra] = self
                    .heap
                    .dict(0, &roots(&self.slots, &self.modules, &self.handlers))?;
            }
        }
        Ok(())
    }

    fn bind_keyword(
        &mut self,
        code: usize,
        end: usize,
        key: Value,
        value: Value,
    ) -> StepResult<()> {
        let wanted = self.program.text(key).ok_or(Fault::KeywordName)?;
        let body = &self.program.codes[code];
        let image = &self.modules[body.module].image;
        let mut names = Reader::new(body.info());
        names.uint()?; // Skip the function name.
        let params = body.named_params();
        for slot in self.slots[end - params..end].iter_mut().rev() {
            if self.program.text(image.qstr(names.uint()?)?) == Some(wanted) {
                if *slot != Value::UNBOUND {
                    return Err(Fault::DuplicateKeyword.into());
                }
                *slot = value;
                return Ok(());
            }
        }
        if !body.captures_keywords() {
            return Err(Fault::UnknownKeyword.into());
        }

        // The destination map and every source argument stay rooted while
        // adding entries, including when allocating an overflow page.
        let extra = end - params - 1 - usize::from(body.captures_positionals());
        if self.slots[extra] == Value::UNBOUND {
            self.slots[extra] = self
                .heap
                .dict(1, &roots(&self.slots, &self.modules, &self.handlers))?;
        }
        self.heap.dict_insert_keyword(
            self.slots[extra],
            &self.program,
            key,
            value,
            &roots(&self.slots, &self.modules, &self.handlers),
        )?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn step_call(&mut self, op: u8, output: &mut dyn fmt::Write) -> StepResult<()> {
        let frame = self.frames.last_mut().unwrap();
        let n = frame.reader.uint()?;
        if n > usize::from(u16::MAX) {
            return Err(Error::Invalid("call argument count").into());
        }
        let positional = n & 0xff;
        let keywords = n >> 8;
        let method = op & 2 != 0;
        let unpack = op & 1 != 0;
        let prefix = if method { 2 } else { 1 };
        let start =
            frame.operands_start(positional + 2 * keywords + prefix + usize::from(unpack))?;
        let starred = if unpack {
            let value = frame.pop(&mut self.slots)?;
            let bitmap = value.small_int() as usize;
            if value.0 & 1 == 0
                || value.small_int() < 0
                || bitmap.checked_shr(positional as u32).unwrap_or(0) != 0
            {
                return Err(Error::Invalid("starred call bitmap").into());
            }
            bitmap
        } else {
            0
        };
        let receiver = if method {
            self.slots[start + 1]
        } else {
            Value::UNBOUND
        };
        self.call(
            CallSite {
                start,
                args_start: start + prefix,
                positional,
                keywords,
                starred,
            },
            receiver,
            output,
        )
    }

    fn call(
        &mut self,
        site: CallSite,
        receiver: Value,
        output: &mut dyn fmt::Write,
    ) -> StepResult<()> {
        let callable = self.slots[site.start];
        let (callable, receiver) = self
            .heap
            .bound_method(callable)
            .unwrap_or((callable, receiver));
        if let Some(code) = self.heap.function(callable) {
            return self.enter(
                code,
                Entry::Call {
                    site,
                    receiver,
                    function: callable,
                    init: false,
                },
            );
        }
        self.call_non_function(callable, receiver, site, output)
    }

    // Builtin argument expansion and printing do not need to reserve a
    // processor stack frame while entering an ordinary Python function.
    #[inline(never)]
    fn call_non_function(
        &mut self,
        callable: Value,
        receiver: Value,
        site: CallSite,
        output: &mut dyn fmt::Write,
    ) -> StepResult<()> {
        if callable == Value::BUILD_CLASS {
            return self.build_class(site);
        }
        if self.is_class(callable) {
            return self.construct(callable, site);
        }
        let args = &self.slots[site.args_start..site.args_start + site.positional];
        if site.keywords != 0 {
            return Err(Error::Unsupported("keyword arguments for builtins").into());
        }
        let count = iterable::positional_len(&self.program, &self.heap, args, site.starred)?;
        let mut values = Positional::new(args, site.starred, Value::UNBOUND);
        let value = match callable {
            Value::ITER | Value::NEXT | Value::SEND | Value::THROW | Value::CLOSE => {
                let (min, max) = match callable {
                    Value::ITER | Value::SEND => (1, 1),
                    Value::NEXT => (1, 2),
                    Value::THROW => (1, 3),
                    _ => (0, 0),
                };
                if count < min || count > max {
                    return Err(Fault::Arity.into());
                }
                let builtin = matches!(callable, Value::ITER | Value::NEXT);
                let value = if builtin {
                    values.take(&self.program, &self.heap)?
                } else {
                    receiver
                };
                let mut arg = if count > usize::from(builtin) {
                    values.take(&self.program, &self.heap)?
                } else {
                    Value::UNBOUND
                };
                if callable == Value::THROW && count > 1 {
                    let supplied = values.take(&self.program, &self.heap)?;
                    if supplied != Value::NONE {
                        arg = supplied;
                    }
                }
                return self.call_iterator(callable, site.start, value, arg);
            }
            Value::PRINT => {
                let values =
                    core::iter::from_fn(|| values.next(&self.program, &self.heap).transpose());
                print(&self.program, &self.heap, output, values)?;
                Value::NONE
            }
            Value::LEN => {
                if count != 1 {
                    return Err(Fault::LenArity.into());
                }
                let value = values.take(&self.program, &self.heap)?;
                let len = iterable::len(&self.program, &self.heap, value).ok_or(Fault::LenType)?;
                Value::int(len as isize)?
            }
            Value::RANGE => {
                let mut expanded = [Value::UNBOUND; 3];
                let args = if site.starred == 0 {
                    args
                } else {
                    let items = expanded.get_mut(..count).ok_or(Fault::RangeArity)?;
                    for item in items.iter_mut() {
                        *item = values.take(&self.program, &self.heap)?;
                    }
                    items
                };
                self.heap.new_range(
                    IntRange::from_args(args)?,
                    &roots(&self.slots, &self.modules, &self.handlers),
                )?
            }
            _ => {
                let kind = callable.exception_class().ok_or(Fault::NotCallable)?;
                let roots = &roots(&self.slots, &self.modules, &self.handlers);
                if site.starred == 0 {
                    self.heap.new_exception(kind, args, roots)?
                } else {
                    self.heap
                        .generate(count, Fill::Exception(kind), roots, |heap| {
                            values.take(&self.program, heap)
                        })?
                }
            }
        };
        self.finish_call(site.start, value)?;
        Ok(())
    }

    pub(super) fn finish_call(&mut self, start: usize, result: Value) -> Result<()> {
        let frame = self.frames.last_mut().unwrap();
        frame.discard_from(&mut self.slots, start);
        frame.push(&mut self.slots, result)
    }
}
