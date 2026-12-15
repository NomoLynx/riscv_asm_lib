use super::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
};

fn try_assemble_elf(body: &str, target_bytes: u8) -> Result<(u32, Vec<u8>), String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    config.get_linker_config_mut().set_xlen(target_bytes * 8);
    let source = if body.contains(".text") {
        body.to_string()
    } else {
        format!(".text\n_start:\n{body}\n")
    };
    let mut program = parse_asm(&source, &mut config).map_err(|e| format!("{e:?}"))?;
    program.second_round(&mut config).map_err(|e| format!("{e:?}"))?;
    program.third_round().map_err(|e| format!("{e:?}"))?;
    let elf = program.generate_binary(&mut config).map_err(|e| format!("{e:?}"))?;
    if elf[4] == 2 {
        let phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let e_flags = u32::from_le_bytes(elf[48..52].try_into().unwrap());
        let off = u64::from_le_bytes(elf[phoff + 8..phoff + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[phoff + 32..phoff + 40].try_into().unwrap()) as usize;
        Ok((e_flags, elf[off..off + sz].to_vec()))
    } else {
        let phoff = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let e_flags = u32::from_le_bytes(elf[36..40].try_into().unwrap());
        let off = u32::from_le_bytes(elf[phoff + 4..phoff + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[phoff + 16..phoff + 20].try_into().unwrap()) as usize;
        Ok((e_flags, elf[off..off + sz].to_vec()))
    }
}

#[test]
fn rve_option_sets_ef_riscv_rve_and_accepts_x0_through_x15_on_rv32_and_rv64() {
    let rv32e_src = "\
.option arch, +e
.text
_start:
    lui x15, 0x12345
    addi x14, x15, -7
    add x13, x14, x15
    addi x10, x0, 42
    addi x5, x0, 93
    ecall
";
    let (flags32, text32) = try_assemble_elf(rv32e_src, 4).expect("RV32E valid x0..x15 should build");
    assert_eq!(flags32, 0x8, "ELF32 e_flags must set EF_RISCV_RVE (0x8)");
    let words32: Vec<u32> = text32
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(words32[0], 0x1234_57b7); // lui x15, 0x12345
    assert_eq!(words32[1], 0xff97_8713); // addi x14, x15, -7
    assert_eq!(words32[2], 0x00f7_06b3); // add x13, x14, x15

    let rv64e_rvc_src = "\
.option arch, +e, +c
.text
_start:
    addiw x15, x14, 5
    c.add x14, x15
    addi x10, x0, 42
    addi x5, x0, 93
    ecall
";
    let (flags64, _text64) =
        try_assemble_elf(rv64e_rvc_src, 8).expect("RV64EC valid x0..x15 should build");
    assert_eq!(
        flags64, 0x9,
        "ELF64 e_flags must match LP64E soft-float EF_RISCV_RVE | EF_RISCV_RVC (0x9)"
    );

    let rv32e_rvc_src = "\
.option arch, +e
.text
_start:
    c.mv x15, x14
    addi x5, x0, 93
    ecall
";
    let (flags32_rvc, _) =
        try_assemble_elf(rv32e_rvc_src, 4).expect("RV32EC valid x0..x15 should build");
    assert_eq!(
        flags32_rvc, 0x9,
        "ELF32 e_flags must preserve both EF_RISCV_RVE and EF_RISCV_RVC (0x9)"
    );
}

#[test]
fn rve_option_rejects_x16_through_x31_across_instruction_classes_and_allows_reenable_i() {
    for (bad_body, target_bytes) in [
        ("add x16, x1, x2", 4u8),
        ("add x1, x16, x2", 4),
        ("add x1, x2, x31", 4),
        ("addi a6, a0, 1", 4),
        ("addi a7, x0, 93", 4),
        ("lw s2, 0(sp)", 4),
        ("lw a0, 0(t3)", 4),
        ("sw t6, 0(sp)", 8),
        ("sw a0, 0(s11)", 8),
        ("beq x15, x16, _start", 8),
        ("c.mv x16, x10", 8),
        ("c.add x10, x31", 4),
        ("cm.push {ra, s0-s2}, -16", 8),
        ("cm.mvsa01 s0, s2", 4),
    ] {
        let src = format!(".option arch, +e\n.text\n_start:\n    {bad_body}\n");
        assert!(
            try_assemble_elf(&src, target_bytes).is_err(),
            "RVE must reject upper register in `{bad_body}` at target={target_bytes}"
        );
    }

    // Float registers f16..f31 remain valid when F/D are paired with E, and -e / +i restores x16..x31
    let f_with_rve = "\
.option arch, +e
.text
_start:
    fadd.s f31, f16, f17
    fmv.x.w x15, f31
";
    assert!(
        try_assemble_elf(f_with_rve, 4).is_ok(),
        "RVE must allow f16..f31 floating-point registers with x0..x15 GPRs"
    );

    let toggled_back_to_i = "\
.option arch, +e
.option arch, -e, +i
.text
_start:
    addi x31, x16, 1
";
    let (flags_i, _) = try_assemble_elf(toggled_back_to_i, 8)
        .expect("Disabling +e via -e/+i should restore x16..x31 and clear EF_RISCV_RVE");
    assert_eq!(flags_i & 0x8, 0, "EF_RISCV_RVE must be cleared when -e/+i is active");
}
