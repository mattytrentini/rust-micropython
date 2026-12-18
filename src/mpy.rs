use alloc::vec::Vec;
use core::{num::IntErrorKind, ops::Range, str};

use crate::{qstr::static_qstr, Error, Result, Value};

const VERSION: u8 = 6;
const GENERATOR: usize = 0x01;
const VAR_KEYWORDS: usize = 0x02;
const VAR_POSITIONAL: usize = 0x04;
const KEYWORD_DEFAULTS: usize = 0x08;
const CELL_COUNT_SHIFT: u32 = 4;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Program<'a> {
    strings: Vec<&'a str>,
    tuples: Vec<Value>,
    children: Vec<usize>,
    pub codes: Vec<Code<'a>>,
}

pub(crate) struct Image {
    qstrs: Range<usize>,
    pub constants: Vec<Value>,
    pub entry: usize,
}

impl Image {
    pub fn qstr(&self, index: usize) -> Result<Value> {
        if index >= self.qstrs.len() {
            return Err(Error::Invalid("qstr index"));
        }
        Ok(Value::indexed(Value::TEXT, self.qstrs.start + index))
    }
}

pub(crate) struct Code<'a> {
    body: &'a [u8],
    ops_start: usize,
    pub module: usize,
    pub slots: u16,
    pub positional: u16,
    pub defaults: u16,
    pub handlers: u16,
    pub keyword_only: u16,
    // The low nibble holds scope flags; the remaining bits hold the cell
    // count. This fits in the existing Code record without growing its table.
    flags_and_cells: u16,
    children: Range<usize>,
}

impl<'a> Program<'a> {
    fn add_text(&mut self, text: &'a str) -> Result<Value> {
        let value = Value::indexed(Value::TEXT, self.strings.len());
        push(&mut self.strings, text)?;
        Ok(value)
    }

    pub fn text(&self, value: Value) -> Option<&'a str> {
        if value.tag() == Value::TEXT {
            Some(self.strings[value.index()])
        } else {
            None
        }
    }

    pub fn tuple(&self, value: Value) -> Option<&[Value]> {
        if value == Value::EMPTY_TUPLE {
            return Some(&[]);
        }
        let start = value.constant_tuple_index()?;
        Some(&self.tuples[start + 1..start + 1 + self.tuples[start].0])
    }

    pub(crate) fn child(&self, code: usize, index: usize) -> Result<usize> {
        self.children[self.codes[code].children.clone()]
            .get(index)
            .copied()
            .ok_or(Error::Invalid("child code index"))
    }

    pub fn load(&mut self, data: &'a [u8], module: usize, name: &'a str) -> Result<(Image, Value)> {
        let previous = (
            self.strings.len(),
            self.tuples.len(),
            self.codes.len(),
            self.children.len(),
        );
        let result = self
            .load_image(data, module)
            .and_then(|image| Ok((image, self.add_text(name)?)));
        if result.is_err() {
            self.strings.truncate(previous.0);
            self.tuples.truncate(previous.1);
            self.codes.truncate(previous.2);
            self.children.truncate(previous.3);
        }
        result
    }

    fn load_image(&mut self, data: &'a [u8], module: usize) -> Result<Image> {
        let mut r = Reader::new(data);
        let header = r.take(4)?;
        if header[0] != b'M' || header[1] != VERSION {
            return Err(Error::Invalid("expected .mpy bytecode version 6"));
        }
        if header[2] >> 2 != 0 {
            return Err(Error::Unsupported("native .mpy"));
        }
        if u32::from(header[3]) > Value::INT_BITS {
            return Err(Error::Unsupported(".mpy requires wider small integers"));
        }

        let qstr_start = self.strings.len();
        let qstr_count = r.uint()?;
        let obj_count = r.uint()?;
        // Both tables need at least one input byte per entry. Reject impossible
        // counts before using them as allocation sizes.
        let remaining = data.len() - r.pos;
        if qstr_count > remaining || obj_count > remaining - qstr_count {
            return Err(Error::Invalid("truncated constant tables"));
        }
        self.strings
            .try_reserve(qstr_count)
            .map_err(|_| Error::OutOfMemory)?;
        for _ in 0..qstr_count {
            let tag = r.uint()?;
            let text = if tag & 1 == 0 {
                r.text(tag >> 1, true)?
            } else {
                static_qstr(tag >> 1).ok_or(Error::Invalid("static qstr index"))?
            };
            self.strings.push(text);
        }
        let qstrs = qstr_start..self.strings.len();
        let mut constants = Vec::new();
        constants
            .try_reserve_exact(obj_count)
            .map_err(|_| Error::OutOfMemory)?;
        for _ in 0..obj_count {
            constants.push(self.load_constant(&mut r, 0)?);
        }

        // Raw-code records are serialized in preorder. Don't recurse on the host stack.
        let entry = self.codes.len();
        let mut pending: Vec<Range<usize>> = Vec::new();
        loop {
            let kind_len = r.uint()?;
            if kind_len & 3 != 0 {
                return Err(Error::Unsupported("native code record"));
            }
            let mut code = Code::decode(r.take(kind_len >> 3)?, module, qstrs.len())?;
            let idx = self.codes.len();
            if let Some(siblings) = pending.last_mut() {
                let slot = siblings
                    .next()
                    .ok_or(Error::Invalid("unexpected child code record"))?;
                self.children[slot] = idx;
            }
            let children = if kind_len & 4 != 0 { r.uint()? } else { 0 };
            if children > data.len() - r.pos {
                return Err(Error::Invalid("truncated child code records"));
            }
            if children != 0 {
                let start = self.children.len();
                self.children
                    .try_reserve(children)
                    .map_err(|_| Error::OutOfMemory)?;
                let end = start + children;
                self.children.resize(end, 0);
                code.children = start..end;
                push(&mut pending, code.children.clone())?;
            }
            push(&mut self.codes, code)?;
            while pending.last().is_some_and(Range::is_empty) {
                pending.pop();
            }
            if pending.is_empty() {
                break;
            }
        }
        if r.pos != data.len() {
            return Err(Error::Invalid("trailing .mpy data"));
        }
        Ok(Image {
            qstrs,
            constants,
            entry,
        })
    }

    fn load_constant(&mut self, reader: &mut Reader<'a>, depth: usize) -> Result<Value> {
        Ok(match reader.byte()? {
            1 => Value::NONE,
            2 => Value::FALSE,
            3 => Value::TRUE,
            5 => {
                let len = reader.uint()?;
                self.add_text(reader.text(len, true)?)?
            }
            7 => {
                let len = reader.uint()?;
                let number =
                    reader.text(len, false)?.parse::<isize>().map_err(|error| {
                        match error.kind() {
                            IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => {
                                Error::Unsupported("integer exceeds small-int range")
                            }
                            _ => Error::Invalid("integer constant"),
                        }
                    })?;
                Value::int(number)?
            }
            10 => {
                if depth == 32 {
                    return Err(Error::Invalid("tuple nesting limit"));
                }
                let len = reader.uint()?;
                if len > reader.data.len() - reader.pos {
                    return Err(Error::Invalid("truncated tuple constant"));
                }
                if len == 0 {
                    return Ok(Value::EMPTY_TUPLE);
                }
                let start = self.tuples.len();
                self.tuples
                    .try_reserve(1 + len)
                    .map_err(|_| Error::OutOfMemory)?;
                self.tuples.resize(start + 1 + len, Value::UNBOUND);
                self.tuples[start] = Value(len);
                for index in start + 1..start + 1 + len {
                    let value = self.load_constant(reader, depth + 1)?;
                    self.tuples[index] = value;
                }
                Value::constant_tuple(start)
            }
            _ => return Err(Error::Unsupported("constant type")),
        })
    }
}

