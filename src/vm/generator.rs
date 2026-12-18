use crate::{
    exception::{Fault, Kind, StepResult},
    heap::{Heap, GENERATOR_PC, GENERATOR_PREFIX, GENERATOR_SAVED_WORDS},
    mpy::{Program, Reader},
    Error, Result, Value,
};

use super::{
    exception_kind, iterable, roots, CallRoots, Frame, Handler, ReturnTo, Vm, ITER_SLOTS,
    MAX_FRAMES,
};

// The saved PC doubles as the instance state. After a yield it is always
// positive: even delegation must first load its iterator and send operand.
const FRESH: isize = 0;
const RUNNING: isize = -1;
const DONE: isize = -2;

#[derive(Clone, Copy)]
pub(super) enum Input {
    Send(Value),
    Throw(Value),
}

impl ReturnTo {
    pub(super) fn resumes_generator(self) -> bool {
        matches!(
            self,
            Self::GenNext | Self::GenFor(_) | Self::GenDelegate | Self::GenClose
        )
    }
}

fn integer(n: usize) -> Value {
    Value::from_small_int(n as isize)
}

fn index(value: Value) -> usize {
    value.small_int() as usize
}

pub(super) fn iterator_next(
    program: &Program<'_>,
    heap: &mut Heap<'_>,
    value: Value,
) -> StepResult<Option<Value>> {
    let mut state = *heap.iterator(value).ok_or(Fault::NotIterable)?;
    let item = iterable::next(program, heap, &mut state)?;
    heap.save_iterator(value, state);
    Ok(item)
}

impl Vm<'_, '_> {
    #[inline(never)]
    pub(super) fn make_generator(&mut self, code: usize, base: usize) -> Result<Value, Fault> {
        self.heap.new_generator(
            integer(code),
            &self.slots[base..],
            usize::from(self.program.codes[code].handlers) * Handler::WORDS,
            &roots(&self.slots, &self.modules, &self.handlers),
        )
    }

    pub(super) fn get_iter(&mut self, value: Value) -> StepResult<Value> {
        if self.heap.is_generator(value) || self.heap.iterator(value).is_some() {
            return Ok(value);
        }
        let state = iterable::start(&self.program, &self.heap, value)?;
        Ok(self
            .heap
            .new_iterator(&state, &roots(&self.slots, &self.modules, &self.handlers))?)
    }

    #[inline(never)]
    pub(super) fn call_iterator(
        &mut self,
        callable: Value,
        start: usize,
        value: Value,
        arg: Value,
    ) -> StepResult<()> {
        if callable == Value::ITER {
            let iterator = self.get_iter(value)?;
            return Ok(self.finish_call(start, iterator)?);
        }
        if callable == Value::NEXT && !self.heap.is_generator(value) {
            if let Some(item) = iterator_next(&self.program, &mut self.heap, value)? {
                return Ok(self.finish_call(start, item)?);
            }
            if arg != Value::UNBOUND {
                return Ok(self.finish_call(start, arg)?);
            }
            return Ok(self.stop_iteration(Value::NONE)?);
        }
        let input = match callable {
            Value::SEND => Input::Send(arg),
            Value::THROW => Input::Throw(super::raise_object(&self.heap, arg)?),
            Value::CLOSE => Input::Throw(Kind::GeneratorExit.instance()),
            _ => Input::Send(Value::NONE),
        };
        // Leave the completion result in the caller's result slot already.
        // A yield replaces it; UNBOUND means exhaustion raises StopIteration.
        let (continuation, default) = match callable {
            Value::CLOSE => (ReturnTo::GenClose, Value::NONE),
            Value::NEXT => (ReturnTo::GenNext, arg),
            _ => (ReturnTo::GenNext, Value::UNBOUND),
        };
        self.finish_call(start, default)?;
        self.resume_generator(value, input, continuation)
    }

    #[inline(never)]
    pub(super) fn resume_generator(
        &mut self,
        mut generator: Value,
        input: Input,
        mut continuation: ReturnTo,
    ) -> StepResult<()> {
        loop {
            let state = self.heap.generator(generator).ok_or(Fault::NotIterable)?;
            let pc = state[GENERATOR_PC].small_int();
            let send = match input {
                Input::Send(value) => value,
                Input::Throw(_) => Value::NONE,
            };
            match pc {
                DONE => return Ok(self.generator_return(continuation, Value::NONE)?),
                RUNNING => return Err(Fault::GeneratorRunning.into()),
                FRESH if send != Value::NONE => return Err(Fault::GeneratorSend.into()),
                _ => (),
            }
            if self.frames.len() == MAX_FRAMES {
                return Err(Fault::Recursion.into());
            }
            let code = index(state[0]);
            let body = &self.program.codes[code];
            let size = usize::from(body.slots);
            let saved = &state[GENERATOR_PREFIX..][..index(state[GENERATOR_SAVED_WORDS])];
            let (slots, handlers) = saved.split_at(size);
            let depth = handlers.len() / Handler::WORDS;
            let base = self.slots.len();
            let handler_base = self.handlers.len();
            self.frames
                .try_reserve(1)
                .map_err(|_| Fault::HeapExhausted)?;
            self.handlers
                .try_reserve(depth)
                .map_err(|_| Fault::HeapExhausted)?;
            self.slots
                .try_reserve(size + 1)
                .map_err(|_| Fault::HeapExhausted)?;
            self.slots.extend_from_slice(slots);
            self.slots.push(generator);
            for words in handlers.chunks_exact(Handler::WORDS) {
                self.handlers.push(Handler(words.try_into().unwrap()));
            }
            let sp = base + index(state[2]);
            self.heap.generator_mut(generator)[GENERATOR_PC] = Value::from_small_int(RUNNING);
            let mut reader = Reader::new(body.ops());
            reader.seek(pc as usize);
            if pc != FRESH {
                self.slots[sp - 1] = send;
            }
            let frame = Frame {
                code,
                reader,
                handler_base,
                return_to: continuation,
                base,
                sp,
                end: base + size,
            };
            self.frames.push(frame);
            if let Input::Throw(exception) = input {
                if body.ops().get(pc as usize) == Some(&0x68) {
                    self.frames.last_mut().unwrap().reader.seek(pc as usize + 1);
                    if let Some(child) = self.delegate_operand(input)? {
                        generator = child;
                        continuation = ReturnTo::GenDelegate;
                        continue;
                    }
                    return Ok(());
                }
                self.unwind_exception(exception)?;
            }
            return Ok(());
        }
    }

