pub(crate) struct PackedStrings {
    text: &'static str,
    offsets: &'static [u16],
}

impl PackedStrings {
    pub(crate) const fn new(text: &'static str, offsets: &'static [u16]) -> Self {
        Self { text, offsets }
    }

    pub(crate) fn get(&self, index: usize) -> Option<&'static str> {
        let [start, end, ..] = self.offsets.get(index..)? else {
            return None;
        };
        self.text.get(usize::from(*start)..usize::from(*end))
    }
}

// Keep one ordered list. Only its concatenated text and byte boundaries
// are stored in firmware, not a pointer and length for each entry.
macro_rules! packed_strings {
    ($($text:expr),+ $(,)?) => {{
        const TEXT: &str = concat!($($text),+);
        const OFFSETS: &[u16] = &{
            const PARTS: &[&str] = &[$($text),+];
            assert!(TEXT.len() <= u16::MAX as usize);
            let mut offsets = [0; PARTS.len() + 1];
            let mut i = 0;
            while i < PARTS.len() {
                offsets[i + 1] = offsets[i] + PARTS[i].len() as u16;
                i += 1;
            }
            offsets
        };
        $crate::packed_strings::PackedStrings::new(TEXT, OFFSETS)
    }};
}

pub(crate) use packed_strings;
