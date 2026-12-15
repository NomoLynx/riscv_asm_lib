use super::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
};

fn try_assemble_words(source: &str, target_bytes: u8) -> Result<Vec<u32>, String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    config.get_linker_config_mut().set_xlen(target_bytes * 8);
    let full = if source.contains(".text") {
        source.to_string()
    } else {
        format!(".text\n_start:\n{source}\n")
    };
    let mut program = parse_asm(&full, &mut config).map_err(|e| format!("{e:?}"))?;
    program.second_round(&mut config).map_err(|e| format!("{e:?}"))?;
    program.third_round().map_err(|e| format!("{e:?}"))?;
    let elf = program.generate_binary(&mut config).map_err(|e| format!("{e:?}"))?;
    let text = if elf[4] == 2 {
        let phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let off = u64::from_le_bytes(elf[phoff + 8..phoff + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[phoff + 32..phoff + 40].try_into().unwrap()) as usize;
        &elf[off..off + sz]
    } else {
        let phoff = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(elf[phoff + 4..phoff + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[phoff + 16..phoff + 20].try_into().unwrap()) as usize;
        &elf[off..off + sz]
    };
    Ok(text
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect())
}

#[test]
fn chapter35_integer_move_compare_and_rv32_li_pseudoinstructions_match_spec() {
    let words64 = try_assemble_words(
        "\
nop
mv x10, x11
not x10, x11
neg x10, x11
negw x10, x11
sext.w x10, x11
zext.b x10, x11
zext.w x10, x11
seqz x10, x11
snez x10, x11
sltz x10, x11
sgtz x10, x11",
        8,
    )
    .expect("RV64 Chapter 35 ALU pseudos should assemble");
    assert_eq!(
        words64,
        vec![
            0x0000_0013, // addi x0, x0, 0
            0x0005_8513, // addi x10, x11, 0
            0xfff5_c513, // xori x10, x11, -1
            0x40b0_0533, // sub x10, x0, x11
            0x40b0_053b, // subw x10, x0, x11
            0x0005_851b, // addiw x10, x11, 0
            0x0ff5_f513, // andi x10, x11, 255
            0x0805_853b, // add.uw x10, x11, x0
            0x0015_b513, // sltiu x10, x11, 1
            0x00b0_3533, // sltu x10, x0, x11
            0x0005_a533, // slt x10, x11, x0
            0x00b0_2533, // slt x10, x0, x11
        ]
    );

    // RV32 li must load 0x80000000, 0xdeadbeef, and 0xffffffff without emitting illegal shamt=32 shifts
    let rv32_li = try_assemble_words(
        ".data\n.equ CONST_TOP, 0x80000000\n.text\n_start:\nli x10, 0x80000000\nli x11, 0xdeadbeef\nli x12, 0xffffffff\nli x13, CONST_TOP\n",
        4,
    )
    .expect("RV32 32-bit unsigned/signed li constants should assemble");
    assert_eq!(
        rv32_li,
        vec![
            0x8000_0537, // lui x10, 0x80000
            0xdead_c5b7, // lui x11, 0xdeadc
            0xeef5_8593, // addi x11, x11, -273 (0xeef)
            0xfff0_0613, // addi x12, x0, -1 (0xffffffff as signed 32-bit)
            0x8000_06b7, // lui x13, 0x80000
        ]
    );

    // RV64-only pseudos and 64-bit li constants must be rejected on RV32
    for bad32 in [
        "negw x10, x11",
        "zext.w x10, x11",
        "li x10, 0x100000000",
        "lwu x10, sym\n.data\nsym:\n.word 0",
    ] {
        assert!(
            try_assemble_words(bad32, 4).is_err(),
            "RV32 must reject `{bad32}`"
        );
    }
}

#[test]
fn chapter35_branch_jump_tail_lla_and_global_load_store_pseudos_match_spec() {
    let src = "\
.data
.align 3
sym_slot:
    .word 0x12345678, 0x9abcdef0
.text
_start:
    beqz x10, target_lbl
    bnez x10, target_lbl
    blez x10, target_lbl
    bgez x10, target_lbl
    bltz x10, target_lbl
    bgtz x10, target_lbl
    bgt x10, x11, target_lbl
    ble x10, x11, target_lbl
    bgtu x10, x11, target_lbl
    bleu x10, x11, target_lbl
    beqz x10, 8
    blez x10, 8
    bgez x10, 8
    bltz x10, 8
    bgtz x10, 8
    bgt x10, x11, 8
    ble x10, x11, 8
    bgtu x10, x11, 8
    bleu x10, x11, 8
    jr x11
    jalr x11
    ret
    tail target_lbl
    lla x10, sym_slot
    lb x10, sym_slot
    lh x10, sym_slot
    lw x10, sym_slot
    ld x10, sym_slot
    lbu x10, sym_slot
    lhu x10, sym_slot
    lwu x10, sym_slot
    sb x10, sym_slot, x12
    sh x10, sym_slot, x12
    sw x10, sym_slot, x12
    sd x10, sym_slot, x12
target_lbl:
    nop
";
    let words = try_assemble_words(src, 8).expect("All branch/jump/tail/lla/global-mem pseudos should assemble");
    // Check operand ordering & funct3 of the 10 label branches (masking out branch offset bits)
    let b_mask = 0x01ff_f07fu32;
    assert_eq!(words[0] & b_mask, (0 << 20) | (10 << 15) | (0 << 12) | 0x63); // beqz -> beq x10, x0
    assert_eq!(words[1] & b_mask, (0 << 20) | (10 << 15) | (1 << 12) | 0x63); // bnez -> bne x10, x0
    assert_eq!(words[2] & b_mask, (10 << 20) | (0 << 15) | (5 << 12) | 0x63); // blez -> bge x0, x10
    assert_eq!(words[3] & b_mask, (0 << 20) | (10 << 15) | (5 << 12) | 0x63); // bgez -> bge x10, x0
    assert_eq!(words[4] & b_mask, (0 << 20) | (10 << 15) | (4 << 12) | 0x63); // bltz -> blt x10, x0
    assert_eq!(words[5] & b_mask, (10 << 20) | (0 << 15) | (4 << 12) | 0x63); // bgtz -> blt x0, x10
    assert_eq!(words[6] & b_mask, (10 << 20) | (11 << 15) | (4 << 12) | 0x63); // bgt -> blt x11, x10
    assert_eq!(words[7] & b_mask, (10 << 20) | (11 << 15) | (5 << 12) | 0x63); // ble -> bge x11, x10
    assert_eq!(words[8] & b_mask, (10 << 20) | (11 << 15) | (6 << 12) | 0x63); // bgtu -> bltu x11, x10
    assert_eq!(words[9] & b_mask, (10 << 20) | (11 << 15) | (7 << 12) | 0x63); // bleu -> bgeu x11, x10

    // jr x11, jalr x11, ret, tail target_lbl (auipc x6 + jalr x0, lo(x6))
    assert_eq!(words[19], 0x0005_8067); // jalr x0, 0(x11)
    assert_eq!(words[20], 0x0005_80e7); // jalr x1, 0(x11)
    assert_eq!(words[21], 0x0000_8067); // jalr x0, 0(x1)
    assert_eq!(words[22] & 0xfff, 0x0317); // auipc x6, hi
    assert_eq!(words[23] & 0x000f_ffff, 0x0003_0067); // jalr x0, lo(x6)

    // Global store pseudoinstruction must reject aliasing scratch register == source or x0
    for bad_store in [
        ".data\ns:\n.word 0\n.text\n_start:\nsw x10, s, x10",
        ".data\ns:\n.word 0\n.text\n_start:\nsb x10, s, x0",
    ] {
        assert!(
            try_assemble_words(bad_store, 8).is_err(),
            "Aliased/x0 scratch in `{bad_store}` must be rejected"
        );
    }
}
