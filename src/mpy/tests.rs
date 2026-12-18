use super::{Error, Program};

// Bytecode v6: one static qstr, one tuple with a text constant, a module
// returning None, and one child function also returning None.
const SEED: &[u8] = &[
    b'M', 6, 0, 31, 1, 1, 3, 10, 1, 5, 1, b'x', 0, 44, 0, 2, 0, 0x51, 0x63, 1, 40, 0, 2, 0, 0x51,
    0x63,
];

#[test]
fn rejected_images_leave_previously_loaded_code_and_constants_intact() {
    let mut program = Program::default();
    let (first, name) = program.load(SEED, 0, "original").unwrap();
    for end in 0..SEED.len() {
        assert!(matches!(
            program.load(&SEED[..end], 1, "partial"),
            Err(Error::Invalid(_))
        ));
    }
    let (second, _) = program.load(SEED, 1, "next").unwrap();
    assert_eq!(second.entry, first.entry + 2);
    assert_eq!(program.text(name), Some("original"));
    let items = program.tuple(first.constants[0]).unwrap();
    assert_eq!(program.text(items[0]), Some("x"));
    assert_eq!(program.child(first.entry, 0), Ok(first.entry + 1));
    assert_eq!(program.child(second.entry, 0), Ok(second.entry + 1));
    assert!(program.child(first.entry, 1).is_err());
}

#[test]
fn impossible_table_counts_and_invalid_prelude_are_rejected() {
    let mut program = Program::default();
    let impossible_counts = [b'M', 6, 0, 31, 0x81, 0x00, 0x00];
    assert!(matches!(
        program.load(&impossible_counts, 0, "bad"),
        Err(Error::Invalid("truncated constant tables"))
    ));
    let mut invalid_prelude = SEED.to_vec();
    invalid_prelude[16] = 1; // Function name index, with only a single qstr.
    assert!(matches!(
        program.load(&invalid_prelude, 0, "bad"),
        Err(Error::Invalid("prelude qstr index"))
    ));
}

#[test]
fn static_qstr_ids_preserve_the_bytecode_boundaries() {
    for (tag, expected) in [
        (&[0x01][..], Err(Error::Invalid("static qstr index"))), // ID 0
        (&[0x03][..], Ok("")),                                   // ID 1
        (&[0x05][..], Ok("__dir__")),                            // ID 2
        (&[0x07][..], Ok("\n")),                                 // ID 3
        (&[0x82, 0x4b][..], Ok("zip")),                          // ID 165
        (&[0x82, 0x4d][..], Err(Error::Invalid("static qstr index"))), // ID 166
    ] {
        let mut bytecode = SEED.to_vec();
        drop(bytecode.splice(6..7, tag.iter().copied()));
        let mut program = Program::default();
        let got = program
            .load(&bytecode, 0, "qstr")
            .and_then(|(image, _)| image.qstr(0))
            .map(|value| program.text(value).unwrap());
        assert_eq!(got, expected, "tag {tag:x?}");
    }
}

#[test]
fn unsupported_opcode_is_reported_with_two_hex_digits() {
    use alloc::string::{String, ToString};

    let mut bytecode = SEED.to_vec();
    bytecode[17] = 0x0e; // Replace the module's first opcode.
    let error = crate::run(&bytecode, &mut String::new()).unwrap_err();
    assert_eq!(error.to_string(), "unsupported opcode 0x0e");
}

#[test]
fn seeded_decoder_mutations_do_not_panic() {
    let mut mutant = SEED.to_vec();
    for (offset, &original) in SEED.iter().enumerate() {
        for replacement in 0..=u8::MAX {
            mutant[offset] = replacement;
            // The decoder must terminate for all mutations. Do not execute
            // arbitrary opcode streams: jumps can encode arbitrary loops.
            let _ = Program::default().load(&mutant, 0, "mutation");
        }
        mutant[offset] = original;
    }
}
