#[path = "capacity.rs"]
mod capacity;
mod dict;
mod objects;

use core::{mem, ops::Range};

use crate::{
    exception::{Fault, Kind, StepResult},
    range::IntRange,
    Error, Result, Value,
};

const OBJECT_BYTES: usize = match capacity::capacity_bytes(option_env!("MPY_OBJECT_BYTES")) {
    Some(bytes) => bytes,
    None => panic!("MPY_OBJECT_BYTES must be a decimal multiple of 256 from 256 to 4096"),
};
const _: () = assert!(OBJECT_BYTES.is_multiple_of(mem::size_of::<Value>()));
const WORD_LIMIT: usize = OBJECT_BYTES / mem::size_of::<Value>();

// Each block has one header followed by its object payload (or free space).
// The low bits of the header hold the block's span and flags. During marking,
// the high bits link pending blocks by their 1-based offsets; no worklist
// allocation or recursion is needed, even for cyclic object graphs.
const LINK_SHIFT: u32 = usize::BITS / 2 + 1;
const SPAN_SHIFT: usize = 6;
const SPAN_MASK: usize = ((1 << LINK_SHIFT) - 1) & !((1 << SPAN_SHIFT) - 1);
const FREE: usize = 1;
const MARK: usize = 2;
const RANGE: usize = 4;
const EXCEPTION: usize = 8;
const TUPLE: usize = 12;
const FUNCTION: usize = 16;
const CELL: usize = 44;
const GENERATOR: usize = 48;
const ITERATOR: usize = 52;
// Generator prefix: code, PC/state, stack depth, saved word count.
pub(crate) const GENERATOR_PC: usize = 1;
pub(crate) const GENERATOR_SAVED_WORDS: usize = 3;
pub(crate) const GENERATOR_PREFIX: usize = 4;
const KIND_MASK: usize = ((1 << SPAN_SHIFT) - 1) & !(FREE | MARK);
const _: () = assert!(WORD_LIMIT <= SPAN_MASK >> SPAN_SHIFT);
const _: () = assert!(WORD_LIMIT <= usize::MAX >> LINK_SHIFT);

/// Reusable backing storage for the VM's garbage-collected Python objects (4 KiB by default).
pub struct ObjectArena {
    words: [Value; WORD_LIMIT],
}

impl ObjectArena {
    pub const BYTES: usize = mem::size_of::<Self>();

    pub const fn new() -> Self {
        Self {
            words: [Value::UNBOUND; WORD_LIMIT],
        }
    }
}

impl Default for ObjectArena {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) enum Fill {
    List,
    Tuple,
    Exception(Kind),
}

pub(crate) struct Heap<'a> {
    words: &'a mut [Value; WORD_LIMIT],
    used: usize,
}

// Allocation sites lend their roots. The collector visits them only when
// the arena cannot satisfy a request, through one shared allocation path.
pub(crate) trait Roots {
    fn trace(&self, marker: &mut Marker<'_, '_>);
}

pub(crate) struct Marker<'h, 'a> {
    heap: &'h mut Heap<'a>,
    pending: usize,
}

impl Marker<'_, '_> {
    pub(crate) fn mark(&mut self, value: Value) {
        self.heap.mark(value, &mut self.pending);
    }
}

impl<'a> Heap<'a> {
    pub(crate) fn new(arena: &'a mut ObjectArena) -> Self {
        Self {
            words: &mut arena.words,
            used: 0,
        }
    }

    pub fn list(&mut self, items: &[Value], roots: &dyn Roots) -> Result<Value, Fault> {
        self.allocate(items, 0, None, roots)
    }

    pub fn new_range(&mut self, range: IntRange, roots: &dyn Roots) -> Result<Value, Fault> {
        self.allocate(&range.0, RANGE, None, roots)
    }

    pub fn tuple(&mut self, items: &[Value], roots: &dyn Roots) -> Result<Value, Fault> {
        if items.is_empty() {
            Ok(Value::EMPTY_TUPLE)
        } else {
            self.allocate(items, TUPLE, None, roots)
        }
    }

