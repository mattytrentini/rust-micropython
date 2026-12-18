use super::{Heap, Roots, KIND_MASK};
use crate::{exception::Fault, mpy::Program, Value};

const DICT: usize = 36;
const DICT_PAGE: usize = 40;
const PAGE_PAIRS: usize = 8;
const EMPTY: [Value; 1 + 2 * PAGE_PAIRS] = [Value::UNBOUND; 1 + 2 * PAGE_PAIRS];

// A dict has an inline page sized for small literals, plus fixed-size overflow
// pages. Pages grow without copying the table, and both keys and values remain
// ordinary traced words. Lookup is linear; iteration does not guarantee order.
impl Heap<'_> {
    pub(crate) fn dict(&mut self, entries: usize, roots: &dyn Roots) -> Result<Value, Fault> {
        let dict = self.allocate(
            &EMPTY[..1 + 2 * entries.min(PAGE_PAIRS)],
            DICT,
            Some(Value::UNBOUND),
            roots,
        )?;
        self.words[dict.heap_index().unwrap() + 2] = Value::from_small_int(0);
        Ok(dict)
    }

    pub(crate) fn dict_len(&self, dict: Value) -> Option<usize> {
        let start = dict.heap_index()?;
        (self.words[start].0 & KIND_MASK == DICT)
            .then(|| self.words[start + 2].small_int() as usize)
    }

    pub(crate) fn dict_get(
        &self,
        dict: Value,
        program: &Program<'_>,
        key: Value,
    ) -> Result<Option<Value>, Fault> {
        Ok(self
            .probe(dict, program, key, false)?
            .entry
            .map(|entry| self.words[entry.slot + 1]))
    }

    pub(crate) fn dict_remove(
        &mut self,
        dict: Value,
        program: &Program<'_>,
        key: Value,
    ) -> Result<bool, Fault> {
        let Some(entry) = self.probe(dict, program, key, false)?.entry else {
            return Ok(false);
        };
        self.words[entry.slot..entry.slot + 2].fill(Value::UNBOUND);
        if let Some(previous) = entry.previous {
            let end = entry.page + Self::span(self.words[entry.page].0);
            if self.words[entry.page + 2..end]
                .iter()
                .step_by(2)
                .all(|key| *key == Value::UNBOUND)
            {
                self.words[previous + 1] = self.words[entry.page + 1];
            }
        }
        self.change_dict_len(dict, -1);
        Ok(true)
    }

    pub(crate) fn dict_set(
        &mut self,
        dict: Value,
        program: &Program<'_>,
        key: Value,
        value: Value,
        roots: &dyn Roots,
    ) -> Result<(), Fault> {
        self.dict_put(dict, program, key, value, true, roots)
    }

    pub(crate) fn dict_insert_keyword(
        &mut self,
        dict: Value,
        program: &Program<'_>,
        key: Value,
        value: Value,
        roots: &dyn Roots,
    ) -> Result<(), Fault> {
        self.dict_put(dict, program, key, value, false, roots)
    }

    fn dict_put(
        &mut self,
        dict: Value,
        program: &Program<'_>,
        key: Value,
        value: Value,
        replace: bool,
        roots: &dyn Roots,
    ) -> Result<(), Fault> {
        let Probe { entry, vacant } = self.probe(dict, program, key, true)?;
        if let Some(entry) = entry {
            if !replace {
                return Err(Fault::DuplicateKeyword);
            }
            self.words[entry.slot + 1] = value;
        } else {
            let slot = if let Some(slot) = vacant {
                slot
            } else {
                let head = dict.heap_index().unwrap() + 1;
                let page = self.allocate(
                    &EMPTY[..2 * PAGE_PAIRS],
                    DICT_PAGE,
                    Some(self.words[head]),
                    roots,
                )?;
                self.words[head] = page;
                page.heap_index().unwrap() + 2
            };
            self.words[slot..slot + 2].copy_from_slice(&[key, value]);
            self.change_dict_len(dict, 1);
        }
        Ok(())
    }

    pub(crate) fn dict_next(
        &self,
        mut page: Value,
        mut offset: usize,
    ) -> Option<([Value; 2], Value, usize)> {
        while let Some(start) = page.heap_index() {
            let entries = self.dict_keys(start);
            for pair in self.words[entries].chunks_exact(2).skip(offset / 2) {
                offset += 2;
                if pair[0] != Value::UNBOUND {
                    return Some(([pair[0], pair[1]], page, offset));
                }
            }
            page = self.words[start + 1];
            offset = 0;
        }
        None
    }

    fn change_dict_len(&mut self, dict: Value, delta: isize) {
        let len = &mut self.words[dict.heap_index().unwrap() + 2];
        *len = Value::from_small_int(len.small_int() + delta);
    }

    fn dict_keys(&self, page: usize) -> core::ops::Range<usize> {
        let header = self.words[page].0;
        let entry_start = page + 2 + usize::from(header & KIND_MASK == DICT);
        entry_start..page + Self::span(header)
    }

    fn probe(
        &self,
        mut page: Value,
        program: &Program<'_>,
        key: Value,
        inserting: bool,
    ) -> Result<Probe, Fault> {
        let text = program.text(key);
        let key = numeric_bool(key);
        if text.is_none() && key.0 & 1 == 0 {
            return Err(Fault::DictKeyType);
        }
        let mut previous = None;
        let mut vacant = None;
        while let Some(start) = page.heap_index() {
            for slot in self.dict_keys(start).step_by(2) {
                let stored = self.words[slot];
                if stored == Value::UNBOUND {
                    if inserting && vacant.is_none() {
                        vacant = Some(slot);
                    }
                } else if numeric_bool(stored) == key
                    || text.is_some_and(|name| program.text(stored) == Some(name))
                {
                    return Ok(Probe {
                        entry: Some(Entry {
                            page: start,
                            previous,
                            slot,
                        }),
                        vacant,
                    });
                }
            }
            previous = Some(start);
            page = self.words[start + 1];
        }
        Ok(Probe {
            entry: None,
            vacant,
        })
    }
}

struct Probe {
    entry: Option<Entry>,
    vacant: Option<usize>,
}

struct Entry {
    page: usize,
    previous: Option<usize>,
    slot: usize,
}

fn numeric_bool(key: Value) -> Value {
    match key {
        Value::TRUE => Value::from_small_int(1),
        Value::FALSE => Value::from_small_int(0),
        _ => key,
    }
}
