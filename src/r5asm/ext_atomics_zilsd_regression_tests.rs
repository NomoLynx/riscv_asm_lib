use super::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
    instruction::Instruction,
    meta::instruction_register_meta::InstructionRegisterMeta,
};

fn try_assemble_elf(body: &str, target_bytes: u8) -> Result<(u32, Vec<u8>), String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    config.get_linker_config_mut().set_xlen(target_bytes * 8);
    let source = format!(".text\n_start:\n{body}\n");
    let mut program = parse_asm(&source, &mut config).map_err(|e| format!("{e:?}"))?;
    program.second_round(&mut config).map_err(|e| format!("{e:?}"))?;
    program.third_round().map_err(|e| format!("{e:?}"))?;
    let elf = program.generate_binary(&mut config).map_err(|e| format!("{e:?}"))?;
    if elf[4] == 2 {
        let ph = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let e_flags = u32::from_le_bytes(elf[48..52].try_into().unwrap());
        let off = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
        Ok((e_flags, elf[off..off + sz].to_vec()))
    } else {
        let ph = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let e_flags = u32::from_le_bytes(elf[36..40].try_into().unwrap());
        let off = u32::from_le_bytes(elf[ph + 4..ph + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[ph + 16..ph + 20].try_into().unwrap()) as usize;
        Ok((e_flags, elf[off..off + sz].to_vec()))
    }
}

fn word_of(body: &str, target_bytes: u8) -> u32 {
    let (flags, text) = try_assemble_elf(body, target_bytes)
        .unwrap_or_else(|e| panic!("failed to assemble `{body}` at target={target_bytes}: {e}"));
    assert_eq!(flags & 1, 0, "unexpected RVC flag for 32-bit `{body}`");
    u32::from_le_bytes(text[0..4].try_into().unwrap())
}

#[test]
fn zacas_and_zabha_encodings_match_spec_across_rv32_and_rv64() {
    let orders: &[(&str, u32)] = &[("", 0b00), (".aq", 0b10), (".rl", 0b01), (".aqrl", 0b11)];
    let zabha_ops: &[(&str, u32)] = &[
        ("amoadd", 0x00),
        ("amoswap", 0x01),
        ("amoxor", 0x04),
        ("amocas", 0x05),
        ("amoor", 0x08),
        ("amoand", 0x0C),
        ("amomin", 0x10),
        ("amomax", 0x14),
        ("amominu", 0x18),
        ("amomaxu", 0x1C),
    ];

    for &target_bytes in &[4u8, 8u8] {
        for &(op, funct5) in zabha_ops {
            for &(sz, funct3) in &[("b", 0u32), ("h", 1u32)] {
                for &(ord, aqrl) in orders {
                    let src = format!("{op}.{sz}{ord} x31, x28, 0(x26)");
                    let expected =
                        (funct5 << 27) | (aqrl << 25) | (28 << 20) | (26 << 15) | (funct3 << 12) | (31 << 7) | 0x2F;
                    assert_eq!(word_of(&src, target_bytes), expected, "`{src}` target={target_bytes}");
                }
            }
        }

        // amocas.w on RV32 & RV64 (any rd/rs2)
        for &(ord, aqrl) in orders {
            let src = format!("amocas.w{ord} x31, x29, (x26)");
            let expected = (0x05 << 27) | (aqrl << 25) | (29 << 20) | (26 << 15) | (2 << 12) | (31 << 7) | 0x2F;
            assert_eq!(word_of(&src, target_bytes), expected, "`{src}` target={target_bytes}");
        }

        // amocas.d on RV32 (even pairs including x0) and RV64 (any rd/rs2)
        let rd = if target_bytes == 4 { 30u32 } else { 31u32 };
        let src = format!("amocas.d.aqrl x{rd}, x0, (x26)");
        let expected = (0x05 << 27) | (0b11 << 25) | (26 << 15) | (3 << 12) | (rd << 7) | 0x2F;
        assert_eq!(word_of(&src, target_bytes), expected, "`{src}` target={target_bytes}");
    }

    // amocas.q on RV64 (even pairs including x0)
    let expected_q = (0x05 << 27) | (0b10 << 25) | (28 << 20) | (26 << 15) | (4 << 12) | (30 << 7) | 0x2F;
    assert_eq!(word_of("amocas.q.aq x30, x28, 0(x26)", 8), expected_q);
    let expected_q_zero = (0x05 << 27) | (28 << 20) | (26 << 15) | (4 << 12) | 0x2F;
    assert_eq!(word_of("amocas.q x0, x28, (x26)", 8), expected_q_zero);
}