    pub fn new_function(
        &mut self,
        code: usize,
        args: &[Value],
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        if args.is_empty() {
            return Ok(Value::indexed(Value::FUNCTION, code));
        }
        self.allocate(
            args,
            FUNCTION,
            Some(Value::indexed(Value::FUNCTION, code)),
            roots,
        )
    }

    pub fn function(&self, value: Value) -> Option<usize> {
        if value.tag() == Value::FUNCTION {
            Some(value.index())
        } else {
            Some(self.payload(value, FUNCTION)?[0].index())
        }
    }

    // A heap function stores its code, present default bundles, then captured cells.
    pub fn function_args(&self, value: Value) -> &[Value] {
        self.payload(value, FUNCTION)
            .map_or(&[], |items| &items[1..])
    }

    pub fn new_cell(&mut self, value: Value, roots: &dyn Roots) -> Result<Value, Fault> {
        let start = self.reserve(0, CELL, Some(value), roots)?;
        Ok(Value::heap_ref(start))
    }

    pub fn cell(&mut self, value: Value) -> Result<&mut Value> {
        let slot = self
            .payload_slots(value, CELL)
            .ok_or(Error::Invalid("closure cell"))?
            .start;
        Ok(&mut self.words[slot])
    }

    pub fn new_generator(
        &mut self,
        code: Value,
        slots: &[Value],
        handlers: usize,
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        let live_end = GENERATOR_PREFIX + slots.len();
        let start = self.reserve(live_end + handlers, GENERATOR, None, roots)?;
        let state = &mut self.words[start + 1..start + 1 + live_end];
        let zero = Value::from_small_int(0);
        state[..GENERATOR_PREFIX].copy_from_slice(&[
            code,
            zero,
            zero,
            Value::from_small_int(slots.len() as isize),
        ]);
        state[GENERATOR_PREFIX..].copy_from_slice(slots);
        Ok(Value::heap_ref(start))
    }

    pub fn is_generator(&self, value: Value) -> bool {
        self.generator(value).is_some()
    }

    pub fn generator(&self, value: Value) -> Option<&[Value]> {
        self.payload(value, GENERATOR)
    }

    pub fn generator_mut(&mut self, value: Value) -> &mut [Value] {
        let range = self.payload_slots(value, GENERATOR).unwrap();
        &mut self.words[range]
    }

    pub fn finish_generator(&mut self, value: Value, done: Value) {
        let start = value.heap_index().unwrap();
        let end = start + Self::span(self.words[start].0);
        // Keep only the code and state marker. A live reference to an
        // exhausted generator must not pin its old frame reservation.
        const KEEP: usize = 3;
        let tail = start + KEEP;
        self.words[start] = Value((KEEP << SPAN_SHIFT) | GENERATOR);
        self.words[start + 2] = done;
        if end == self.used {
            self.used = tail;
        } else {
            self.words[tail] = Value(((end - tail) << SPAN_SHIFT) | FREE);
        }
    }

    pub fn new_iterator(&mut self, state: &[Value; 4], roots: &dyn Roots) -> Result<Value, Fault> {
        self.allocate(state, ITERATOR, None, roots)
    }

    pub fn iterator(&self, value: Value) -> Option<&[Value; 4]> {
        self.payload(value, ITERATOR)
            .map(|state| state.try_into().unwrap())
    }

    pub fn save_iterator(&mut self, value: Value, state: [Value; 4]) {
        let range = self.payload_slots(value, ITERATOR).unwrap();
        self.words[range].copy_from_slice(&state);
    }

    pub fn new_exception(
        &mut self,
        kind: Kind,
        args: &[Value],
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        if args.is_empty() {
            Ok(kind.instance())
        } else {
            self.allocate(args, EXCEPTION, Some(kind.class()), roots)
        }
    }

    fn allocate(
        &mut self,
        items: &[Value],
        kind: usize,
        prefix: Option<Value>,
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        let start = self.reserve(items.len(), kind, prefix, roots)?;
        let first = start + 1 + usize::from(prefix.is_some());
        self.words[first..first + items.len()].copy_from_slice(items);
        Ok(Value::heap_ref(start))
    }