fn push<T>(vec: &mut Vec<T>, value: T) -> Result<()> {
    vec.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
    vec.push(value);
    Ok(())
}

impl<'a> Code<'a> {
    pub(crate) fn info(&self) -> &'a [u8] {
        &self.body[..self.cells_start()]
    }

    pub(crate) fn cells(&self) -> &'a [u8] {
        &self.body[self.cells_start()..self.ops_start]
    }

    pub(crate) fn has_cells(&self) -> bool {
        self.flags_and_cells >> CELL_COUNT_SHIFT != 0
    }

    fn cells_start(&self) -> usize {
        self.ops_start - usize::from(self.flags_and_cells >> CELL_COUNT_SHIFT)
    }

    pub(crate) fn ops(&self) -> &'a [u8] {
        &self.body[self.ops_start..]
    }

    pub(crate) fn is_generator(&self) -> bool {
        usize::from(self.flags_and_cells) & GENERATOR != 0
    }

    pub(crate) fn captures_positionals(&self) -> bool {
        usize::from(self.flags_and_cells) & VAR_POSITIONAL != 0
    }

    pub(crate) fn captures_keywords(&self) -> bool {
        usize::from(self.flags_and_cells) & VAR_KEYWORDS != 0
    }

    pub(crate) fn has_keyword_defaults(&self) -> bool {
        usize::from(self.flags_and_cells) & KEYWORD_DEFAULTS != 0
    }

    pub(crate) fn default_bundles(&self) -> usize {
        usize::from(self.defaults != 0) + usize::from(self.has_keyword_defaults())
    }

    pub(crate) fn named_params(&self) -> usize {
        usize::from(self.positional) + usize::from(self.keyword_only)
    }

    // Keep prelude parsing scratch out of the image loader's constant path.
    #[inline(never)]
    fn decode(data: &'a [u8], module: usize, qstr_count: usize) -> Result<Self> {
        let mut r = Reader::new(data);
        // Frame signature: xSSSSEAA [xFSSKAED repeated]. See upstream py/bc.h.
        let mut b = r.byte()?;
        let mut slots = usize::from(b >> 3 & 0xf);
        let mut positional = usize::from(b & 3);
        let mut handlers = usize::from(b >> 2 & 1);
        let mut defaults = 0;
        let mut keyword_only = 0;
        let mut flags = 0;
        let mut shift = 2;
        while b & 0x80 != 0 {
            b = r.byte()?;
            let n = (shift - 2) / 2;
            slots |= shifted(usize::from(b & 0x30), shift)?;
            positional |= shifted(usize::from(b & 4), shift - 2)?;
            handlers |= shifted(usize::from(b & 2), n)?;
            defaults |= shifted(usize::from(b & 1), n)?;
            keyword_only |= shifted(usize::from((b >> 3) & 1), n)?;
            flags |= shifted(usize::from((b >> 6) & 1), n)?;
            shift += 2;
        }
        if flags & !(GENERATOR | VAR_KEYWORDS | VAR_POSITIONAL | KEYWORD_DEFAULTS) != 0 {
            return Err(Error::Unsupported("extended function signature"));
        }
        let slots = slots.checked_add(1).ok_or(Error::Invalid("frame size"))?;
        let locals = positional.checked_add(keyword_only).and_then(|n| {
            n.checked_add((flags & (VAR_KEYWORDS | VAR_POSITIONAL)).count_ones() as usize)
        });
        if slots > usize::from(u16::MAX)
            || locals.is_none_or(|n| n >= slots)
            || defaults > positional
            || handlers > usize::from(u16::MAX)
            || (flags & KEYWORD_DEFAULTS != 0 && keyword_only == 0)
        {
            return Err(Error::Invalid("frame size"));
        }

        // Prelude size: xIIIIIIC repeated. Source info starts with the function
        // name and parameter qstrs, which the keyword binder reads on demand.
        let mut info = 0;
        let mut cells = 0;
        let mut n = 0;
        loop {
            let b = r.byte()?;
            info |= shifted(usize::from(b >> 1 & 0x3f), 6 * n)?;
            // The checked source-info shift above also bounds the smaller cell shift.
            cells |= usize::from(b & 1) << n;
            if b & 0x80 == 0 {
                break;
            }
            n += 1;
        }
        let body = &data[r.pos..];
        let mut names = Reader::new(r.take(info)?);
        for _ in 0..=positional + keyword_only {
            if names.uint()? >= qstr_count {
                return Err(Error::Invalid("prelude qstr index"));
            }
        }
        if cells > 256
            || r.take(cells)?
                .iter()
                .any(|&index| usize::from(index) >= slots)
        {
            return Err(Error::Invalid("closure local index"));
        }
        let ops_start = info + cells;
        if ops_start == body.len() {
            return Err(Error::Invalid("empty code record"));
        }
        Ok(Self {
            body,
            ops_start,
            module,
            slots: slots as u16,
            positional: positional as u16,
            defaults: defaults as u16,
            handlers: handlers as u16,
            keyword_only: keyword_only as u16,
            flags_and_cells: ((cells << CELL_COUNT_SHIFT) | flags) as u16,
            children: 0..0,
        })
    }
}

