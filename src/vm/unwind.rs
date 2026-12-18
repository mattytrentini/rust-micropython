use crate::{
    exception::{Fault, Kind, StepResult},
    Error, Result, Value,
};

use super::{exception_kind, Frame, ReturnTo, Vm, ITER_SLOTS};

#[derive(Clone, Copy)]
pub(super) enum Exit {
    Return(Value),
    Jump {
        target: usize,
        depth: u8,
        pop_iter: bool,
    },
}

pub(super) enum Action {
    Next,
    Raise(Value),
    Exit(Exit),
    Import { opcode: u8, retry_at: usize },
    Call(u8),
    Yield(Value),
    Delegate,
    ResumeFor { generator: Value, target: usize },
}

#[derive(Clone, Copy)]
enum Resume {
    Normal,
    Return,
    Jump { depth: u8, pop_iter: bool },
}

// Tagged PC, frame-relative stack depth, flags, and the active exception.
// A generator can move this record between the active stack and traced
// storage without translating offsets or growing the ordinary handler.
pub(super) struct Handler(pub(super) [Value; 4]);

impl Handler {
    pub(super) const WORDS: usize = 4;

    fn new(target: usize, depth: usize, finally: bool) -> Self {
        Self([
            Value::from_small_int(target as isize),
            Value::from_small_int(depth as isize),
            Value::from_small_int(finally as isize),
            Value::UNBOUND,
        ])
    }

    fn target(&self) -> usize {
        self.0[0].small_int() as usize
    }

    fn stack(&self, frame: &Frame<'_>) -> usize {
        frame.base + self.0[1].small_int() as usize
    }

    fn finally(&self) -> bool {
        self.0[2].small_int() & 1 != 0
    }

    pub(super) fn exception(&self) -> Value {
        self.0[3]
    }

    fn resume(&self) -> Resume {
        let flags = self.0[2].small_int();
        match flags & 6 {
            0 => Resume::Normal,
            2 => Resume::Return,
            _ => Resume::Jump {
                depth: (flags >> 4) as u8,
                pop_iter: flags & 8 != 0,
            },
        }
    }

    fn set_resume(&mut self, resume: Resume) {
        let flags = match resume {
            Resume::Normal => 0,
            Resume::Return => 2,
            Resume::Jump { depth, pop_iter } => {
                4 | ((depth as isize) << 4) | ((pop_iter as isize) << 3)
            }
        };
        self.0[2] = Value::from_small_int(flags | self.finally() as isize);
    }
}

impl Frame<'_> {
    fn restore(&mut self, slots: &mut [Value], stack: usize) -> Result<()> {
        if stack > self.sp {
            return Err(Error::Invalid("exception operand stack depth"));
        }
        self.discard_from(slots, stack);
        Ok(())
    }
}

impl Vm<'_, '_> {
    // All frame exits drop the same three stack tails, including a yield.
    #[inline(never)]
    pub(super) fn leave_frame(&mut self) {
        let frame = self.frames.last().unwrap();
        self.slots.truncate(frame.base);
        self.handlers.truncate(frame.handler_base);
        self.frames.pop();
    }

    pub(super) fn push_handler(&mut self, target: usize, finally: bool) -> StepResult<()> {
        let frame = self.frames.last().unwrap();
        if self.handlers.len() - frame.handler_base
            >= usize::from(self.program.codes[frame.code].handlers)
        {
            return Err(Error::Invalid("exception stack overflow").into());
        }
        self.handlers
            .try_reserve(1)
            .map_err(|_| Fault::HeapExhausted)?;
        self.handlers
            .push(Handler::new(target, frame.sp - frame.base, finally));
        Ok(())
    }

    pub(super) fn pop_handler(&mut self) -> Result<Handler> {
        if self.handlers.len() == self.frames.last().unwrap().handler_base {
            return Err(Error::Invalid("exception stack underflow"));
        }
        Ok(self.handlers.pop().unwrap())
    }

    pub(super) fn active_exception(&self) -> Result<Value, Fault> {
        let base = self.frames.last().unwrap().handler_base;
        self.handlers[base..]
            .iter()
            .rev()
            .map(Handler::exception)
            .find(|&exception| exception != Value::UNBOUND)
            .ok_or(Fault::NoActiveException)
    }

    pub(super) fn end_finally(&mut self) -> Result<Action> {
        let handler = self.pop_handler()?;
        let frame = self.frames.last_mut().unwrap();
        let cause = frame.pop(&mut self.slots)?;
        match handler.resume() {
            Resume::Normal if cause == Value::NONE => Ok(Action::Next),
            Resume::Normal => Ok(Action::Raise(cause)),
            Resume::Return => Ok(Action::Exit(Exit::Return(frame.pop(&mut self.slots)?))),
            Resume::Jump { depth, pop_iter } => {
                let target = frame.pop(&mut self.slots)?.small_int() as usize;
                Ok(Action::Exit(Exit::Jump {
                    target,
                    depth,
                    pop_iter,
                }))
            }
        }
    }

