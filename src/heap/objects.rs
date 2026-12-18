use super::{Heap, Roots};
use crate::{exception::Fault, mpy::Program, Value};

pub(super) const CLASS: usize = 20;
pub(super) const INSTANCE: usize = 24;
pub(super) const BOUND_METHOD: usize = 28;
pub(super) const ATTRIBUTE: usize = 32;

impl Heap<'_> {
    pub(crate) fn new_class(
        &mut self,
        name: Value,
        base: Value,
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        self.allocate(&[Value::UNBOUND, base, name], CLASS, None, roots)
    }

    pub(crate) fn new_instance(&mut self, class: Value, roots: &dyn Roots) -> Result<Value, Fault> {
        self.allocate(&[Value::UNBOUND, class], INSTANCE, None, roots)
    }

    pub(crate) fn new_bound_method(
        &mut self,
        function: Value,
        receiver: Value,
        roots: &dyn Roots,
    ) -> Result<Value, Fault> {
        self.allocate(&[function, receiver], BOUND_METHOD, None, roots)
    }

    pub(crate) fn bound_method(&self, value: Value) -> Option<(Value, Value)> {
        let items = self.payload(value, BOUND_METHOD)?;
        Some((items[0], items[1]))
    }

    pub(crate) fn instance_class(&self, value: Value) -> Option<Value> {
        Some(self.payload(value, INSTANCE)?[1])
    }

    pub(crate) fn class_name(&self, value: Value) -> Option<Value> {
        Some(self.payload(value, CLASS)?[2])
    }

    pub(crate) fn class_attr(
        &self,
        mut class: Value,
        program: &Program<'_>,
        name: &str,
    ) -> Option<Value> {
        while let Some(items) = self.payload(class, CLASS) {
            if let Some(value) = self.own_attr(class, program, name) {
                return Some(value);
            }
            class = items[1];
        }
        None
    }

    // Attribute nodes are ordinary traced blocks. Replace in place, and unlink
    // on deletion so neither dead objects nor deleted values stay rooted.
    pub(crate) fn own_attr(
        &self,
        object: Value,
        program: &Program<'_>,
        name: &str,
    ) -> Option<Value> {
        let link = self.attr_head(object)?;
        let (_, node) = self.find_attr(link, program, name)?;
        Some(self.words[node + 3])
    }

    pub(crate) fn set_attr(
        &mut self,
        object: Value,
        program: &Program<'_>,
        key: Value,
        value: Value,
        roots: &dyn Roots,
    ) -> Result<(), Fault> {
        let head = self.attr_head(object).ok_or(Fault::Attribute)?;
        let name = program.text(key).unwrap();
        if let Some((link, node)) = self.find_attr(head, program, name) {
            if value == Value::UNBOUND {
                self.words[link] = self.words[node + 1];
            } else {
                self.words[node + 3] = value;
            }
        } else if value == Value::UNBOUND {
            return Err(Fault::Attribute);
        } else {
            self.words[head] =
                self.allocate(&[self.words[head], key, value], ATTRIBUTE, None, roots)?;
        }
        Ok(())
    }

    fn attr_head(&self, object: Value) -> Option<usize> {
        let start = object.heap_index()?;
        match self.words[start].0 & super::KIND_MASK {
            CLASS => Some(start + 1),
            INSTANCE if self.words[start + 2] != Value::OBJECT => Some(start + 1),
            _ => None,
        }
    }

    // The link identifies the predecessor's next slot (or the object's head),
    // not just the node, so deletion does not have to walk the chain again.
    fn find_attr(
        &self,
        mut link: usize,
        program: &Program<'_>,
        name: &str,
    ) -> Option<(usize, usize)> {
        while let Some(node) = self.words[link].heap_index() {
            if program.text(self.words[node + 2]) == Some(name) {
                return Some((link, node));
            }
            link = node + 1;
        }
        None
    }
}
