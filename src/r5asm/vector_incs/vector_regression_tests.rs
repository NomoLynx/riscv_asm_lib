use crate::r5asm::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
    instruction::Instruction,
    register::Register,
    vector_incs::vector_emitter::emit_vector_instruction,
};

fn encode_one(source: &str) -> Result<u32, String> {
    let mut config = CodeGenConfiguration::default();
    let parsed = Instruction::from_string(source, &mut config).map_err(|e| format!("{e:?}"))?;
    let regs = Register::new();
    let emitted = emit_vector_instruction(&parsed[0], &regs, 0).map_err(|e| format!("{e:?}"))?;
    let bytes = emitted[0].to_vec();
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn assemble_text_words(source: &str) -> Vec<u32> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(8);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config).unwrap();
    program.second_round(&mut config).unwrap();
    program.third_round().unwrap();
    let elf = program.generate_binary(&mut config).unwrap();
    let ph = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
    let off = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
    let sz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
    elf[off..off + sz]
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

#[test]
fn vector_csrs_and_config_encode_exact_spec_words() {
    let words = assemble_text_words(
        "csrr t0, vlenb\n\
         csrr t0, vtype\n\
         csrr t0, vl\n\
         csrr t0, vstart\n\
         csrr t0, vxsat\n\
         csrr t0, vxrm\n\
         csrr t0, vcsr\n\
         csrw vxrm, t1\n\
         csrw vxsat, zero\n\
         vsetvl x5, x13, a4\n\
         vsetivli x5, 31, e32, m1, ta, ma",
    );
    assert_eq!(
        words,
        vec![
            0xC220_22F3, // csrrs t0, vlenb, x0
            0xC210_22F3, // csrrs t0, vtype, x0
            0xC200_22F3, // csrrs t0, vl, x0
            0x0080_22F3, // csrrs t0, vstart, x0
            0x0090_22F3, // csrrs t0, vxsat, x0
            0x00A0_22F3, // csrrs t0, vxrm, x0
            0x00F0_22F3, // csrrs t0, vcsr, x0
            0x00A3_1073, // csrrw x0, vxrm, t1
            0x0090_1073, // csrrw x0, vxsat, x0
            0x80E6_F2D7, // vsetvl x5, x13, x14
            0xC000_72D7 | (0x0D0 << 20) | (31 << 15), // vsetivli x5, 31, e32, m1, ta, ma
        ]
    );
}

