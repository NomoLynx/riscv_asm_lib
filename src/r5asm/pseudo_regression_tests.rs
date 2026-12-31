use super::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
};

fn try_assemble_words(source: &str, target_bytes: u8) -> Result<Vec<u32>, String> {
    let elf = try_assemble_elf(source, target_bytes, false)?;
    Ok(executable_text(&elf)
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect())
}

fn try_assemble_elf(source: &str, target_bytes: u8, compact: bool) -> Result<Vec<u8>, String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    config.get_linker_config_mut().set_xlen(target_bytes * 8);
    config.set_optimize_to_compact_code(compact);
    let full = if source.contains(".text") {
        source.to_string()
    } else {
        format!(".text\n_start:\n{source}\n")
    };
    let mut program = parse_asm(&full, &mut config).map_err(|e| format!("{e:?}"))?;
    program.second_round(&mut config).map_err(|e| format!("{e:?}"))?;
    program.third_round().map_err(|e| format!("{e:?}"))?;
    program.generate_binary(&mut config).map_err(|e| format!("{e:?}"))
}

fn executable_text(elf: &[u8]) -> &[u8] {
    if elf[4] == 2 {
        let phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(elf[56..58].try_into().unwrap()) as usize;
        for header in elf[phoff..phoff + count * 56].chunks_exact(56) {
            let kind = u32::from_le_bytes(header[..4].try_into().unwrap());
            let flags = u32::from_le_bytes(header[4..8].try_into().unwrap());
            if kind == 1 && flags & 1 != 0 {
                let off = u64::from_le_bytes(header[8..16].try_into().unwrap()) as usize;
                let size = u64::from_le_bytes(header[32..40].try_into().unwrap()) as usize;
                return &elf[off..off + size];
            }
        }
    } else {
        let phoff = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(elf[phoff + 4..phoff + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[phoff + 16..phoff + 20].try_into().unwrap()) as usize;
        return &elf[off..off + sz];
    }
    panic!("ELF has no executable segment");
}

fn elf64_section<'a>(elf: &'a [u8], name: &str) -> (u64, &'a [u8]) {
    let shoff = u64::from_le_bytes(elf[40..48].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(elf[60..62].try_into().unwrap()) as usize;
    let names_index = u16::from_le_bytes(elf[62..64].try_into().unwrap()) as usize;
    let names_header = &elf[shoff + names_index * 64..shoff + (names_index + 1) * 64];
    let names_offset = u64::from_le_bytes(names_header[24..32].try_into().unwrap()) as usize;
    for header in elf[shoff..shoff + count * 64].chunks_exact(64) {
        let index = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let bytes = &elf[names_offset + index..];
        let end = bytes.iter().position(|byte| *byte == 0).unwrap();
        if &bytes[..end] == name.as_bytes() {
            let address = u64::from_le_bytes(header[16..24].try_into().unwrap());
            let off = u64::from_le_bytes(header[24..32].try_into().unwrap()) as usize;
            let size = u64::from_le_bytes(header[32..40].try_into().unwrap()) as usize;
            return (address, &elf[off..off + size]);
        }
    }
    panic!("ELF section {name} not found");
}

fn cj_displacement(half: u16) -> i64 {
    let h = i64::from(half);
    let immediate = (((h >> 12) & 1) << 11) | (((h >> 11) & 1) << 4) | (((h >> 9) & 3) << 8)
        | (((h >> 8) & 1) << 10) | (((h >> 7) & 1) << 6) | (((h >> 6) & 1) << 7)
        | (((h >> 3) & 7) << 1) | (((h >> 2) & 1) << 5);
    (immediate << 52) >> 52
}

fn jal_displacement(word: u32) -> i64 {
    let immediate = ((word >> 31) << 20)
        | (((word >> 12) & 0xff) << 12)
        | (((word >> 20) & 1) << 11)
        | (((word >> 21) & 0x3ff) << 1);
    ((immediate as i32) << 11 >> 11) as i64
}

#[test]
fn linker_relaxation_options_preserve_order_scopes_and_literal_calls() {
    let source = "\
.option norelax
.option arch, +i
.text
_start:
    call done
    tail done
    .option push
    .option relax
    call done
    tail done
    .option push
    .option norelax
    call 8
    tail 8
    .option pop
    call done
.data
    .word 0
.text
    .option pop
    call done
    .option relax
    call done
done:
    ret
";
    for target in [4, 8] {
        let words = try_assemble_words(source, target).unwrap();
        let opcodes: Vec<_> = words.iter().map(|word| word & 0x7f).collect();
        assert_eq!(
            opcodes,
            [0x17, 0x67, 0x17, 0x67, 0x6f, 0x6f, 0x17, 0x67,
             0x17, 0x67, 0x6f, 0x17, 0x67, 0x6f, 0x67],
            "RV{} must honor global/local relax state and nested push/pop",
            target * 8,
        );
        assert_eq!(words[6], 0x0000_0097);
        assert_eq!(words[7], 0x0080_80e7);
        assert_eq!(words[8], 0x0000_0317);
        assert_eq!(words[9], 0x0083_0067);
        assert_eq!(jal_displacement(words[4]), 40);
        assert_eq!(jal_displacement(words[10]), 16);
    }
    assert!(try_assemble_words(".option pop\n.text\n_start:\nret\n", 8).is_err());
}

#[test]
fn linker_relaxation_resolves_close_and_far_plt_targets_from_final_layout() {
    let close = "\
.data
.extern printf
.extern puts
.text
_start:
    call printf
    tail puts
    j printf
    jal ra, puts
    .option norelax
    call puts
    ret
";
    let elf = try_assemble_elf(close, 8, false).unwrap();
    let (plt_address, plt) = elf64_section(&elf, ".plt");
    let (text_address, text) = elf64_section(&elf, ".text");
    assert_eq!(text.len(), 28);
    assert_eq!(plt.len(), 64);
    let words: Vec<_> = text.chunks_exact(4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())).collect();
    for (index, entry) in [0, 1, 0, 1].into_iter().enumerate() {
        assert_eq!(words[index] & 0x7f, 0x6f);
        let target = text_address as i64 + (index * 4) as i64 + jal_displacement(words[index]);
        assert_eq!(target, plt_address as i64 + 32 + entry * 16);
    }
    assert_eq!(words[4] & 0x7f, 0x17);
    assert_eq!(words[5] & 0x7f, 0x67);

    let compact = try_assemble_elf(close, 8, true).unwrap();
    let (compact_text_address, compact_text) = elf64_section(&compact, ".text");
    let (compact_plt_address, compact_plt) = elf64_section(&compact, ".plt");
    assert_eq!(compact_text.len(), 22);
    assert!(compact_plt.chunks_exact(4).all(|word|
        u32::from_le_bytes(word.try_into().unwrap()) & 3 == 3));
    for (offset, entry) in [(0, 0), (8, 1)] {
        let word = u32::from_le_bytes(compact_text[offset..offset + 4].try_into().unwrap());
        assert_eq!(word & 0xfff, 0x0ef);
        assert_eq!(compact_text_address as i64 + offset as i64 + jal_displacement(word),
            compact_plt_address as i64 + 32 + entry * 16);
    }
    for (offset, entry) in [(4, 1), (6, 0)] {
        let half = u16::from_le_bytes(compact_text[offset..offset + 2].try_into().unwrap());
        assert_eq!(half & 0xe003, 0xa001, "expected c.j at offset {offset}");
        assert_eq!(compact_text_address as i64 + offset as i64 + cj_displacement(half),
            compact_plt_address as i64 + 32 + entry * 16);
    }

    let boundary = ".data\n.extern printf\n.text\n_start:\ncall printf\n.align 20\nret\n";
    let elf = try_assemble_elf(boundary, 8, false).unwrap();
    let (text_address, text) = elf64_section(&elf, ".text");
    let (plt_address, _) = elf64_section(&elf, ".plt");
    let call = u32::from_le_bytes(text[..4].try_into().unwrap());
    assert_eq!(call & 0x7f, 0x6f, "the final aligned PLT target fits JAL");
    assert_eq!(text_address as i64 + jal_displacement(call), plt_address as i64 + 32);

    let far = ".data\n.extern printf\n.text\n_start:\n\
               call printf\nj printf\n.align 21\nnear_plt:\ntail printf\n";
    let elf = try_assemble_elf(far, 8, false).unwrap();
    let (text_address, text) = elf64_section(&elf, ".text");
    let (plt_address, _) = elf64_section(&elf, ".plt");
    for offset in [0, 8] {
        let hi = u32::from_le_bytes(text[offset..offset + 4].try_into().unwrap());
        let lo = u32::from_le_bytes(text[offset + 4..offset + 8].try_into().unwrap());
        assert_eq!(hi & 0x7f, 0x17);
        assert_eq!(lo & 0x7f, 0x67);
        let target = text_address as i64 + offset as i64
            + (hi & 0xffff_f000) as i32 as i64 + (lo as i32 >> 20) as i64;
        assert_eq!(target, plt_address as i64 + 32);
    }
    let offset = text.len() - 4;
    let tail = u32::from_le_bytes(text[offset..].try_into().unwrap());
    assert_eq!(tail & 0xfff, 0x06f);
    assert_eq!(text_address as i64 + offset as i64 + jal_displacement(tail),
        plt_address as i64 + 32);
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

    // jr x11, jalr x11, ret, and close-range tail target_lbl (relaxes to 1-insn jal x0, +100)
    assert_eq!(words[19], 0x0005_8067); // jalr x0, 0(x11)
    assert_eq!(words[20], 0x0005_80e7); // jalr x1, 0(x11)
    assert_eq!(words[21], 0x0000_8067); // jalr x0, 0(x1)
    assert_eq!(words[22], 0x0640_006f); // jal x0, +100 (relaxed 1-instruction tail)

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

#[test]
fn global_is_accepted_as_an_alias_of_globl() {
    let mut config = CodeGenConfiguration::default();
    let program = parse_asm(".text\n.global entry\nentry:\nret\n", &mut config).unwrap();
    let exported: Vec<_> = program.get_sections().iter()
        .flat_map(|section| section.get_all_items())
        .filter_map(|item| item.get_global_label())
        .map(String::as_str)
        .collect();
    assert_eq!(exported, ["entry"]);
}

#[test]
fn linker_relaxation_binds_calls_to_text_symbols_not_data_placeholders() {
    let words = try_assemble_words(
        ".data\ncallee:\n.dword 0\n.text\n_start:\ncall callee\nret\ncallee:\nret\n",
        8,
    ).unwrap();
    assert_eq!(words, [0x0080_00ef, 0x0000_8067, 0x0000_8067]);
}

#[test]
fn linker_relaxation_uses_final_virtual_layout_at_jal_boundary() {
    let mut source = String::from(".text\n_start:\n");
    source.push_str(&"nop\n".repeat(600));
    source.push_str("target:\nret\n.align 20\n");
    source.push_str(&"call target\n".repeat(900));
    source.push_str("tail target\n");
    let words = try_assemble_words(&source, 8).unwrap();
    assert_eq!(
        words.iter().filter(|word| *word & 0x7f == 0x6f).count(),
        901,
        "all final-VA displacements fit JAL even when the zero-based layout does not",
    );
    let tail = *words.last().unwrap();
    let immediate = ((tail >> 31) << 20)
        | (((tail >> 12) & 0xff) << 12)
        | (((tail >> 20) & 1) << 11)
        | (((tail >> 21) & 0x3ff) << 1);
    assert_eq!((immediate as i32) << 11 >> 11, -1_045_680);
}

#[test]
fn linker_relaxation_covers_tail_cross_text_sections_boundary_calls_and_rvc_widening() {
    // 1. Finding 1 & 2: Cross-.text-section j / jal / call / tail / beq relax to 1 instruction
    //    and encode exact PC-relative offsets (not truncated absolute virtual addresses).
    let cross_section_src = "\
.text
_start:
    j sec2_entry
    call sec2_fn
    tail sec2_tail
    beq x10, x11, sec2_tail
.data
    .word 0xdeadbeef
.text
sec2_entry:
    addi x10, x0, 1
    j _start
sec2_fn:
    call _start
    ret
sec2_tail:
    tail _start
";
    let words = try_assemble_words(cross_section_src, 8)
        .expect("cross-.text-section jumps/calls/tails should assemble and relax");
    // Expected layout (all 4-byte single instructions, total 9 words = 36 bytes):
    // 0x00: j sec2_entry      -> jal x0, +16  (0x0100_006f)
    // 0x04: call sec2_fn      -> jal ra, +20  (0x0140_00ef)
    // 0x08: tail sec2_tail    -> jal x0, +24  (0x0180_006f)
    // 0x0c: beq x10,x11,sec2_tail -> +20
    // 0x10: sec2_entry: addi x10, x0, 1
    // 0x14: j _start          -> jal x0, -20  (0xfedff06f)
    // 0x18: sec2_fn: call _start -> jal ra, -24 (0xfe9ff0ef)
    // 0x1c: ret               -> jalr x0, 0(x1)
    // 0x20: sec2_tail: tail _start -> jal x0, -32 (0xfe1ff06f)
    assert_eq!(words.len(), 9, "every close cross-.text jump/call/tail must be 1 instruction");
    assert_eq!(words[0], 0x0100_006f);
    assert_eq!(words[1], 0x0140_00ef);
    assert_eq!(words[2], 0x0180_006f);
    assert_eq!(words[5], 0xfedf_f06f);
    assert_eq!(words[6], 0xfe9f_f0ef);
    assert_eq!(words[8], 0xfe1f_f06f);

    // 2. Cross-.text-section >1 MiB j / call / tail must expand to 2-instruction auipc + jalr.
    let cross_far_src = "\
.text
_start:
    j far_sec_lbl
    call far_sec_lbl
    tail far_sec_lbl
.data
    .word 1
.text
    .align 21
far_sec_lbl:
    ret
";
    let far_words = try_assemble_words(cross_far_src, 8)
        .expect("cross-.text-section >1 MiB jumps/calls/tails should expand to auipc+jalr");
    // 3 pairs (6 words) at 0x81001000..0x81001018 -> far_sec_lbl at 0x81200000
    assert_eq!(far_words[0] & 0xfff, 0x0297); // auipc t0(x5)
    assert_eq!(far_words[1] & 0x000f_ffff, 0x0002_8067); // jalr x0, lo(t0)
    assert_eq!(far_words[2] & 0xfff, 0x0097); // auipc ra(x1)
    assert_eq!(far_words[3] & 0x000f_ffff, 0x0000_80e7); // jalr ra, lo(ra)
    assert_eq!(far_words[4] & 0xfff, 0x0317); // auipc x6(t1)
    assert_eq!(far_words[5] & 0x000f_ffff, 0x0003_0067); // jalr x0, lo(x6)

    // 3. Finding 5a: Optimistic call/tail sizing near ±1 MiB boundary:
    //    `boundary_target` is at VA 0x81001000 + 2400 = 0x81001960 (offset 2400).
    //    `.align 20` places the caller block at VA 0x81100000 (offset 0x100000 = 1,048,576 at base=0).
    //    400 backward `call boundary_target` + 1 `tail boundary_target`:
    //    - With 8B per call/tail (401 * 8 = 3208B): last instruction is at 0x100000 + 3200 = 1,051,776,
    //      disp = 2400 - 1,051,776 = -1,049,376 (outside -1,048,576 -> single-pass over-estimated > 1 MiB!).
    //    - With relaxed 4B per call/tail (401 * 4 = 1604B): last instruction is at 0x100000 + 1600 = 1,050,176,
    //      disp at base=0 is 2400 - 1,050,176 = -1,047,776 (inside -1,048,576!), and at VA 0x81100000
    //      disp is 0x81001960 - 0x81100640 = -1,043,680 (also inside -1,048,576!).
    let mut boundary_src = String::from(".text\n_start:\n");
    boundary_src.push_str(&"    nop\n".repeat(600));
    boundary_src.push_str("boundary_target:\n    ret\n    .align 20\n");
    for _ in 0..400 {
        boundary_src.push_str("    call boundary_target\n");
    }
    boundary_src.push_str("    tail boundary_target\n");
    let boundary_words = try_assemble_words(&boundary_src, 8)
        .expect("boundary call/tail within post-relaxation 1 MiB should assemble");
    // Last two instructions in .text are the 400th `call boundary_target` and `tail boundary_target`
    let n = boundary_words.len();
    assert_eq!(boundary_words[n - 2] & 0xfff, 0x00ef, "400th call boundary_target should relax to single jal ra");
    assert_eq!(boundary_words[n - 1] & 0xfff, 0x006f, "tail boundary_target should relax to single jal x0");

    // 4. Finding 5b: Under compact optimization, auto-compacted c.beqz (±256B) and c.j (±2046B)
    //    pushed past their RVC limits by >1 MiB jal expansions widen cleanly back to 4B beq / jal.
    let mut rvc_widen_src = String::from(
        ".text\n_start:\n    beq x8, x0, rvc_b_target\n    j rvc_j_target\n    jal x0, very_far_lbl\n    jal x0, very_far_lbl\n",
    );
    // Initial offsets (all 4B): beq@0, j@4, jal1@8, jal2@12 + 60 * 4B(240B) -> rvc_b_target@256? Use 59 * 4B(236B) + c.nop(2B):
    // Let's use 60 * 4B = 240B: initial rvc_b_target@256? Wait: beq@0, j@4, jal1@8, jal2@12 + 59 * 4B(236B) -> rvc_b_target@248 (disp=248 <= 254 -> c.beqz!).
    // After beq->2B, j->2B, jal1->8B, jal2->8B: c.beqz@0, rvc_b_target = 2 + 2 + 8 + 8 + 236 = 256 (> 254 -> widens c.beqz to 4B beq!).
    rvc_widen_src.push_str(&"    ori x7, x0, 1\n".repeat(59));
    rvc_widen_src.push_str("rvc_b_target:\n");
    // Initial j@4: 12 + 236 + 449 * 4B(1796B) = 2044 -> disp = 2044 - 4 = 2040 (<= 2046 -> c.j!).
    // After jal1->8B & jal2->8B (+8B) and j->2B (-2B): disp = 2040 - 2 + 8 = 2046... add 1 c.nop (addi x0,x0,0: 4B initial -> disp=2044 <= 2046, 2B compact -> disp = 2044 - 2 + 8 - 2 = 2048 > 2046 -> widens c.j to 4B jal!).
    rvc_widen_src.push_str("    addi x0, x0, 0\n");
    rvc_widen_src.push_str(&"    ori x7, x0, 1\n".repeat(449));
    rvc_widen_src.push_str("rvc_j_target:\n    .align 21\nvery_far_lbl:\n    ebreak\n");

    let mut compact_cfg = CodeGenConfiguration::default();
    compact_cfg.set_optimize_to_compact_code(true);
    let mut compact_prog = parse_asm(&rvc_widen_src, &mut compact_cfg).expect("parse RVC widen fixture");
    compact_prog
        .second_round(&mut compact_cfg)
        .expect("RVC branches pushed past range by far-jal expansion must widen cleanly");
    compact_prog.third_round().unwrap();
    let elf = compact_prog
        .generate_binary(&mut compact_cfg)
        .expect("widened RVC branches must encode valid ELF");
    let phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
    let text_off = u64::from_le_bytes(elf[phoff + 8..phoff + 16].try_into().unwrap()) as usize;
    let first_w = u32::from_le_bytes(elf[text_off..text_off + 4].try_into().unwrap());
    let second_w = u32::from_le_bytes(elf[text_off + 4..text_off + 8].try_into().unwrap());
    assert_eq!(first_w & 0x7f, 0x63, "overflowed c.beqz must widen back to 32-bit B-type beq");
    assert_eq!(second_w & 0x7f, 0x6f, "overflowed c.j must widen back to 32-bit J-type jal");

    // 5. High alignment (.align 13 = 8 KiB) inside .text recomputes exact VA-based jal displacement:
    //    _start at 0x81001000, .align 13 places aligned_target at 0x81002000 -> disp = +0x1000 (4096).
    let align13_words = try_assemble_words(
        ".text\n_start:\n    j aligned_target\n    .align 13\naligned_target:\n    ret\n",
        8,
    )
    .expect(".align 13 jal should assemble");
    // jal x0, +0x1000 -> imm[12]=1 (bit 12), opcode=0x6f -> 0x0000_106f
    assert_eq!(align13_words[0], 0x0000_106f);
}
