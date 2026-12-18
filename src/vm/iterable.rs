use crate::{
    exception::{Fault, StepResult},
    heap::{Fill, Heap},
    mpy::Program,
    range::IntRange,
    Error, Result, Value,
};

use super::{roots, sequence, Vm, ITER_SLOTS};

pub(super) type State = [Value; ITER_SLOTS];

pub(super) fn len(program: &Program<'_>, heap: &Heap<'_>, value: Value) -> Option<usize> {
    program
        .tuple(value)
        .map(<[Value]>::len)
        .or_else(|| heap.len(value))
}

pub(super) fn start(program: &Program<'_>, heap: &Heap<'_>, value: Value) -> Result<State, Fault> {
    let zero = Value::from_small_int(0);
    if let Some(IntRange([first, stop, step])) = heap.as_range(value) {
        Ok([Value::RANGE_ITER, first, stop, step])
    } else if heap.dict_len(value).is_some() {
        Ok([value, value, zero, Value::UNBOUND])
    } else if sequence(program, heap, value).is_some() {
        Ok([value, zero, Value::UNBOUND, Value::UNBOUND])
    } else {
        Err(Fault::NotIterable)
    }
}

pub(super) fn next(
    program: &Program<'_>,
    heap: &Heap<'_>,
    state: &mut State,
) -> Result<Option<Value>> {
    let value = state[0];
    let item = if value == Value::RANGE_ITER {
        IntRange(state[1..].try_into().unwrap())
            .advance()
            .map(|(item, next)| {
                state[1] = next;
                item
            })
    } else if heap.dict_len(value).is_some() {
        heap.dict_next(state[1], state[2].small_int() as usize)
            .map(|([key, _], page, offset)| {
                state[1] = page;
                state[2] = Value::from_small_int(offset as isize);
                key
            })
    } else {
        let items = sequence(program, heap, value).ok_or(Error::Invalid("iterator state"))?;
        let index = state[1].small_int() as usize;
        items.get(index).copied().inspect(|_| {
            state[1] = Value::from_small_int((index + 1) as isize);
        })
    };
    Ok(item)
}

pub(super) fn positional_len(
    program: &Program<'_>,
    heap: &Heap<'_>,
    mut args: &[Value],
    mut stars: usize,
) -> Result<usize, Fault> {
    let mut count = 0usize;
    while stars != 0 {
        let (&value, rest) = args.split_first().unwrap(); // The opcode bounds the bitmap.
        let n = if stars & 1 == 0 {
            1
        } else {
            len(program, heap, value).ok_or(Fault::NotIterable)?
        };
        count = count.saturating_add(n);
        stars >>= 1;
        args = rest;
    }
    Ok(count.saturating_add(args.len()))
}

// Caller operands remain rooted. The cursor contains only copied values and
// positions into those operands, so it can be walked while building a result.
pub(super) struct Positional<'a> {
    args: &'a [Value],
    stars: usize,
    receiver: Value,
    active: State,
}

impl<'a> Positional<'a> {
    pub(super) fn new(args: &'a [Value], stars: usize, receiver: Value) -> Self {
        Self {
            args,
            stars,
            receiver,
            active: [Value::UNBOUND; ITER_SLOTS],
        }
    }

    pub(super) fn next(&mut self, program: &Program<'_>, heap: &Heap<'_>) -> Result<Option<Value>> {
        if self.receiver != Value::UNBOUND {
            return Ok(Some(core::mem::replace(&mut self.receiver, Value::UNBOUND)));
        }
        loop {
            if self.active[0] != Value::UNBOUND {
                if let Some(value) = next(program, heap, &mut self.active)? {
                    return Ok(Some(value));
                }
                self.active[0] = Value::UNBOUND;
            }
            let Some((&value, rest)) = self.args.split_first() else {
                return Ok(None);
            };
            self.args = rest;
            let expand = self.stars & 1 != 0;
            self.stars >>= 1;
            if !expand {
                return Ok(Some(value));
            }
            self.active =
                start(program, heap, value).map_err(|_| Error::Invalid("positional iterator"))?;
        }
    }

    pub(super) fn take(&mut self, program: &Program<'_>, heap: &Heap<'_>) -> Result<Value> {
        expected(self.next(program, heap)?)
    }
}

fn expected(value: Option<Value>) -> Result<Value> {
    value.ok_or(Error::Invalid("iterable length changed during unpacking"))
}

impl Vm<'_, '_> {
    pub(super) fn unpack(&mut self, count: usize, starred: bool) -> StepResult<()> {
        let frame = self.frames.last_mut().unwrap();
        let start_at = frame.operands_start(1)?;
        let source = self.slots[start_at];
        let length = len(&self.program, &self.heap, source).ok_or(Fault::NotIterable)?;
        let (left, right) = if starred {
            (count & 0xff, count >> 8)
        } else {
            (count, 0)
        };
        if length < left + right || (!starred && length != left) {
            return Err(Fault::UnpackLength.into());
        }
        let middle = start_at + right;
        let prefix = middle + usize::from(starred);
        let end = prefix
            .checked_add(left)
            .filter(|&end| end <= frame.end)
            .ok_or(Error::Invalid("unpack operand stack overflow"))?;
        if end == start_at {
            frame.discard_from(&mut self.slots, start_at);
            return Ok(());
        }
        let mut state = start(&self.program, &self.heap, source)?;
        // Publish these operand slots before any allocation so an exception
        // clears the partial results. The source stays in the first slot.
        frame.sp = end;
        for slot in self.slots[prefix..end].iter_mut().rev() {
            *slot = expected(next(&self.program, &self.heap, &mut state)?)?;
        }
        if starred {
            let rest = self.heap.generate(
                length - left - right,
                Fill::List,
                &roots(&self.slots, &self.modules, &self.handlers),
                |heap| expected(next(&self.program, heap, &mut state)?),
            )?;
            self.slots[middle] = rest;
            for slot in self.slots[start_at..middle].iter_mut().rev() {
                *slot = expected(next(&self.program, &self.heap, &mut state)?)?;
            }
        }
        Ok(())
    }
}