    pub(super) fn unwind_exception(&mut self, mut value: Value) -> Result<()> {
        while let Some(frame) = self.frames.last_mut() {
            while self.handlers.len() > frame.handler_base {
                let handler = self.handlers.last_mut().unwrap();
                // The compiler places a handler after its protected region.
                // Its own exceptions must continue at the next outer block.
                if frame.reader.position() > handler.target() {
                    self.handlers.pop();
                    continue;
                }
                frame.restore(&mut self.slots, handler.stack(frame))?;
                frame.push(&mut self.slots, value)?;
                handler.0[3] = value;
                frame.reader.seek(handler.target());
                return Ok(());
            }
            let continuation = frame.return_to;
            let generator = continuation
                .resumes_generator()
                .then(|| self.slots[frame.end]);
            let failed = if let ReturnTo::Import(_) = continuation {
                Some(self.program.codes[frame.code].module)
            } else {
                None
            };
            self.leave_frame();
            if let Some(generator) = generator {
                self.generator_done(generator);
                match exception_kind(&self.heap, value) {
                    Some(Kind::StopIteration) => value = Fault::GeneratorStop.instance(),
                    Some(Kind::GeneratorExit) if matches!(continuation, ReturnTo::GenClose) => {
                        return self.generator_return(continuation, Value::NONE)
                    }
                    _ => (),
                }
            }
            if let Some(index) = failed {
                self.fail_import(index);
            }
        }
        Err(self.uncaught(value))
    }

    // True means that the outermost Python frame returned.
    pub(super) fn unwind_exit(&mut self, mut exit: Exit) -> Result<bool> {
        let frame = self.frames.last_mut().unwrap();
        loop {
            let no_handler = self.handlers.len() == frame.handler_base;
            if let Exit::Jump { depth, .. } = &mut exit {
                if *depth == 0 {
                    break;
                }
                if no_handler {
                    return Err(Error::Invalid("unwind jump exceeds exception depth"));
                }
                *depth -= 1;
            } else if no_handler {
                break;
            }
            let handler = self.handlers.last_mut().unwrap();
            frame.restore(&mut self.slots, handler.stack(frame))?;
            if handler.finally() && frame.reader.position() <= handler.target() {
                // Use the VM's two cleanup operand slots. A pending return
                // stays on the operand stack and therefore remains a GC root.
                let (payload, resume) = match exit {
                    Exit::Return(value) => (value, Resume::Return),
                    Exit::Jump {
                        target,
                        depth,
                        pop_iter,
                    } => (
                        Value::from_small_int(target as isize),
                        Resume::Jump { depth, pop_iter },
                    ),
                };
                handler.set_resume(resume);
                frame.push(&mut self.slots, payload)?;
                frame.push(&mut self.slots, Value::NONE)?;
                frame.reader.seek(handler.target());
                return Ok(false);
            }
            self.handlers.pop();
        }
        match exit {
            Exit::Return(value) => {
                let continuation = frame.return_to;
                let module = self.program.codes[frame.code].module;
                let generator = continuation
                    .resumes_generator()
                    .then(|| self.slots[frame.end]);
                let result = if matches!(continuation, ReturnTo::Class | ReturnTo::Init) {
                    self.slots[frame.end]
                } else {
                    value
                };
                self.leave_frame();
                if let Some(generator) = generator {
                    self.generator_done(generator);
                    self.generator_return(continuation, value)?;
                } else if let ReturnTo::Import(retry) = continuation {
                    match self.finish_import(module) {
                        Ok(()) => self.frames.last_mut().unwrap().reader.seek(retry),
                        Err(fault) => {
                            self.fail_import(module);
                            self.unwind_exception(fault.instance())?;
                        }
                    }
                } else if matches!(continuation, ReturnTo::Init) && value != Value::NONE {
                    self.unwind_exception(Fault::InitReturn.instance())?;
                } else if let Some(caller) = self.frames.last_mut() {
                    caller.push(&mut self.slots, result)?;
                } else {
                    return Ok(true);
                }
            }
            Exit::Jump {
                target, pop_iter, ..
            } => {
                if pop_iter {
                    let start = frame.operands_start(ITER_SLOTS)?;
                    frame.discard_from(&mut self.slots, start);
                }
                frame.reader.seek(target);
            }
        }
        Ok(false)
    }
}
