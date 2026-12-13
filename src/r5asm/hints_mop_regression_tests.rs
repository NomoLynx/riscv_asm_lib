use crate::r5asm::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
    instruction::Instruction,
};

fn encode_bytes(source: &str, target_bytes: u8) -> Result<Vec<u8>, String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    let parsed = Instruction::from_string(source, &mut config).map_err(|e| format!("{e:?}"))?;
    let emitted = super::hints_mop_instructions::emit(&parsed[0], 0).map_err(|e| format!("{e:?}"))?;
    Ok(emitted[0].to_vec())
}

fn assemble_elf(source: &str, target_bytes: u8) -> (u32, Vec<u8>) {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config).unwrap();
    program.second_round(&mut config).unwrap();
    program.third_round().unwrap();
    let elf = program.generate_binary(&mut config).unwrap();
    if target_bytes == 8 {
        let e_flags = u32::from_le_bytes(elf[48..52].try_into().unwrap());
        let ph = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let off = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
        (e_flags, elf[off..off + sz].to_vec())
    } else {
        let e_flags = u32::from_le_bytes(elf[36..40].try_into().unwrap());
        let ph = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(elf[ph + 4..ph + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[ph + 16..ph + 20].try_into().unwrap()) as usize;
        (e_flags, elf[off..off + sz].to_vec())
    }
}

#[test]
fn zicntr_zihintntl_zimop_and_zcmop_encode_exact_spec_bytes() {
    // Zicntr counters (RV32 + RV64)
    assert_eq!(encode_bytes("rdcycle a0", 8).unwrap(), 0xC000_2573u32.to_le_bytes());
    assert_eq!(encode_bytes("rdtime a1", 8).unwrap(), 0xC010_25F3u32.to_le_bytes());
    assert_eq!(encode_bytes("rdinstret a2", 8).unwrap(), 0xC020_2673u32.to_le_bytes());
    assert_eq!(encode_bytes("rdcycleh a0", 4).unwrap(), 0xC800_2573u32.to_le_bytes());
    assert_eq!(encode_bytes("rdtimeh a1", 4).unwrap(), 0xC810_25F3u32.to_le_bytes());
    assert_eq!(encode_bytes("rdinstreth a2", 4).unwrap(), 0xC820_2673u32.to_le_bytes());

    // Zihintntl 32-bit and 16-bit forms
    assert_eq!(encode_bytes("ntl.p1", 8).unwrap(), 0x0020_0033u32.to_le_bytes());
    assert_eq!(encode_bytes("ntl.pall", 8).unwrap(), 0x0030_0033u32.to_le_bytes());
    assert_eq!(encode_bytes("ntl.s1", 8).unwrap(), 0x0040_0033u32.to_le_bytes());
    assert_eq!(encode_bytes("ntl.all", 8).unwrap(), 0x0050_0033u32.to_le_bytes());
    assert_eq!(encode_bytes("c.ntl.p1", 8).unwrap(), 0x900Au16.to_le_bytes());
    assert_eq!(encode_bytes("c.ntl.pall", 8).unwrap(), 0x900Eu16.to_le_bytes());
    assert_eq!(encode_bytes("c.ntl.s1", 8).unwrap(), 0x9012u16.to_le_bytes());
    assert_eq!(encode_bytes("c.ntl.all", 8).unwrap(), 0x9016u16.to_le_bytes());

    // Zimop all 32 mop.r.N and all 8 mop.rr.N forms
    for n in 0u32..32 {
        let imm12 = 0x81C | (((n >> 4) & 1) << 10) | (((n >> 2) & 3) << 6) | (n & 3);
        let expected = (imm12 << 20) | (11 << 15) | (4 << 12) | (10 << 7) | 0x73;
        assert_eq!(encode_bytes(&format!("mop.r.{n} a0, a1"), 8).unwrap(), expected.to_le_bytes());
    }
    assert_eq!(encode_bytes("mop.r.0 a0, a1", 8).unwrap(), 0x81C5_C573u32.to_le_bytes());
    assert_eq!(encode_bytes("mop.r.15 a0, a1", 8).unwrap(), 0x8DF5_C573u32.to_le_bytes());
    assert_eq!(encode_bytes("mop.r.16 a0, a1", 8).unwrap(), 0xC1C5_C573u32.to_le_bytes());
    assert_eq!(encode_bytes("mop.r.31 a0, a1", 8).unwrap(), 0xCDF5_C573u32.to_le_bytes());

    for n in 0u32..8 {
        let funct7 = 0x41 | (((n >> 2) & 1) << 5) | ((n & 3) << 1);
        let expected = (funct7 << 25) | (12 << 20) | (11 << 15) | (4 << 12) | (10 << 7) | 0x73;
        assert_eq!(encode_bytes(&format!("mop.rr.{n} a0, a1, a2"), 8).unwrap(), expected.to_le_bytes());
    }
    assert_eq!(encode_bytes("mop.rr.0 a0, a1, a2", 8).unwrap(), 0x82C5_C573u32.to_le_bytes());
    assert_eq!(encode_bytes("mop.rr.7 a0, a1, a2", 8).unwrap(), 0xCEC5_C573u32.to_le_bytes());

    // Zcmop all 8 odd c.mop.N forms
    for (n, expected) in [
        (1, 0x6081u16),
        (3, 0x6181),
        (5, 0x6281),
        (7, 0x6381),
        (9, 0x6481),
        (11, 0x6581),
        (13, 0x6681),
        (15, 0x6781),
    ] {
        assert_eq!(encode_bytes(&format!("c.mop.{n}"), 8).unwrap(), expected.to_le_bytes());
    }
}

#[test]
fn mixed_width_labels_and_rvc_elf_flags_propagate_only_on_compressed_forms() {
    let (flags32_only, text32) = assemble_elf("rdcycle a0\nntl.p1\nmop.r.0 a0, a1\nmop.rr.7 a0, a1, a2", 8);
    assert_eq!(flags32_only & 1, 0);
    assert_eq!(text32.len(), 16);

    let (flags_rvc, text_rvc) = assemble_elf("c.ntl.p1\nc.mop.15\nj done\ndone:\nrdtimeh a0", 4);
    assert_eq!(flags_rvc & 1, 1);
    assert_eq!(&text_rvc[0..2], &0x900Au16.to_le_bytes());
    assert_eq!(&text_rvc[2..4], &0x6781u16.to_le_bytes());
    assert_eq!(&text_rvc[8..12], &0xC810_2573u32.to_le_bytes());
}

#[test]
fn rejects_rv64_high_counters_even_cmop_out_of_range_mop_and_wrong_register_classes() {
    for (src, width) in [
        ("rdcycleh a0", 8),
        ("rdtimeh a0", 8),
        ("rdinstreth a0", 8),
        ("rdcycle f0", 8),
        ("rdtime v0", 8),
        ("mop.r.32 a0, a1", 8),
        ("mop.r.01 a0, a1", 8),
        ("mop.r.0 f0, a1", 8),
        ("mop.r.0 a0, v1", 8),
        ("mop.rr.8 a0, a1, a2", 8),
        ("mop.rr.0 a0, a1, f2", 8),
        ("c.mop.0", 8),
        ("c.mop.2", 8),
        ("c.mop.16", 8),
        ("c.mop.17", 8),
        ("c.mop.01", 8),
    ] {
        assert!(encode_bytes(src, width).is_err(), "expected error on '{src}' (width={width})");
    }
}
