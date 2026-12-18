use alloc::{borrow::Cow, string::String, vec::Vec};
use core::mem;

use crate::{
    exception::{Failure, Fault, StepResult},
    mpy::{Image, Program},
    Error, ModuleImage, Result, Value,
};

use super::{Entry, Vm};

#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    Loading,
    Ready,
    Failed,
}

pub(super) struct Loaded<'a> {
    pub(super) image: Image,
    pub(super) globals: Globals<'a>,
    name: &'a str,
    name_value: Value,
    package: bool,
    state: State,
}

impl<'a> Loaded<'a> {
    pub(super) fn load(
        program: &mut Program<'a>,
        bytes: &'a [u8],
        index: usize,
        name: &'a str,
        package: bool,
    ) -> Result<Self> {
        let mut globals = Vec::new();
        globals
            .try_reserve_exact(1)
            .map_err(|_| Error::OutOfMemory)?;
        let (image, name_value) = program.load(bytes, index, name)?;
        globals.push(("__name__", name_value));
        Ok(Self {
            image,
            globals: Globals(globals),
            name,
            name_value,
            package,
            state: State::Ready,
        })
    }
}

// Sorted, fallibly grown globals avoid infallible map node allocations on Cortex-M.
pub(super) struct Globals<'a>(Vec<(&'a str, Value)>);

impl<'a> Globals<'a> {
    fn index(&self, name: &str) -> core::result::Result<usize, usize> {
        self.0.binary_search_by(|(key, _)| key.cmp(&name))
    }

    pub(super) fn get(&self, name: &str) -> Option<&Value> {
        self.index(name).ok().map(|i| &self.0[i].1)
    }

    pub(super) fn insert(&mut self, name: &'a str, value: Value) -> Result<(), Fault> {
        match self.index(name) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => {
                self.0.try_reserve(1).map_err(|_| Fault::HeapExhausted)?;
                // Carry one displaced entry at a time, keeping the sorted
                // suffix in place without linking a general byte-wise move.
                let mut entry = (name, value);
                for slot in &mut self.0[i..] {
                    entry = mem::replace(slot, entry);
                }
                self.0.push(entry);
            }
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, name: &str) -> Option<Value> {
        let index = self.index(name).ok()?;
        let mut entry = self.0.pop()?;
        // Close the gap in the opposite direction from insertion.
        for slot in self.0[index..].iter_mut().rev() {
            entry = mem::replace(slot, entry);
        }
        Some(entry.1)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &Value> {
        self.0.iter().map(|(_, value)| value)
    }
}

impl<'a> Vm<'a, '_> {
    #[inline(never)]
    pub(super) fn step_import(&mut self, op: u8, retry_at: usize) -> StepResult<()> {
        let frame = self.frames.last_mut().unwrap();
        let current = self.program.codes[frame.code].module;
        if op == 0x69 {
            let from = frame
                .pop(&mut self.slots)?
                .module_index()
                .ok_or(Fault::ImportName)?;
            return self.import_star(from, current);
        }
        let image = &self.modules[current].image;
        let name = self
            .program
            .text(image.qstr(frame.reader.uint()?)?)
            .unwrap();
        if op == 0x1b {
            let start = frame.operands_start(2)?;
            let level = self.slots[start].number()?;
            let leaf = self.slots[start + 1] != Value::NONE;
            let path = self.absolute_name(current, name, level)?;
            if let Some(value) = self.import_path(&path, leaf, retry_at)? {
                let frame = self.frames.last_mut().unwrap();
                frame.discard_from(&mut self.slots, start);
                frame.push(&mut self.slots, value)?;
            }
        } else {
            let from = frame
                .top(&self.slots)?
                .module_index()
                .ok_or(Fault::ImportName)?;
            if let Some(value) = self.import_from(from, name, retry_at)? {
                self.frames
                    .last_mut()
                    .unwrap()
                    .push(&mut self.slots, value)?;
            }
        }
        Ok(())
    }