#[test]
fn vector_chapter30_alu_macc_carry_mask_perm_move_encodings_match_spec() {
    let anchors: &[(&str, u32)] = &[
        // Reverse subtract & high multiply
        ("vrsub.vx v8, v16, a1", (0x03 << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vrsub.vi v8, v16, -16, v0.t", (0x03 << 26) | (16 << 20) | (16 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vmulhu.vv v8, v16, v20", (0x24 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vmulhsu.vx v8, v16, a1, v0.t", (0x26 << 26) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        ("vmulh.vv v8, v16, v20", (0x27 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        // Multiply-accumulate operand order: vd, vs1/rs1, vs2 (vs1 in [19:15], vs2 in [24:20])
        ("vmacc.vv v8, v20, v16", (0x2D << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vnmsac.vx v8, a1, v16, v0.t", (0x2F << 26) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        ("vmadd.vv v8, v20, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vnmsub.vx v8, a1, v16", (0x2B << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        // Comparisons (including corrected vmsgtu funct6 = 0x1E and vmsne = 0x19)
        ("vmsne.vi v8, v16, 15", (0x19 << 26) | (1 << 25) | (16 << 20) | (15 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vmsgtu.vx v8, v16, a1", (0x1E << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vmsgt.vi v0, v16, -1, v0.t", (0x1F << 26) | (16 << 20) | (31 << 15) | (3 << 12) | 0x57),
        // Carry/borrow & merge (vm = 0 with explicit v0)
        ("vadc.vvm v8, v16, v20, v0", (0x10 << 26) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vsbc.vxm v8, v16, a1, v0", (0x12 << 26) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vmadc.vim v0, v16, -7, v0", (0x11 << 26) | (16 << 20) | (25 << 15) | (3 << 12) | 0x57),
        ("vmadc.vv v8, v16, v20", (0x11 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vmerge.vim v8, v16, 7, v0", (0x17 << 26) | (16 << 20) | (7 << 15) | (3 << 12) | (8 << 7) | 0x57),
        // Saturating & rounding fixed-point
        ("vsaddu.vi v8, v16, 15", (0x20 << 26) | (1 << 25) | (16 << 20) | (15 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vaadd.vv v8, v16, v20", (0x09 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vssra.vi v8, v16, 31", (0x2B << 26) | (1 << 25) | (16 << 20) | (31 << 15) | (3 << 12) | (8 << 7) | 0x57),
        // Reductions, mask logic, mask scan, permute, compress, moves
        ("vredxor.vs v8, v16, v20, v0.t", (0x03 << 26) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vmandn.mm v8, v16, v20", (0x18 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vcpop.m a2, v16, v0.t", (0x10 << 26) | (16 << 20) | (16 << 15) | (2 << 12) | (12 << 7) | 0x57),
        ("viota.m v8, v16", (0x14 << 26) | (1 << 25) | (16 << 20) | (16 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vid.v v8, v0.t", (0x14 << 26) | (17 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vrgather.vi v8, v16, 31", (0x0C << 26) | (1 << 25) | (16 << 20) | (31 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vslide1up.vx v8, v16, a1", (0x0E << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        ("vcompress.vm v8, v16, v20", (0x17 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vmv.v.v v8, v16", (0x17 << 26) | (1 << 25) | (16 << 15) | (8 << 7) | 0x57),
        ("vmv.v.x v8, a1", (0x17 << 26) | (1 << 25) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vmv.v.i v8, -16", (0x17 << 26) | (1 << 25) | (16 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vmv.x.s a2, v16", (0x10 << 26) | (1 << 25) | (16 << 20) | (2 << 12) | (12 << 7) | 0x57),
        ("vmv.s.x v8, a1", (0x10 << 26) | (1 << 25) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        ("vmv4r.v v8, v16", (0x27 << 26) | (1 << 25) | (16 << 20) | (3 << 15) | (3 << 12) | (8 << 7) | 0x57),
    ];
    for (src, expected) in anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
    }
}

#[test]
fn vector_chapter30_memory_mop_nf_whole_and_mask_encodings_match_spec() {
    let anchors: &[(&str, u32)] = &[
        ("vle8.v v8, (a0), v0.t", (10 << 15) | (8 << 7) | 0x07),
        ("vlse16.v v8, (a0), a1", (2 << 26) | (1 << 25) | (11 << 20) | (10 << 15) | (5 << 12) | (8 << 7) | 0x07),
        ("vsse64.v v8, (a0), a1, v0.t", (2 << 26) | (11 << 20) | (10 << 15) | (7 << 12) | (8 << 7) | 0x27),
        ("vluxei32.v v8, (a0), v24", (1 << 26) | (1 << 25) | (24 << 20) | (10 << 15) | (6 << 12) | (8 << 7) | 0x07),
        ("vloxei64.v v8, (a0), v24, v0.t", (3 << 26) | (24 << 20) | (10 << 15) | (7 << 12) | (8 << 7) | 0x07),
        ("vsoxei16.v v8, (a0), v24", (3 << 26) | (1 << 25) | (24 << 20) | (10 << 15) | (5 << 12) | (8 << 7) | 0x27),
        ("vlseg4e32.v v8, (a0), v0.t", (3 << 29) | (10 << 15) | (6 << 12) | (8 << 7) | 0x07),
        ("vssseg3e16.v v8, (a0), a1", (2 << 29) | (2 << 26) | (1 << 25) | (11 << 20) | (10 << 15) | (5 << 12) | (8 << 7) | 0x27),
        ("vloxseg5ei8.v v8, (a0), v24", (4 << 29) | (3 << 26) | (1 << 25) | (24 << 20) | (10 << 15) | (8 << 7) | 0x07),
        ("vl8re64.v v8, (a0)", (7 << 29) | (1 << 25) | (8 << 20) | (10 << 15) | (7 << 12) | (8 << 7) | 0x07),
        ("vs4r.v v16, (a0)", (3 << 29) | (1 << 25) | (8 << 20) | (10 << 15) | (16 << 7) | 0x27),
        ("vlm.v v0, (a0)", (1 << 25) | (11 << 20) | (10 << 15) | 0x07),
        ("vsm.v v0, (a0)", (1 << 25) | (11 << 20) | (10 << 15) | 0x27),
    ];
    for (src, expected) in anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "memory encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
    }
}

#[test]
fn vector_rejects_invalid_immediates_masks_overlaps_and_register_classes() {
    for invalid_src in [
        "vor.vi v8, v4, 16",
        "vor.vi v8, v4, -17",
        "vsra.vi v8, v4, -1",
        "vsra.vi v8, v4, 32",
        "vsetivli x5, 32, e32, m1, ta, ma",
        "vadd.vv v0, v4, v5, v0.t",
        "vmerge.vvm v0, v4, v5, v0",
        "vadc.vvm v0, v4, v5, v0",
        "vadc.vvm v8, v4, v5, v1",
        "vadc.vim v8, v4, -7, v1",
        "vadc.vim v8, v4, -7, v0.t",
        "vadc.vim v8, v4, -7, v01",
        "vmand.mm v8, v4, v5, v0.t",
        "vmv.v.v v8, v4, v0.t",
        "vmv4r.v v6, v16",
        "vl4re32.v v6, (a0)",
        "vlm.v v8, (a0), v0.t",
        "vadd.vx v8, v4, v5",
        "vadd.vv x8, v4, v5",
        "vmv.x.s v8, v16",
        // Chapters 24 & 32 Vector BF16 and Vector Crypto legality guards
        "vror.vi v8, v16, 64",
        "vror.vi v8, v16, -1",
        "vwsll.vi v8, v16, 32",
        "vwsll.vi v8, v16, -1",
        "vwsll.vi v16, v16, 1",
        "vaeskf1.vi v8, v16, 32",
        "vaeskf1.vi v8, v16, -1",
        "vaesdm.vv v8, v16, v0.t",
        "vaesz.vs v8, v16, v0.t",
        "vaesz.vs v16, v16",
        "vghsh.vv v8, v16, v20, v0.t",
        "vsha2ms.vv v16, v16, v20",
        "vsm3me.vv v20, v16, v20",
        "vaeskf2.vi v16, v16, 3",
        "vfwmaccbf16.vf v8, a1, v16",
        "vfwmaccbf16.vf v8, fp, v16",
        "vfwmaccbf16.vf v8, v20, v16",
        "vfwmaccbf16.vv v0, v20, v16, v0.t",
        "vfwmaccbf16.vv v16, v20, v16",
        "vfncvtbf16.f.f.w v0, v16, v0.t",
        "vfncvtbf16.f.f.w v16, v16",
        "vbrev8.v v0, v16, v0.t",
        "vandn.vx v8, v16, f2",
    ] {
        assert!(encode_one(invalid_src).is_err(), "expected error on '{invalid_src}'");
    }
}

#[test]
fn vector_ch24_bf16_and_ch32_crypto_encodings_match_spec() {
    let anchors: &[(&str, u32)] = &[
        // Chapter 24: Zvfbfmin & Zvfbfwma (opcode 0x57)
        ("vfncvtbf16.f.f.w v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (29 << 15) | (1 << 12) | (8 << 7) | 0x57),
        ("vfncvtbf16.f.f.w v24, v16, v0.t", (0x12 << 26) | (16 << 20) | (29 << 15) | (1 << 12) | (24 << 7) | 0x57),
        ("vfwcvtbf16.f.f.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (13 << 15) | (1 << 12) | (8 << 7) | 0x57),
        ("vfwmaccbf16.vv v8, v20, v16", (0x3B << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (1 << 12) | (8 << 7) | 0x57),
        ("vfwmaccbf16.vv v24, v20, v16, v0.t", (0x3B << 26) | (16 << 20) | (20 << 15) | (1 << 12) | (24 << 7) | 0x57),
        ("vfwmaccbf16.vf v8, f2, v16", (0x3B << 26) | (1 << 25) | (16 << 20) | (2 << 15) | (5 << 12) | (8 << 7) | 0x57),
        ("vfwmaccbf16.vf v8, fa0, v16, v0.t", (0x3B << 26) | (16 << 20) | (10 << 15) | (5 << 12) | (8 << 7) | 0x57),
        // Chapter 32: Zvbb & Zvbc (opcode 0x57, including 6-bit vror.vi uimm[5] in bit 26)
        ("vandn.vv v8, v16, v20, v0.t", (0x01 << 26) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vandn.vx v8, v16, a1", (0x01 << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vrol.vv v8, v16, v20", (0x15 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vrol.vx v8, v16, a1, v0.t", (0x15 << 26) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vror.vv v8, v16, v20", (0x14 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vror.vx v8, v16, a1", (0x14 << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vror.vi v8, v16, 31", (0x14 << 26) | (1 << 25) | (16 << 20) | (31 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vror.vi v8, v16, 32", (0x15 << 26) | (1 << 25) | (16 << 20) | (3 << 12) | (8 << 7) | 0x57),
        ("vror.vi v24, v16, 63, v0.t", (0x15 << 26) | (16 << 20) | (31 << 15) | (3 << 12) | (24 << 7) | 0x57),
        ("vwsll.vv v8, v16, v20", (0x35 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (8 << 7) | 0x57),
        ("vwsll.vx v8, v16, a1", (0x35 << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (4 << 12) | (8 << 7) | 0x57),
        ("vwsll.vi v8, v16, 31, v0.t", (0x35 << 26) | (16 << 20) | (31 << 15) | (3 << 12) | (8 << 7) | 0x57),
        ("vbrev8.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (8 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vrev8.v v8, v16, v0.t", (0x12 << 26) | (16 << 20) | (9 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vbrev.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (10 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vclz.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (12 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vctz.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (13 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vcpop.v v8, v16", (0x12 << 26) | (1 << 25) | (16 << 20) | (14 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vclmul.vv v8, v16, v20", (0x0C << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vclmul.vx v8, v16, a1, v0.t", (0x0C << 26) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        ("vclmulh.vv v8, v16, v20", (0x0D << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x57),
        ("vclmulh.vx v8, v16, a1", (0x0D << 26) | (1 << 25) | (16 << 20) | (11 << 15) | (6 << 12) | (8 << 7) | 0x57),
        // Chapter 32: Element-group Vector Crypto (opcode 0x77 OP-P, funct3 = 2, vm = 1)
        ("vaesdm.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesdm.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesdf.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (1 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesdf.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (1 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesem.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (2 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesem.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (2 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesef.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (3 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesef.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (3 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaesz.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (7 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaeskf1.vi v8, v16, 10", (0x22 << 26) | (1 << 25) | (16 << 20) | (10 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vaeskf2.vi v8, v16, 31", (0x2A << 26) | (1 << 25) | (16 << 20) | (31 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vgmul.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (17 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vghsh.vv v8, v16, v20", (0x2C << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsha2ms.vv v8, v16, v20", (0x2D << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsha2ch.vv v8, v16, v20", (0x2E << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsha2cl.vv v8, v16, v20", (0x2F << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsm3me.vv v8, v16, v20", (0x20 << 26) | (1 << 25) | (16 << 20) | (20 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsm3c.vi v8, v16, 27", (0x2B << 26) | (1 << 25) | (16 << 20) | (27 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsm4k.vi v8, v16, 7", (0x21 << 26) | (1 << 25) | (16 << 20) | (7 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsm4r.vv v8, v16", (0x28 << 26) | (1 << 25) | (16 << 20) | (16 << 15) | (2 << 12) | (8 << 7) | 0x77),
        ("vsm4r.vs v8, v16", (0x29 << 26) | (1 << 25) | (16 << 20) | (16 << 15) | (2 << 12) | (8 << 7) | 0x77),
    ];
    for (src, expected) in anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
    }
}
