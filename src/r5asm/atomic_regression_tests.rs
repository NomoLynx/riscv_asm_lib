use super::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
    instruction::Instruction,
    meta::instruction_register_meta::InstructionRegisterMeta,
};

fn assemble(source: &str, width: u8) -> Vec<u8> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(width / 8);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config)
        .unwrap_or_else(|err| panic!("atomic source `{source}` at RV{width} should parse: {err:?}"));
    program.second_round(&mut config).expect("second pass");
    program.third_round().expect("third pass");
    program.generate_binary(&mut config).expect("atomic ELF should build")
}

fn first_word(bytes: &[u8]) -> u32 {
    let offset = if bytes[4] == 1 {
        let ph = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
        u32::from_le_bytes(bytes[ph + 4..ph + 8].try_into().unwrap()) as usize
    } else {
        let ph = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
        u64::from_le_bytes(bytes[ph + 8..ph + 16].try_into().unwrap()) as usize
    };
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn atomic_word_and_dword_suffix_and_mem_operand_encodings() {
    let ops: &[(&str, u32, bool)] = &[
        ("lr", 0x02, true),
        ("sc", 0x03, false),
        ("amoswap", 0x01, false),
        ("amoadd", 0x00, false),
        ("amoxor", 0x04, false),
        ("amoand", 0x0c, false),
        ("amoor", 0x08, false),
        ("amomin", 0x10, false),
        ("amomax", 0x14, false),
        ("amominu", 0x18, false),
        ("amomaxu", 0x1c, false),
    ];
    let orders: &[(&str, u32)] = &[("", 0b00), (".aq", 0b10), (".rl", 0b01), (".aqrl", 0b11)];

    for &(width, size_suffix, funct3) in &[(32u8, "w", 0b010u32), (64u8, "w", 0b010u32), (64u8, "d", 0b011u32)] {
        for &(op, funct5, is_lr) in ops {
            for &(order_suffix, aqrl) in orders {
                for addr_form in ["(x26)", "0(x26)"] {
                    let mnemonic = format!("{op}.{size_suffix}{order_suffix}");
                    let source = if is_lr {
                        format!("{mnemonic} x31, {addr_form}")
                    } else {
                        format!("{mnemonic} x31, x28, {addr_form}")
                    };
                    let rs2 = if is_lr { 0u32 } else { 28u32 };
                    let expected = (funct5 << 27)
                        | (aqrl << 25)
                        | (rs2 << 20)
                        | (26 << 15)
                        | (funct3 << 12)
                        | (31 << 7)
                        | 0x2f;
                    assert_eq!(
                        first_word(&assemble(&source, width)),
                        expected,
                        "`{source}` at RV{width}"
                    );
                }
            }
        }
    }
}

#[test]
fn atomic_trailing_option_and_bare_register_forms_encode_aq_rl_bits() {
    for &(opt, aqrl) in &[
        ("aq", 0b10u32),
        ("rl", 0b01),
        ("rel", 0b01),
        ("aqrl", 0b11),
        ("aqrel", 0b11),
    ] {
        let lr_word = first_word(&assemble(&format!("lr.d x30, (x26), {opt}"), 64));
        let expected_lr = (0x02 << 27) | (aqrl << 25) | (26 << 15) | (0b011 << 12) | (30 << 7) | 0x2f;
        assert_eq!(lr_word, expected_lr, "lr.d trailing option {opt}");

        let bare_lr = first_word(&assemble(&format!("lr.w x30, x26, {opt}"), 32));
        let expected_bare_lr = (0x02 << 27) | (aqrl << 25) | (26 << 15) | (0b010 << 12) | (30 << 7) | 0x2f;
        assert_eq!(bare_lr, expected_bare_lr, "bare lr.w trailing option {opt}");

        let amo_word = first_word(&assemble(&format!("amoswap.w x31, x28, (x26), {opt}"), 32));
        let expected_amo =
            (0x01 << 27) | (aqrl << 25) | (28 << 20) | (26 << 15) | (0b010 << 12) | (31 << 7) | 0x2f;
        assert_eq!(amo_word, expected_amo, "amoswap.w trailing option {opt}");
    }
}

#[test]
fn atomic_metadata_resolves_for_suffixed_mnemonics() {
    let mut config = CodeGenConfiguration::default();
    for (source, expected_ext) in [
        ("lr.w.aqrl x30, (x26)", "zalrsc"),
        ("sc.d.rl x31, x28, 0(x26)", "zalrsc"),
        ("amoadd.w.aq x29, x28, (x26)", "zaamo"),
        ("amomaxu.d.aqrl x29, x28, (x26)", "zaamo"),
    ] {
        let incs = Instruction::from_string(source, &mut config)
            .unwrap_or_else(|err| panic!("`{source}` should parse: {err:?}"));
        let inc = incs.first().expect("single instruction");
        assert_eq!(
            InstructionRegisterMeta::get_inc_extension(inc),
            vec![expected_ext.to_string()],
            "extension metadata for `{source}`"
        );
        let expected_rd = if source.contains("x30") {
            "x30"
        } else if source.contains("x31") {
            "x31"
        } else {
            "x29"
        };
        assert_eq!(
            InstructionRegisterMeta::get_changed_registers(inc),
            vec![expected_rd.to_string()],
            "changed register metadata for `{source}`"
        );
    }
}

#[test]
fn atomic_invalid_offsets_options_and_xlen_mismatches_are_rejected() {
    for (source, width) in [
        ("lr.w x30, 4(x26)", 32u8),
        ("lr.d x30, -8(x26)", 64),
        ("sc.w x31, x28, 4(x26)", 32),
        ("amoswap.d x31, x28, 8(x26)", 64),
        ("amoswap.w.aq x31, x28, (x26), rl", 32),
        ("lr.w.rl x30, (x26), aq", 32),
        ("amoswap.w x31, x28, (x26), rne", 32),
        ("lr.w.bad x30, (x26)", 32),
        ("lr.d x30, (x26)", 32),
        ("lr.d x30, x26", 32),
        ("lr.d.aq x30, (x26)", 32),
        ("sc.d x31, x28, (x26)", 32),
        ("amoswap.d x31, x28, (x26)", 32),
        ("amoswap.d x31, x26, x28", 32),
        ("amoadd.d.aqrl x31, x28, (x26)", 32),
        ("amominu.d x31, x28, (x26)", 32),
        ("lr.q x30, (x26)", 64),
        ("sc.q x31, x28, (x26)", 64),
        ("amoswap.q x31, x28, (x26)", 64),
    ] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        assert!(
            Instruction::from_string(source, &mut config).is_err(),
            "`{source}` at RV{width} must be rejected"
        );
    }
}
