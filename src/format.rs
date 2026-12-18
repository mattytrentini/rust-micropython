use core::{fmt, str};

pub(crate) fn decimal(out: &mut dyn fmt::Write, value: isize) -> fmt::Result {
    // The largest magnitude, plus room for its sign. No heap buffer is needed.
    let mut bytes = [0; isize::MIN.unsigned_abs().ilog10() as usize + 2];
    let mut start = bytes.len();
    let mut magnitude = value.unsigned_abs();
    loop {
        start -= 1;
        bytes[start] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if value < 0 {
        start -= 1;
        bytes[start] = b'-';
    }
    out.write_str(str::from_utf8(&bytes[start..]).map_err(|_| fmt::Error)?)
}

pub(crate) fn hex_byte(out: &mut dyn fmt::Write, value: u8) -> fmt::Result {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let bytes = [
        DIGITS[usize::from(value >> 4)],
        DIGITS[usize::from(value & 0x0f)],
    ];
    out.write_str(str::from_utf8(&bytes).map_err(|_| fmt::Error)?)
}