    // The result becomes visible to the VM only after the last item is set.
    // Sources stay rooted across reserve; the filling callback cannot allocate.
    pub(crate) fn generate(
        &mut self,
        count: usize,
        fill: Fill,
        roots: &dyn Roots,
        mut next: impl FnMut(&Self) -> Result<Value>,
    ) -> StepResult<Value> {
        let (kind, prefix) = match fill {
            Fill::List => (0, None),
            Fill::Tuple if count == 0 => return Ok(Value::EMPTY_TUPLE),
            Fill::Tuple => (TUPLE, None),
            Fill::Exception(kind) if count == 0 => return Ok(kind.instance()),
            Fill::Exception(kind) => (EXCEPTION, Some(kind.class())),
        };
        let start = self.reserve(count, kind, prefix, roots)?;
        let first = start + 1 + usize::from(prefix.is_some());
        for slot in first..first + count {
            self.words[slot] = next(self)?;
        }
        Ok(Value::heap_ref(start))
    }

    // Avoid inlining the same allocation and GC retry logic into each opcode.
    #[inline(never)]
    fn reserve(
        &mut self,
        count: usize,
        kind: usize,
        prefix: Option<Value>,
        roots: &dyn Roots,
    ) -> Result<usize, Fault> {
        let overhead = 1 + usize::from(prefix.is_some());
        if count > WORD_LIMIT - overhead {
            return Err(Fault::HeapExhausted);
        }
        let span = overhead + count;
        let start = if let Some(start) = self.find_space(span) {
            start
        } else {
            self.collect(roots);
            self.find_space(span).ok_or(Fault::HeapExhausted)?
        };
        let end = start + span;
        if start == self.used {
            self.used = end;
        } else {
            let tail = Self::span(self.words[start].0) - span;
            if tail != 0 {
                self.words[end] = Value((tail << SPAN_SHIFT) | FREE);
            }
        }
        self.words[start] = Value((span << SPAN_SHIFT) | kind);
        if let Some(value) = prefix {
            self.words[start + 1] = value;
        }
        Ok(start)
    }

    pub fn len(&self, value: Value) -> Option<usize> {
        if let Some(range) = self.as_range(value) {
            Some(range.len())
        } else {
            self.dict_len(value)
                .or_else(|| self.sequence_items(value).map(|items| items.len()))
        }
    }

    pub fn as_range(&self, value: Value) -> Option<IntRange> {
        let start = value.heap_index()?;
        let header = self.words[start].0;
        if header & KIND_MASK == RANGE {
            Some(IntRange(
                self.words[start + 1..start + 4].try_into().unwrap(),
            ))
        } else {
            None
        }
    }

    pub fn sequence_items(&self, value: Value) -> Option<&[Value]> {
        self.payload(value, 0).or_else(|| self.tuple_items(value))
    }

    pub fn tuple_items(&self, value: Value) -> Option<&[Value]> {
        self.payload(value, TUPLE)
    }

    pub fn exception(&self, value: Value) -> Option<(Kind, &[Value])> {
        let (class, args) = self.payload(value, EXCEPTION)?.split_first()?;
        Some((class.exception_class()?, args))
    }

    fn payload(&self, value: Value, kind: usize) -> Option<&[Value]> {
        Some(&self.words[self.payload_slots(value, kind)?])
    }

    pub fn get(&self, value: Value, index: Value) -> Result<Value, Fault> {
        if let Some(range) = self.as_range(value) {
            let index = index.number().map_err(|_| Fault::RangeIndexType)?;
            let offset = Self::index_offset(index, range.len()).ok_or(Fault::RangeIndex)?;
            Ok(range.at(offset))
        } else if let Some(items) = self.tuple_items(value) {
            let offset =
                Self::index_offset(index.number()?, items.len()).ok_or(Fault::TupleIndex)?;
            Ok(items[offset])
        } else {
            Ok(self.words[self.item_slot(value, index)?])
        }
    }

    pub fn set(&mut self, list: Value, index: Value, value: Value) -> Result<(), Fault> {
        let slot = self.item_slot(list, index)?;
        self.words[slot] = value;
        Ok(())
    }

    fn payload_slots(&self, value: Value, kind: usize) -> Option<Range<usize>> {
        let start = value.heap_index()?;
        let header = self.words[start].0;
        if header & KIND_MASK == kind {
            Some(start + 1..start + Self::span(header))
        } else {
            None
        }
    }