#[test]
fn zalasr_encodings_and_metadata_match_spec() {
    for &target_bytes in &[4u8, 8u8] {
        let sizes: &[(&str, u32)] = if target_bytes == 4 {
            &[("b", 0), ("h", 1), ("w", 2)]
        } else {
            &[("b", 0), ("h", 1), ("w", 2), ("d", 3)]
        };
        for &(sz, funct3) in sizes {
            for &(ord, aqrl) in &[("aq", 0b10u32), ("aqrl", 0b11u32)] {
                let load_src = format!("l{sz}.{ord} x28, 0(x26)");
                let expected_load = (0x06 << 27) | (aqrl << 25) | (26 << 15) | (funct3 << 12) | (28 << 7) | 0x2F;
                assert_eq!(word_of(&load_src, target_bytes), expected_load, "`{load_src}`");
            }
            for &(ord, aqrl) in &[("rl", 0b01u32), ("aqrl", 0b11u32)] {
                let store_src = format!("s{sz}.{ord} x28, (x26)");
                let expected_store = (0x07 << 27) | (aqrl << 25) | (28 << 20) | (26 << 15) | (funct3 << 12) | 0x2F;
                assert_eq!(word_of(&store_src, target_bytes), expected_store, "`{store_src}`");
            }
        }
    }

    let mut cfg = CodeGenConfiguration::default();
    let ld_inc = Instruction::from_string("ld.aqrl x28, (x26)", &mut cfg).unwrap();
    assert_eq!(InstructionRegisterMeta::get_inc_extension(&ld_inc[0]), vec!["zalasr"]);
    assert_eq!(InstructionRegisterMeta::get_changed_registers(&ld_inc[0]), vec!["x28"]);

    let sd_inc = Instruction::from_string("sd.rl x28, (x26)", &mut cfg).unwrap();
    assert_eq!(InstructionRegisterMeta::get_inc_extension(&sd_inc[0]), vec!["zalasr"]);
    assert!(InstructionRegisterMeta::get_changed_registers(&sd_inc[0]).is_empty());
}

#[test]
fn rv32_zilsd_and_zclsd_encode_even_pairs_and_propagate_rvc_flag() {
    let (flags_zilsd, text_zilsd) = try_assemble_elf(
        ".option arch, +zilsd\nld x12, 8(x9)\nsd x0, 56(x9)",
        4,
    )
    .expect("RV32 Zilsd should assemble");
    assert_eq!(flags_zilsd & 1, 0);
    let ld_word = u32::from_le_bytes(text_zilsd[0..4].try_into().unwrap());
    let sd_word = u32::from_le_bytes(text_zilsd[4..8].try_into().unwrap());
    assert_eq!(ld_word, (8 << 20) | (9 << 15) | (3 << 12) | (12 << 7) | 0x03);
    assert_eq!(sd_word, ((56 >> 5) << 25) | (9 << 15) | (3 << 12) | ((56 & 31) << 7) | 0x23);

    let (flags_zclsd, text_zclsd) = try_assemble_elf(
        ".option arch, +zclsd\nc.ld x12, 8(x9)\nc.sd x14, 56(x9)\nc.ldsp x12, 56(x2)\nc.sdsp x0, 8(x2)",
        4,
    )
    .expect("RV32 Zclsd should assemble");
    assert_eq!(flags_zclsd & 1, 1);
    assert_eq!(text_zclsd.len(), 8);
    let cld = u16::from_le_bytes(text_zclsd[0..2].try_into().unwrap());
    let csd = u16::from_le_bytes(text_zclsd[2..4].try_into().unwrap());
    let cldsp = u16::from_le_bytes(text_zclsd[4..6].try_into().unwrap());
    let csdsp = u16::from_le_bytes(text_zclsd[6..8].try_into().unwrap());
    assert_eq!(cld, (3 << 13) | (1 << 10) | (1 << 7) | (4 << 2));
    assert_eq!(csd, (7 << 13) | (7 << 10) | (1 << 7) | (6 << 2));
    assert_eq!(cldsp, 0x6002 | (1 << 12) | (12 << 7) | (3 << 5));
    assert_eq!(csdsp, 0xE002 | (1 << 10));
}

#[test]
fn invalid_pair_xlen_ordering_and_zclsd_conflict_forms_are_rejected() {
    for (body, target_bytes) in [
        ("amocas.d x31, x28, (x26)", 4u8),
        ("amocas.d x30, x29, (x26)", 4),
        ("amocas.q x30, x28, (x26)", 4),
        ("amocas.q x31, x28, (x26)", 8),
        ("amocas.q x30, x29, (x26)", 8),
        ("amocas.w x30, x28, 4(x26)", 4),
        ("amocas.w.aq x30, x28, (x26), rl", 4),
        ("amoadd.b x30, x28, 1(x26)", 4),
        ("lr.b x30, (x26)", 4),
        ("sc.h x30, x28, (x26)", 8),
        ("lb.rl x28, (x26)", 4),
        ("sb.aq x28, (x26)", 4),
        ("lbu.aq x28, (x26)", 4),
        ("ld.aq x28, (x26)", 4),
        ("sd.rl x28, (x26)", 4),
        ("lb.aq x28, 4(x26)", 8),
        ("lb.aq x28, (x26), rl", 8),
        ("ld x12, 0(x9)", 4),
        ("sd x12, 0(x9)", 4),
        (".option arch, +zilsd\nld x13, 0(x9)", 4),
        (".option arch, +zilsd\nsd x15, 0(x9)", 4),
        (".option arch, +zclsd\nc.ld x9, 0(x10)", 4),
        (".option arch, +zclsd\nc.sd x15, 0(x10)", 4),
        (".option arch, +zclsd\nc.ldsp x0, 0(x2)", 4),
        (".option arch, +zclsd\nc.ldsp x3, 0(x2)", 4),
        (".option arch, +zclsd\nc.sdsp x5, 0(x2)", 4),
        (".option arch, +zclsd\nc.fld f8, 0(x9)", 4),
        (".option arch, +zclsd\nc.fsdsp f8, 0(x2)", 4),
    ] {
        assert!(
            try_assemble_elf(body, target_bytes).is_err(),
            "`{body}` at target={target_bytes} must be rejected"
        );
    }
}
