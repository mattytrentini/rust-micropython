use crate::{
    exception::{Fault, StepResult},
    Error, Value,
};

use super::{call::CallSite, iterable, roots, Entry, Vm};

impl Vm<'_, '_> {
    pub(super) fn build_class(&mut self, site: CallSite) -> StepResult<()> {
        if site.keywords != 0 || site.positional > 3 || site.starred != 0 {
            return Err(Error::Unsupported("multiple bases or class keywords").into());
        }
        if site.positional < 2 {
            return Err(Fault::Arity.into());
        }
        let [body, name] = self.slots[site.args_start..site.args_start + 2]
            .try_into()
            .unwrap();
        if self.program.text(name).is_none() {
            return Err(Fault::ClassName.into());
        }
        let base = if site.positional == 3 {
            self.slots[site.args_start + 2]
        } else {
            Value::OBJECT
        };
        if !self.is_class(base) {
            return Err(Fault::ClassBase.into());
        }
        let code = self.heap.function(body).ok_or(Fault::NotCallable)?;
        if self.program.codes[code].default_bundles() != 0 {
            return Err(Error::Invalid("class body function").into());
        }
        let class = self.heap.new_class(
            name,
            base,
            &roots(&self.slots, &self.modules, &self.handlers),
        )?;
        self.enter(
            code,
            Entry::Class {
                start: site.start,
                class,
                function: body,
            },
        )
    }

    pub(super) fn is_class(&self, value: Value) -> bool {
        value == Value::OBJECT || self.heap.class_name(value).is_some()
    }

    // An initializer's frame keeps the instance alive independently of self.
    pub(super) fn construct(&mut self, class: Value, site: CallSite) -> StepResult<()> {
        if self
            .heap
            .class_attr(class, &self.program, "__new__")
            .is_some()
        {
            return Err(Error::Unsupported("custom __new__").into());
        }
        let initializer = self.heap.class_attr(class, &self.program, "__init__");
        if initializer.is_none() {
            let args = &self.slots[site.args_start..site.args_start + site.positional];
            let count = iterable::positional_len(&self.program, &self.heap, args, site.starred)?;
            if class == Value::OBJECT && (count != 0 || site.keywords != 0) {
                return Err(Fault::Arity.into());
            }
        }
        let instance = self
            .heap
            .new_instance(class, &roots(&self.slots, &self.modules, &self.handlers))?;
        if let Some(init) = initializer {
            let code = self.heap.function(init).ok_or(Fault::NotCallable)?;
            self.enter(
                code,
                Entry::Call {
                    site,
                    receiver: instance,
                    function: init,
                    init: true,
                },
            )
        } else {
            self.finish_call(site.start, instance)?;
            Ok(())
        }
    }

    pub(super) fn attribute(&mut self, name: Value, method: bool) -> StepResult<()> {
        let frame = self.frames.last_mut().unwrap();
        let object = frame.top(&self.slots)?;
        let name = self.program.text(name).unwrap();
        let (mut value, receiver) = if let Some(index) = object.module_index() {
            (
                *self.modules[index]
                    .globals
                    .get(name)
                    .ok_or(Fault::ModuleAttribute)?,
                Value::UNBOUND,
            )
        } else if self.heap.is_generator(object) {
            let function = match name {
                "send" => Value::SEND,
                "throw" => Value::THROW,
                "close" => Value::CLOSE,
                _ => return Err(Fault::Attribute.into()),
            };
            (function, object)
        } else if name == "value"
            && super::exception_kind(&self.heap, object)
                == Some(crate::exception::Kind::StopIteration)
        {
            let value = self
                .heap
                .exception(object)
                .and_then(|(_, args)| args.first().copied());
            (value.unwrap_or(Value::NONE), Value::UNBOUND)
        } else if let Some(class) = self.heap.instance_class(object) {
            if name == "__class__" {
                (class, Value::UNBOUND)
            } else if let Some(value) = self.heap.own_attr(object, &self.program, name) {
                (value, Value::UNBOUND)
            } else {
                let value = self
                    .heap
                    .class_attr(class, &self.program, name)
                    .ok_or(Fault::Attribute)?;
                let receiver = if self.heap.function(value).is_some() {
                    object
                } else {
                    Value::UNBOUND
                };
                (value, receiver)
            }
        } else {
            let value = if name == "__name__" {
                self.heap.class_name(object)
            } else {
                self.heap.class_attr(object, &self.program, name)
            };
            (value.ok_or(Fault::Attribute)?, Value::UNBOUND)
        };
        // CALL_METHOD consumes a function/receiver pair, avoiding the heap
        // wrapper only needed when a bound method becomes a first-class value.
        if !method && receiver != Value::UNBOUND {
            value = self.heap.new_bound_method(
                value,
                receiver,
                &roots(&self.slots, &self.modules, &self.handlers),
            )?;
        }
        self.slots[frame.sp - 1] = value;
        if method {
            frame.push(&mut self.slots, receiver)?;
        }
        Ok(())
    }
}