    fn item_slot(&self, list: Value, index: Value) -> Result<usize, Fault> {
        let items = self.payload_slots(list, 0).ok_or(Fault::ExpectedList)?;
        let index = index.number().map_err(|_| Fault::ListIndexType)?;
        Self::index_offset(index, items.len())
            .map(|offset| items.start + offset)
            .ok_or(Fault::ListIndex)
    }

    pub fn index_offset(index: isize, len: usize) -> Option<usize> {
        let offset = if index < 0 {
            len.checked_add_signed(index)?
        } else {
            index as usize
        };
        (offset < len).then_some(offset)
    }

    fn span(header: usize) -> usize {
        (header & SPAN_MASK) >> SPAN_SHIFT
    }

    fn find_space(&self, span: usize) -> Option<usize> {
        if span <= self.words.len() - self.used {
            return Some(self.used);
        }
        let mut start = 0;
        while start < self.used {
            let header = self.words[start].0;
            let block = Self::span(header);
            if header & FREE != 0 && block >= span {
                return Some(start);
            }
            start += block;
        }
        None
    }

    fn mark(&mut self, value: Value, pending: &mut usize) {
        if let Some(start) = value.heap_index() {
            let header = &mut self.words[start].0;
            if *header & MARK == 0 {
                *header |= MARK | (*pending << LINK_SHIFT);
                *pending = start + 1;
            }
        }
    }

    // Keep tracing and sweeping off the fast allocation path's stack frame.
    #[inline(never)]
    fn collect(&mut self, roots: &dyn Roots) {
        let mut marker = Marker {
            heap: self,
            pending: 0,
        };
        roots.trace(&mut marker);
        let mut pending = marker.pending;
        while let Some(start) = pending.checked_sub(1) {
            let header = self.words[start].0;
            pending = header >> LINK_SHIFT;
            let payload = start + 1;
            let references = match header & KIND_MASK {
                RANGE => continue,
                GENERATOR => {
                    // A negative PC means running or finished. Only active
                    // stack slots are roots while running, and unused saved
                    // capacity is never traced.
                    if self.words[payload + GENERATOR_PC].small_int() < 0 {
                        continue;
                    }
                    let first = payload + GENERATOR_PREFIX;
                    first..first + self.words[payload + GENERATOR_SAVED_WORDS].small_int() as usize
                }
                _ => payload..start + Self::span(header),
            };
            for index in references {
                self.mark(self.words[index], &mut pending);
            }
        }

        // Live blocks stay in place. Join each run of dead/free blocks and
        // return any trailing run to the bump allocator.
        let mut end_live = 0;
        let mut start = 0;
        while start < self.used {
            let header = self.words[start].0;
            let end = start + Self::span(header);
            if header & MARK != 0 {
                if end_live != start {
                    self.words[end_live] = Value(((start - end_live) << SPAN_SHIFT) | FREE);
                }
                self.words[start] = Value(header & (SPAN_MASK | KIND_MASK));
                end_live = end;
            }
            start = end;
        }
        self.used = end_live;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    impl<const N: usize> Roots for [Value; N] {
        fn trace(&self, marker: &mut Marker<'_, '_>) {
            for &value in self {
                marker.mark(value);
            }
        }
    }

    #[test]
    fn joins_adjacent_dead_blocks_between_live_lists() {
        let mut arena = ObjectArena::new();
        let mut heap = Heap::new(&mut arena);
        let span = WORD_LIMIT / 4;
        let chunk = vec![Value::TRUE; span - 1];
        let first = heap.list(&chunk, &[]).unwrap();
        let second = heap.list(&chunk, &[first]).unwrap();
        let third = heap.list(&chunk, &[first, second]).unwrap();
        let last = heap.list(&chunk, &[first, second, third]).unwrap();
        let large = vec![Value::FALSE; 2 * span - 1];
        let joined = heap.list(&large, &[first, last]).unwrap();
        let zero = Value::int(0).unwrap();
        assert!(heap.get(first, zero).unwrap() == Value::TRUE);
        assert!(heap.get(last, zero).unwrap() == Value::TRUE);
        assert!(heap.get(joined, zero).unwrap() == Value::FALSE);
        assert_eq!(heap.len(joined), Some(large.len()));
    }
}
