use crate::{exception::Fault, Result, Value};

// Canonical small-int start, stop and step; shared by heap ranges and inline iterators.
#[derive(Clone, Copy)]
pub(crate) struct IntRange(pub [Value; 3]);

impl IntRange {
    pub fn from_args(args: &[Value]) -> Result<Self, Fault> {
        let [start, stop, step] = match *args {
            [stop] => [Value::from_small_int(0), stop, Value::from_small_int(1)],
            [start, stop] => [start, stop, Value::from_small_int(1)],
            [start, stop, step] => [start, stop, step],
            _ => return Err(Fault::RangeArity),
        };
        let int = |value: Value| value.number().map_err(|_| Fault::RangeArgument);
        let start = int(start)?;
        let stop = int(stop)?;
        let step = int(step)?;
        if step == 0 {
            return Err(Fault::ZeroStep);
        }
        Ok(Self([start, stop, step].map(Value::from_small_int)))
    }

    pub fn is_empty(self) -> bool {
        let [start, stop, step] = self.bounds();
        !Self::before_stop(start, stop, step)
    }

    pub fn len(self) -> usize {
        let [start, stop, step] = self.bounds();
        if Self::before_stop(start, stop, step) {
            // The difference between two tagged small integers fits an isize.
            1 + ((stop - start).unsigned_abs() - 1) / step.unsigned_abs()
        } else {
            0
        }
    }

    // Only called after the caller has checked the index against len().
    pub fn at(self, index: usize) -> Value {
        let [start, _, step] = self.bounds();
        Value::from_small_int(start + index as isize * step)
    }

    pub fn advance(self) -> Option<(Value, Value)> {
        let [current, stop, step] = self.bounds();
        if !Self::before_stop(current, stop, step) {
            return None;
        }
        // An overshoot can leave the small-int range; keep the cursor at the
        // stop instead. The untagged sum of two small ints fits an isize.
        let next = if step > 0 {
            (current + step).min(stop)
        } else {
            (current + step).max(stop)
        };
        Some((self.0[0], Value::from_small_int(next)))
    }

    fn bounds(self) -> [isize; 3] {
        self.0.map(Value::small_int)
    }

    fn before_stop(current: isize, stop: isize, step: isize) -> bool {
        if step > 0 {
            current < stop
        } else {
            current > stop
        }
    }
}
