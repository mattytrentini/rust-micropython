pub(super) const fn capacity_bytes(input: Option<&str>) -> Option<usize> {
    match input {
        None => Some(4096),
        Some(input) => match usize::from_str_radix(input, 10) {
            Ok(bytes) if bytes >= 256 && bytes <= 4096 && bytes.is_multiple_of(256) => Some(bytes),
            _ => None,
        },
    }
}