    fn absolute_name(
        &self,
        current: usize,
        name: &'a str,
        level: isize,
    ) -> Result<Cow<'a, str>, Fault> {
        if level == 0 {
            return Ok(Cow::Borrowed(name));
        }
        let module = &self.modules[current];
        let mut parent = module.name;
        let levels = usize::try_from(level).map_err(|_| Fault::RelativeImport)?;
        for _ in usize::from(module.package)..levels {
            parent = split_parent(parent).ok_or(Fault::RelativeImport)?.0;
        }
        if name.is_empty() {
            Ok(Cow::Borrowed(parent))
        } else {
            Ok(Cow::Owned(dotted(parent, name)?))
        }
    }

    // Loading another module pushes an ordinary VM frame. Its successful
    // return retries this opcode; the module then resolves from the cache.
    fn import_path(
        &mut self,
        name: &str,
        leaf: bool,
        retry_at: usize,
    ) -> StepResult<Option<Value>> {
        // Validate the whole name before loading any prefix. ASCII separators
        // are UTF-8 boundaries, so scanning them does not require decoding.
        let mut empty = true;
        for byte in name.bytes() {
            if matches!(byte, b'/' | b'\\') || byte == b'.' && empty {
                return Err(Fault::ModuleNotFound.into());
            }
            empty = byte == b'.';
        }
        if empty {
            return Err(Fault::ModuleNotFound.into());
        }
        let mut parent: Option<usize> = None;
        let mut top = None;
        for end in name
            .bytes()
            .enumerate()
            .filter_map(|(i, byte)| (byte == b'.').then_some(i))
            .chain(core::iter::once(name.len()))
        {
            if let Some(index) = parent {
                if !self.modules[index].package {
                    return Err(Fault::ModuleNotFound.into());
                }
            }
            let prefix = &name[..end];
            match self.request_module(prefix, retry_at)? {
                Some(index) => {
                    top.get_or_insert(index);
                    parent = Some(index);
                }
                None => return Ok(None),
            }
        }
        Ok((if leaf { parent } else { top }).map(Value::module))
    }

    fn request_module(&mut self, name: &str, retry_at: usize) -> StepResult<Option<usize>> {
        let index = if let Some(index) = self.find_module(name) {
            if self.modules[index].state != State::Failed {
                return Ok(Some(index));
            }
            // Retain the decoded image, not the globals from a failed initialisation.
            let module = &mut self.modules[index];
            module.globals.insert("__name__", module.name_value)?;
            index
        } else {
            let source = self.source.ok_or(Fault::ModuleNotFound)?;
            let ModuleImage {
                name: canonical,
                bytecode,
                package,
            } = source
                .load(name)
                .map_err(|_| Fault::ImportRead)?
                .ok_or(Fault::ModuleNotFound)?;
            if canonical != name {
                return Err(Error::Invalid("module source returned a different name").into());
            }
            let index = self.modules.len();
            self.modules
                .try_reserve(1)
                .map_err(|_| Fault::HeapExhausted)?;
            let mut module = Loaded::load(&mut self.program, bytecode, index, canonical, package)
                .map_err(|error| -> Failure {
                match error {
                    Error::Invalid(_) | Error::Unsupported(_) => Fault::ImportVersion.into(),
                    Error::OutOfMemory => Fault::HeapExhausted.into(),
                    other => other.into(),
                }
            })?;
            module.state = State::Failed;
            self.modules.push(module);
            index
        };
        self.enter(self.modules[index].image.entry, Entry::Import(retry_at))?;
        self.modules[index].state = State::Loading;
        Ok(None)
    }

    fn import_from(
        &mut self,
        module: usize,
        name: &'a str,
        retry_at: usize,
    ) -> StepResult<Option<Value>> {
        let package = &self.modules[module];
        if let Some(&value) = package.globals.get(name) {
            return Ok(Some(value));
        }
        if !package.package {
            return Err(Fault::ImportName.into());
        }
        self.import_path(&dotted(package.name, name)?, true, retry_at)
    }

    fn import_star(&mut self, from: usize, to: usize) -> StepResult<()> {
        if from == to {
            return Ok(());
        }
        let (source, dest) = if from < to {
            let (left, right) = self.modules.split_at_mut(to);
            (&left[from].globals, &mut right[0].globals)
        } else {
            let (left, right) = self.modules.split_at_mut(from);
            (&right[0].globals, &mut left[to].globals)
        };
        if let Some(&exports) = source.get("__all__") {
            let items = self
                .program
                .tuple(exports)
                .or_else(|| self.heap.sequence_items(exports))
                .ok_or(Fault::NotIterable)?;
            for &item in items {
                let name = self.program.text(item).ok_or(Fault::ImportName)?;
                let value = *source.get(name).ok_or(Fault::ModuleAttribute)?;
                dest.insert(name, value)?;
            }
        } else {
            for &(name, value) in &source.0 {
                if !name.starts_with('_') {
                    dest.insert(name, value)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish_import(&mut self, index: usize) -> Result<(), Fault> {
        if let Some((parent, local)) = split_parent(self.modules[index].name) {
            if let Some(parent) = self.find_module(parent) {
                self.modules[parent]
                    .globals
                    .insert(local, Value::module(index))?;
            }
        }
        self.modules[index].state = State::Ready;
        Ok(())
    }

    pub(super) fn fail_import(&mut self, index: usize) {
        let module = &mut self.modules[index];
        module.state = State::Failed;
        module.globals.0.clear();
    }

    fn find_module(&self, name: &str) -> Option<usize> {
        self.modules.iter().position(|module| module.name == name)
    }
}

fn split_parent(name: &str) -> Option<(&str, &str)> {
    let dot = name.bytes().rposition(|byte| byte == b'.')?;
    Some((&name[..dot], &name[dot + 1..]))
}

fn dotted(parent: &str, name: &str) -> Result<String, Fault> {
    let mut joined = String::new();
    joined
        .try_reserve_exact(parent.len() + 1 + name.len())
        .map_err(|_| Fault::HeapExhausted)?;
    joined.push_str(parent);
    joined.push('.');
    joined.push_str(name);
    Ok(joined)
}