    // The delegator already owns two operands. Leave both slots in place
    // across a child resume; the upper one remembers an injected GeneratorExit.
    pub(super) fn delegate_operand(&mut self, input: Input) -> StepResult<Option<Value>> {
        let frame = self.frames.last_mut().unwrap();
        let start = frame.operands_start(2)?;
        let target = self.slots[start];
        if self.heap.is_generator(target) {
            self.slots[start + 1] = match input {
                Input::Throw(value)
                    if exception_kind(&self.heap, value) == Some(Kind::GeneratorExit) =>
                {
                    value
                }
                _ => Value::UNBOUND,
            };
            return Ok(Some(target));
        }
        self.slots[start + 1] = Value::UNBOUND;
        let value = match input {
            Input::Throw(exception) => {
                let exception =
                    if exception_kind(&self.heap, exception) == Some(Kind::StopIteration) {
                        Fault::GeneratorStop.instance()
                    } else {
                        exception
                    };
                self.unwind_exception(exception)?;
                return Ok(None);
            }
            Input::Send(value) if value != Value::NONE => return Err(Fault::Attribute.into()),
            Input::Send(_) => iterator_next(&self.program, &mut self.heap, target)?,
        };
        if let Some(value) = value {
            let frame = self.frames.last_mut().unwrap();
            frame.reader.seek(frame.reader.position() - 1);
            self.generator_yield(value)?;
        } else {
            self.generator_return(ReturnTo::GenDelegate, Value::NONE)?;
        }
        Ok(None)
    }

    pub(super) fn yield_from(&mut self) -> StepResult<()> {
        let send = self.frames.last().unwrap().top(&self.slots)?;
        let input = Input::Send(send);
        if let Some(target) = self.delegate_operand(input)? {
            self.resume_generator(target, input, ReturnTo::GenDelegate)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn generator_yield(&mut self, value: Value) -> Result<()> {
        loop {
            let frame = self.frames.last().unwrap();
            let continuation = frame.return_to;
            if !continuation.resumes_generator() {
                return Err(Error::Invalid("yield outside generator"));
            }
            let start = frame.operands_start(1)?;
            // The next send replaces the yielded value. Do not save or trace it.
            self.slots[start] = Value::UNBOUND;
            let state = self.heap.generator_mut(self.slots[frame.end]);
            state[GENERATOR_PC] = integer(frame.reader.position());
            state[2] = integer(frame.sp - frame.base);
            let slots = &self.slots[frame.base..frame.end];
            let handlers = &self.handlers[frame.handler_base..];
            state[GENERATOR_SAVED_WORDS] = integer(slots.len() + handlers.len() * Handler::WORDS);
            let (saved_slots, saved_handlers) = state[GENERATOR_PREFIX..].split_at_mut(slots.len());
            saved_slots.copy_from_slice(slots);
            for (words, handler) in saved_handlers
                .chunks_exact_mut(Handler::WORDS)
                .zip(handlers)
            {
                words.copy_from_slice(&handler.0);
            }
            self.leave_frame();
            let caller = self.frames.last_mut().unwrap();
            match continuation {
                ReturnTo::GenDelegate => caller.reader.seek(caller.reader.position() - 1),
                ReturnTo::GenClose => {
                    return self.unwind_exception(Fault::GeneratorIgnoredExit.instance())
                }
                ReturnTo::GenNext => {
                    self.slots[caller.operands_start(1)?] = value;
                    return Ok(());
                }
                _ => return caller.push(&mut self.slots, value),
            }
        }
    }

    pub(super) fn generator_done(&mut self, generator: Value) {
        self.heap
            .finish_generator(generator, Value::from_small_int(DONE));
    }

    pub(super) fn generator_return(&mut self, continuation: ReturnTo, value: Value) -> Result<()> {
        let caller = self.frames.last_mut().unwrap();
        match continuation {
            ReturnTo::GenFor(target) => {
                let start = caller.operands_start(ITER_SLOTS)?;
                caller.discard_from(&mut self.slots, start);
                caller.reader.seek(target);
                Ok(())
            }
            ReturnTo::GenDelegate => {
                let injected = caller.pop(&mut self.slots)?;
                self.slots[caller.operands_start(1)?] = value;
                if injected != Value::UNBOUND {
                    self.unwind_exception(injected)?;
                }
                Ok(())
            }
            ReturnTo::GenNext if caller.top(&self.slots)? == Value::UNBOUND => {
                self.stop_iteration(value)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn stop_iteration(&mut self, value: Value) -> Result<()> {
        let exception = if value == Value::NONE {
            Kind::StopIteration.instance()
        } else {
            self.heap
                .new_exception(
                    Kind::StopIteration,
                    &[value],
                    &CallRoots {
                        caller: roots(&self.slots, &self.modules, &self.handlers),
                        callee: &[],
                        receiver: value,
                    },
                )
                .unwrap_or_else(Fault::instance)
        };
        self.unwind_exception(exception)
    }
}