fn shifted(value: usize, shift: u32) -> Result<usize> {
    value
        .checked_shl(shift)
        .filter(|n| n >> shift == value)
        .ok_or(Error::Invalid("prelude integer overflow"))
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let bytes = self
            .data
            .get(self.pos..)
            .and_then(|tail| tail.get(..len))
            .ok_or(Error::Invalid("truncated bytecode"))?;
        self.pos += len;
        Ok(bytes)
    }

    fn text(&mut self, len: usize, terminated: bool) -> Result<&'a str> {
        let text = str::from_utf8(self.take(len)?).map_err(|_| Error::Invalid("invalid UTF-8"))?;
        if terminated && self.byte()? != 0 {
            return Err(Error::Invalid("missing string terminator"));
        }
        Ok(text)
    }

    pub fn uint(&mut self) -> Result<usize> {
        let mut n = 0usize;
        loop {
            let b = self.byte()?;
            n = n
                .checked_mul(128)
                .ok_or(Error::Invalid("unsigned integer overflow"))?
                | usize::from(b & 0x7f);
            if b & 0x80 == 0 {
                return Ok(n);
            }
        }
    }

    pub fn signed(&mut self) -> Result<isize> {
        let mut b = self.byte()?;
        let mut n = isize::from(b & 0x7f);
        if b & 0x40 != 0 {
            n -= 128;
        }
        while b & 0x80 != 0 {
            b = self.byte()?;
            n = n
                .checked_mul(128)
                .ok_or(Error::Invalid("signed integer overflow"))?
                | isize::from(b & 0x7f);
        }
        Ok(n)
    }

    pub fn offset(&mut self, signed: bool) -> Result<isize> {
        let low = self.byte()?;
        if low & 0x80 == 0 {
            Ok(isize::from(low) - if signed { 0x40 } else { 0 })
        } else {
            let high = self.byte()?;
            Ok((isize::from(low & 0x7f) | (isize::from(high) << 7))
                - if signed { 0x4000 } else { 0 })
        }
    }

    pub fn target(&self, offset: isize) -> Result<usize> {
        self.pos
            .checked_add_signed(offset)
            .filter(|&target| target < self.data.len())
            .ok_or(Error::Invalid("jump target"))
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn seek(&mut self, target: usize) {
        self.pos = target;
    }

    pub fn jump(&mut self, offset: isize) -> Result<()> {
        self.seek(self.target(offset)?);
        Ok(())
    }
}
