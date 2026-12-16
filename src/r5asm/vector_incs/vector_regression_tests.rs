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
        "vfwcvtbf16.f.f.v v16, v16",
        "vbrev8.v v0, v16, v0.t",
        "vandn.vx v8, v16, f2",
        "vzext.vf2 v0, v4, v0.t",
        "vsext.vf4 v8, v8",
        "vwadd.vv v8, v8, v12",
        "vwadd.vv v8, v4, v8",
        "vwadd.vx v8, v8, a1",
        "vwadd.wv v8, v4, v8",
        "vwmaccu.vv v8, v8, v12",
        "vwmaccu.vx v8, a1, v8",
        "vnsrl.wi v4, v8, 32",
        "vnsrl.wi v4, v8, -1",
        "vnclip.wv v0, v8, v4, v0.t",
        "vle32ff.v v0, (a0), v0.t",
        "vlseg8e64ff.v v28, (a0)",
    ] {
        assert!(encode_one(invalid_src).is_err(), "expected error on '{invalid_src}'");
    }
}

#[test]
fn vector_ch30_widening_narrowing_ext_and_fault_only_first_encodings_match_spec() {
    let anchors: &[(&str, u32)] = &[
        // Section 30.12.2: Integer zero/sign extension
        ("vzext.vf8 v8, v4", 0x4A41_2457),
        ("vsext.vf8 v8, v4", 0x4A41_A457),
        ("vzext.vf4 v8, v4", 0x4A42_2457),
        ("vsext.vf4 v8, v4", 0x4A42_A457),
        ("vzext.vf2 v8, v4", 0x4A43_2457),
        ("vsext.vf2 v8, v4, v0.t", 0x4843_A457),
        // Section 30.11.2: Widening add/sub (.vv, .vx, .wv, .wx; note vd == vs2 allowed on .wv/.wx)
        ("vwaddu.vv v8, v4, v6", 0xC243_2457),
        ("vwaddu.vx v8, v4, x10", 0xC245_6457),
        ("vwaddu.wv v8, v8, v6", 0xD283_2457),
        ("vwaddu.wx v8, v8, x10", 0xD285_6457),
        ("vwadd.vv v8, v4, v6", 0xC643_2457),
        ("vwadd.vx v8, v4, x10", 0xC645_6457),
        ("vwadd.wv v8, v4, v6", 0xD643_2457),
        ("vwadd.wx v8, v4, x10", 0xD645_6457),
        ("vwsubu.vv v8, v4, v6", 0xCA43_2457),
        ("vwsubu.vx v8, v4, x10", 0xCA45_6457),
        ("vwsubu.wv v8, v4, v6", 0xDA43_2457),
        ("vwsubu.wx v8, v4, x10", 0xDA45_6457),
        ("vwsub.vv v8, v4, v6", 0xCE43_2457),
        ("vwsub.vx v8, v4, x10", 0xCE45_6457),
        ("vwsub.wv v8, v4, v6", 0xDE43_2457),
        ("vwsub.wx v8, v4, x10", 0xDE45_6457),
        // Section 30.11.10 & 30.11.13: Widening mul & macc (MACC operand order: vd, vs1/rs1, vs2)
        ("vwmulu.vv v8, v4, v6", 0xE243_2457),
        ("vwmulu.vx v8, v4, x10", 0xE245_6457),
        ("vwmulsu.vv v8, v4, v6", 0xEA43_2457),
        ("vwmulsu.vx v8, v4, x10", 0xEA45_6457),
        ("vwmul.vv v8, v4, v6", 0xEE43_2457),
        ("vwmul.vx v8, v4, x10", 0xEE45_6457),
        ("vwmaccu.vv v8, v6, v4", 0xF243_2457),
        ("vwmaccu.vx v8, x10, v4", 0xF245_6457),
        ("vwmacc.vv v8, v6, v4", 0xF643_2457),
        ("vwmacc.vx v8, x10, v4", 0xF645_6457),
        ("vwmaccus.vx v8, x10, v4", 0xFA45_6457),
        ("vwmaccsu.vv v8, v6, v4", 0xFE43_2457),
        ("vwmaccsu.vx v8, x10, v4", 0xFE45_6457),
        // Section 30.11.7 & 30.12.5: Narrowing shifts & fixed-point clips
        ("vnsrl.wv v4, v8, v6", 0xB283_0257),
        ("vnsrl.wx v4, v8, x10", 0xB285_4257),
        ("vnsrl.wi v4, v8, 17", 0xB288_B257),
        ("vnsra.wv v4, v8, v6", 0xB683_0257),
        ("vnsra.wx v4, v8, x10", 0xB685_4257),
        ("vnsra.wi v4, v8, 17", 0xB688_B257),
        ("vnclipu.wv v4, v8, v6", 0xBA83_0257),
        ("vnclipu.wx v4, v8, x10", 0xBA85_4257),
        ("vnclipu.wi v4, v8, 17", 0xBA88_B257),
        ("vnclip.wv v4, v8, v6", 0xBE83_0257),
        ("vnclip.wx v4, v8, x10", 0xBE85_4257),
        ("vnclip.wi v4, v8, 17", 0xBE88_B257),
        // Section 30.14.2: Widening integer sum reductions (OPIVV funct3 = 0)
        ("vwredsumu.vs v8, v4, v6", 0xC243_0457),
        ("vwredsum.vs v8, v4, v6, v0.t", 0xC443_0457),
        // Section 30.7.7 & 30.8.1: Fault-only-first unit-stride & segment loads (lumop = 16)
        ("vle8ff.v v4, (x10)", 0x0305_0207),
        ("vle16ff.v v4, (x10)", 0x0305_5207),
        ("vle32ff.v v4, (x10)", 0x0305_6207),
        ("vle64ff.v v4, (x10), v0.t", 0x0105_7207),
        ("vlseg2e8ff.v v4, (x10)", 0x2305_0207),
        ("vlseg8e64ff.v v8, (x10)", 0xE305_7407),
        // High-NF e64 segment loads/stores
        ("vlseg5e64.v v8, (x10)", 0x8205_7407),
        ("vsseg8e64.v v8, (x10)", 0xE205_7427),
        ("vlsseg5e64.v v8, (x10), x11", 0x8AB5_7407),
        ("vssseg8e64.v v8, (x10), x11", 0xEAB5_7427),
    ];
    for (src, expected) in anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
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

#[test]
fn vector_ch30_all_101_floating_point_encodings_and_legality_guards_match_spec() {
    let anchors: &[(&str, u32)] = &[
        ("vfadd.vf v8, v4, fa0", 0x0245_5457),
        ("vfadd.vv v8, v4, v6", 0x0243_1457),
        ("vfsub.vf v8, v4, fa0", 0x0A45_5457),
        ("vfsub.vv v8, v4, v6", 0x0A43_1457),
        ("vfrsub.vf v8, v4, fa0", 0x9E45_5457),
        ("vfdiv.vf v8, v4, fa0", 0x8245_5457),
        ("vfdiv.vv v8, v4, v6", 0x8243_1457),
        ("vfrdiv.vf v8, v4, fa0", 0x8645_5457),
        ("vfmul.vf v8, v4, fa0", 0x9245_5457),
        ("vfmul.vv v8, v4, v6", 0x9243_1457),
        ("vfmin.vf v8, v4, fa0", 0x1245_5457),
        ("vfmin.vv v8, v4, v6", 0x1243_1457),
        ("vfmax.vf v8, v4, fa0", 0x1A45_5457),
        ("vfmax.vv v8, v4, v6", 0x1A43_1457),
        ("vfmacc.vf v8, fa0, v4", 0xB245_5457),
        ("vfmacc.vv v8, v6, v4", 0xB243_1457),
        ("vfmadd.vf v8, fa0, v4", 0xA245_5457),
        ("vfmadd.vv v8, v6, v4", 0xA243_1457),
        ("vfmsac.vf v8, fa0, v4", 0xBA45_5457),
        ("vfmsac.vv v8, v6, v4", 0xBA43_1457),
        ("vfmsub.vf v8, fa0, v4", 0xAA45_5457),
        ("vfmsub.vv v8, v6, v4", 0xAA43_1457),
        ("vfnmacc.vf v8, fa0, v4", 0xB645_5457),
        ("vfnmacc.vv v8, v6, v4", 0xB643_1457),
        ("vfnmadd.vf v8, fa0, v4", 0xA645_5457),
        ("vfnmadd.vv v8, v6, v4", 0xA643_1457),
        ("vfnmsac.vf v8, fa0, v4", 0xBE45_5457),
        ("vfnmsac.vv v8, v6, v4", 0xBE43_1457),
        ("vfnmsub.vf v8, fa0, v4", 0xAE45_5457),
        ("vfnmsub.vv v8, v6, v4", 0xAE43_1457),
        ("vfclass.v v8, v4", 0x4E48_1457),
        ("vfsqrt.v v8, v4", 0x4E40_1457),
        ("vfrec7.v v8, v4", 0x4E42_9457),
        ("vfrsqrt7.v v8, v4", 0x4E42_1457),
        ("vfsgnj.vf v8, v4, fa0", 0x2245_5457),
        ("vfsgnj.vv v8, v4, v6", 0x2243_1457),
        ("vfsgnjn.vf v8, v4, fa0", 0x2645_5457),
        ("vfsgnjn.vv v8, v4, v6", 0x2643_1457),
        ("vfsgnjx.vf v8, v4, fa0", 0x2A45_5457),
        ("vfsgnjx.vv v8, v4, v6", 0x2A43_1457),
        ("vmfeq.vf v8, v4, fa0", 0x6245_5457),
        ("vmfeq.vv v0, v4, v6, v0.t", 0x6043_1057),
        ("vmfne.vf v8, v4, fa0", 0x7245_5457),
        ("vmfne.vv v8, v4, v6", 0x7243_1457),
        ("vmfle.vf v8, v4, fa0", 0x6645_5457),
        ("vmfle.vv v8, v4, v6", 0x6643_1457),
        ("vmflt.vf v8, v4, fa0", 0x6E45_5457),
        ("vmflt.vv v8, v4, v6", 0x6E43_1457),
        ("vmfge.vf v0, v4, fa0, v0.t", 0x7C45_5057),
        ("vmfgt.vf v8, v4, fa0", 0x7645_5457),
        ("vfmerge.vfm v8, v4, fa0, v0", 0x5C45_5457),
        ("vfmv.f.s fa0, v4", 0x4240_1557),
        ("vfmv.s.f v8, fa0", 0x4205_5457),
        ("vfmv.v.f v8, fa0", 0x5E05_5457),
        ("vfslide1down.vf v8, v4, fa0", 0x3E45_5457),
        ("vfslide1up.vf v8, v4, fa0", 0x3A45_5457),
        ("vfredmax.vs v8, v4, v6", 0x1E43_1457),
        ("vfredmin.vs v8, v4, v6", 0x1643_1457),
        ("vfredosum.vs v8, v4, v6", 0x0E43_1457),
        ("vfredusum.vs v8, v4, v6", 0x0643_1457),
        ("vfcvt.f.x.v v8, v4", 0x4A41_9457),
        ("vfcvt.f.xu.v v8, v4", 0x4A41_1457),
        ("vfcvt.rtz.x.f.v v8, v4", 0x4A43_9457),
        ("vfcvt.rtz.xu.f.v v8, v4", 0x4A43_1457),
        ("vfcvt.x.f.v v8, v4", 0x4A40_9457),
        ("vfcvt.xu.f.v v8, v4", 0x4A40_1457),
        ("vfncvt.f.f.w v8, v4", 0x4A4A_1457),
        ("vfncvt.f.x.w v8, v4", 0x4A49_9457),
        ("vfncvt.f.xu.w v8, v4", 0x4A49_1457),
        ("vfncvt.rod.f.f.w v8, v4", 0x4A4A_9457),
        ("vfncvt.rtz.x.f.w v8, v4", 0x4A4B_9457),
        ("vfncvt.rtz.xu.f.w v8, v4", 0x4A4B_1457),
        ("vfncvt.x.f.w v8, v4", 0x4A48_9457),
        ("vfncvt.xu.f.w v8, v4", 0x4A48_1457),
        ("vfwcvt.f.f.v v8, v4", 0x4A46_1457),
        ("vfwcvt.f.x.v v8, v4", 0x4A45_9457),
        ("vfwcvt.f.xu.v v8, v4", 0x4A45_1457),
        ("vfwcvt.rtz.x.f.v v8, v4", 0x4A47_9457),
        ("vfwcvt.rtz.xu.f.v v8, v4", 0x4A47_1457),
        ("vfwcvt.x.f.v v8, v4", 0x4A44_9457),
        ("vfwcvt.xu.f.v v8, v4", 0x4A44_1457),
        ("vfwadd.vf v8, v4, fa0", 0xC245_5457),
        ("vfwadd.vv v8, v4, v6", 0xC243_1457),
        ("vfwadd.wf v8, v8, fa0", 0xD285_5457),
        ("vfwadd.wv v8, v8, v6", 0xD283_1457),
        ("vfwsub.vf v8, v4, fa0", 0xCA45_5457),
        ("vfwsub.vv v8, v4, v6", 0xCA43_1457),
        ("vfwsub.wf v8, v4, fa0", 0xDA45_5457),
        ("vfwsub.wv v8, v4, v6", 0xDA43_1457),
        ("vfwmul.vf v8, v4, fa0", 0xE245_5457),
        ("vfwmul.vv v8, v4, v6", 0xE243_1457),
        ("vfwmacc.vf v8, fa0, v4", 0xF245_5457),
        ("vfwmacc.vv v8, v6, v4", 0xF243_1457),
        ("vfwmsac.vf v8, fa0, v4", 0xFA45_5457),
        ("vfwmsac.vv v8, v6, v4", 0xFA43_1457),
        ("vfwnmacc.vf v8, fa0, v4", 0xF645_5457),
        ("vfwnmacc.vv v8, v6, v4", 0xF643_1457),
        ("vfwnmsac.vf v8, fa0, v4", 0xFE45_5457),
        ("vfwnmsac.vv v8, v6, v4", 0xFE43_1457),
        ("vfwredosum.vs v8, v4, v6", 0xCE43_1457),
        ("vfwredusum.vs v8, v4, v6", 0xC643_1457),
    ];
    assert_eq!(anchors.len(), 101);
    for (src, expected) in anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
    }

    for invalid_src in [
        "vfadd.vv v0, v4, v6, v0.t",
        "vfadd.vf v8, v4, a0",
        "vfadd.vf v8, v4, fp",
        "vfadd.vf v8, v4, v6",
        "vfmacc.vf v8, a0, v4",
        "vfmerge.vfm v0, v4, fa0, v0",
        "vfmerge.vfm v8, v4, a0, v0",
        "vfmv.v.f v8, fa0, v0.t",
        "vfmv.f.s a0, v4",
        "vfmv.s.f fa0, fa1",
        "vfslide1up.vf v8, v8, fa0",
        "vfwadd.vv v8, v8, v6",
        "vfwadd.wv v8, v4, v8",
        "vfwcvt.f.f.v v8, v8",
        "vfwmacc.vv v8, v8, v4",
        "vfwmacc.vf v8, fa0, v8",
        "vfsqrt.v v0, v4, v0.t",
    ] {
        assert!(encode_one(invalid_src).is_err(), "expected error on '{invalid_src}'");
    }
}

#[test]
fn vector_rv32_rejects_eew64_indexed_memory_and_accepts_legal_rv32v_forms() {
    let mut rejected_ei64 = vec![
        "vluxei64.v v8, (a0), v4".to_string(),
        "vloxei64.v v8, (a0), v4".to_string(),
        "vsuxei64.v v8, (a0), v4".to_string(),
        "vsoxei64.v v8, (a0), v4".to_string(),
    ];
    for nf in 2..=8 {
        for pfx in ["vluxseg", "vloxseg", "vsuxseg", "vsoxseg"] {
            rejected_ei64.push(format!("{pfx}{nf}ei64.v v8, (a0), v4"));
        }
    }
    assert_eq!(rejected_ei64.len(), 32);

    for src in &rejected_ei64 {
        let mut cfg32 = CodeGenConfiguration::default();
        cfg32.set_build_target(4);
        assert!(
            Instruction::from_string(src, &mut cfg32).is_err(),
            "expected RV32 rejection for EEW=64 indexed vector instruction '{src}'"
        );
        let mut cfg64 = CodeGenConfiguration::default();
        cfg64.set_build_target(8);
        assert!(
            Instruction::from_string(src, &mut cfg64).is_ok(),
            "expected RV64 acceptance for '{src}'"
        );
    }

    // Legal RV32V 64-bit data/strided/whole-register/ff loads & stores and <=32-bit indexed forms assemble into ELF32
    let legal_rv32v = ".text\n\
        _start:\n\
        vsetvli a1, a0, e64, m1, ta, ma\n\
        vle64.v v8, (a0)\n\
        vle64ff.v v8, (a0)\n\
        vse64.v v8, (a0)\n\
        vlse64.v v8, (a0), a2\n\
        vsse64.v v8, (a0), a2\n\
        vl1re64.v v8, (a0)\n\
        vlseg2e64.v v8, (a0)\n\
        vluxei32.v v8, (a0), v4\n\
        vsoxei32.v v8, (a0), v4\n\
        vrgatherei16.vv v8, v4, v2\n\
        vclmul.vx v8, v4, a1\n\
        vfwmaccbf16.vf v12, fa0, v4\n";
    let mut cfg32 = CodeGenConfiguration::default();
    cfg32.set_build_target(4);
    let mut prog = parse_asm(legal_rv32v, &mut cfg32).expect("legal RV32V program should parse");
    prog.second_round(&mut cfg32).expect("RV32V second round");
    prog.third_round().expect("RV32V third round");
    let elf32 = prog.generate_binary(&mut cfg32).expect("RV32V static ELF32 should generate");
    assert_eq!(&elf32[0..4], b"\x7fELF");
    assert_eq!(elf32[4], 1, "expected ELFCLASS32");
}

#[test]
fn vector_ch30_pseudoinstructions_and_aliases_match_binutils_and_reject_invalid_forms() {
    let single_word_anchors: &[(&str, u32)] = &[
        // Whole-register & mask memory aliases
        ("vl1r.v v8, (a0)", 0x0285_0407),
        ("vl2r.v v8, (a0)", 0x2285_0407),
        ("vl4r.v v8, (a0)", 0x6285_0407),
        ("vl8r.v v8, (a0)", 0xE285_0407),
        ("vle1.v v8, (a0)", 0x02B5_0407),
        ("vse1.v v8, (a0)", 0x02B5_0427),
        // Integer unary & width-conversion pseudos
        ("vneg.v v8, v16", 0x0F00_4457),
        ("vneg.v v8, v16, v0.t", 0x0D00_4457),
        ("vnot.v v8, v16", 0x2F0F_B457),
        ("vnot.v v8, v16, v0.t", 0x2D0F_B457),
        ("vwcvt.x.x.v v8, v16", 0xC700_6457),
        ("vwcvt.x.x.v v8, v16, v0.t", 0xC500_6457),
        ("vwcvtu.x.x.v v8, v16", 0xC300_6457),
        ("vwcvtu.x.x.v v8, v16, v0.t", 0xC100_6457),
        ("vncvt.x.x.w v8, v16", 0xB300_4457),
        ("vncvt.x.x.w v8, v16, v0.t", 0xB100_4457),
        // Swapped .vv integer & FP comparisons
        ("vmsgt.vv v8, v16, v20", 0x6F48_0457),
        ("vmsgt.vv v0, v16, v20, v0.t", 0x6D48_0057),
        ("vmsgtu.vv v8, v16, v20", 0x6B48_0457),
        ("vmsge.vv v8, v16, v20", 0x7748_0457),
        ("vmsgeu.vv v8, v16, v20, v0.t", 0x7148_0457),
        ("vmfgt.vv v8, v16, v20", 0x6F48_1457),
        ("vmfgt.vv v0, v16, v20, v0.t", 0x6D48_1057),
        ("vmfge.vv v8, v16, v20", 0x6748_1457),
        ("vmfge.vv v8, v16, v20, v0.t", 0x6548_1457),
        // Decremented-immediate .vi comparisons ([-15, 16] incl. imm=0 unsigned idiom)
        ("vmslt.vi v8, v16, 5", 0x7702_3457),
        ("vmslt.vi v8, v16, -15", 0x7708_3457),
        ("vmslt.vi v8, v16, 16", 0x7707_B457),
        ("vmsltu.vi v8, v16, 0", 0x6708_0457),
        ("vmsltu.vi v8, v16, 1", 0x7300_3457),
        ("vmsltu.vi v8, v16, 16", 0x7307_B457),
        ("vmsltu.vi v8, v16, -15", 0x7308_3457),
        ("vmsge.vi v8, v16, 5", 0x7F02_3457),
        ("vmsge.vi v8, v16, -15", 0x7F08_3457),
        ("vmsge.vi v8, v16, 16", 0x7F07_B457),
        ("vmsgeu.vi v8, v16, 0", 0x6308_0457),
        ("vmsgeu.vi v8, v16, 1", 0x7B00_3457),
        ("vmsgeu.vi v8, v16, 16", 0x7B07_B457),
        ("vmsgeu.vi v8, v16, -15", 0x7B08_3457),
        // FP sign, estimate & reduction pseudos/aliases
        ("vfneg.v v8, v16", 0x2708_1457),
        ("vfneg.v v8, v16, v0.t", 0x2508_1457),
        ("vfabs.v v8, v16", 0x2B08_1457),
        ("vfabs.v v8, v16, v0.t", 0x2908_1457),
        ("vfrece7.v v8, v16", 0x4F02_9457),
        ("vfrsqrte7.v v8, v16", 0x4F02_1457),
        ("vfredsum.vs v8, v16, v20", 0x070A_1457),
        ("vfwredsum.vs v8, v16, v20", 0xC70A_1457),
        // Mask pseudos & aliases
        ("vmmv.m v8, v16", 0x6708_2457),
        ("vmcpy.m v8, v16", 0x6708_2457),
        ("vmclr.m v8", 0x6E84_2457),
        ("vmset.m v8", 0x7E84_2457),
        ("vmnot.m v8, v16", 0x7708_2457),
        ("vmandnot.mm v8, v16, v20", 0x630A_2457),
        ("vmornot.mm v8, v16, v20", 0x730A_2457),
        ("vpopc.m a2, v16", 0x4308_2657),
        ("vpopc.m a2, v16, v0.t", 0x4108_2657),
    ];

    for (src, expected) in single_word_anchors {
        let actual = encode_one(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(actual, *expected, "encoding mismatch on '{src}': got 0x{actual:08x}, expected 0x{expected:08x}");
    }

    // Multi-word vmsge{u}.vx expansions + label offset accuracy across 2-word and 4-word sequences
    let words = assemble_text_words(
        "vmsge.vx v8, v16, a1\n\
         vmsgeu.vx v8, v16, a1, v0.t\n\
         vmsge.vx v0, v16, a1, v0.t, v4\n\
         vmsgeu.vx v8, v16, a1, v0.t, v4\n\
         beq a0, a0, target_after\n\
         or a0, x0, x0\n\
         target_after:\n\
         addi a0, x0, 42",
    );
    assert_eq!(
        words,
        vec![
            // vmsge.vx v8, v16, a1
            0x6F05_C457, 0x7684_2457,
            // vmsgeu.vx v8, v16, a1, v0.t
            0x6905_C457, 0x6E80_2457,
            // vmsge.vx v0, v16, a1, v0.t, v4
            0x6F05_C257, 0x6202_2057,
            // vmsgeu.vx v8, v16, a1, v0.t, v4 (4 words)
            0x6B05_C257, 0x6202_2257, 0x6280_2457, 0x6A44_2457,
            // beq a0, a0, +8 -> 0x00a50463, nop, addi a0, x0, 42
            0x00A5_0463, 0x0000_6533, 0x02A0_0513,
        ]
    );

    // Rejections for out-of-range immediates, unaligned whole-reg loads, overlap violations, and illegal vmsge.vx operands
    for bad in [
        "vl2r.v v3, (a0)",
        "vl4r.v v6, (a0)",
        "vl8r.v v12, (a0)",
        "vle1.v v8, (a0), v0.t",
        "vneg.v v0, v16, v0.t",
        "vwcvt.x.x.v v8, v8",
        "vwcvtu.x.x.v v0, v16, v0.t",
        "vmslt.vi v8, v16, -16",
        "vmslt.vi v8, v16, 17",
        "vmsge.vi v8, v16, -16",
        "vmsgeu.vi v8, v16, 17",
        "vmclr.m v8, v0.t",
        "vmmv.m v8, v16, v0.t",
        "vmsge.vx v0, v16, a1, v0.t",
        "vmsge.vx v0, v16, a1, v0.t, v0",
        "vmsge.vx v8, v16, a1, v0.t, v0",
        "vmsge.vx v8, v16, a1, v0.t, v8",
        "vmsge.vx v8, v16, v20",
    ] {
        let mut cfg = CodeGenConfiguration::default();
        let res = Instruction::from_string(bad, &mut cfg).and_then(|ins| {
            let regs = Register::new();
            for i in &ins {
                emit_vector_instruction(i, &regs, 0)?;
            }
            Ok(())
        });
        assert!(res.is_err(), "expected error on invalid vector pseudo '{bad}'");
    }

    // Phase 10 audit checks:
    // 1. Default 1-token / 3-token vtypei shorthand (RVV 1.0 Sec 30.6.1) + parse_vwidth ordering
    assert_eq!(encode_one("vsetvli a2, a1, e32").unwrap(), (0b010000 << 20) | (11 << 15) | (7 << 12) | (12 << 7) | 0x57);
    assert_eq!(encode_one("vsetvli a2, a1, e64, ta, ma").unwrap(), (0b11011000 << 20) | (11 << 15) | (7 << 12) | (12 << 7) | 0x57);
    assert_eq!(encode_one("vsetivli a2, 4, e16").unwrap(), (0b11 << 30) | (0b001000 << 20) | (4 << 15) | (7 << 12) | (12 << 7) | 0x57);
    assert!(matches!(super::vector_pest::parse_vwidth("vl1re16.v"), Some(super::vector_inc::VWidth::E16)));
    assert!(matches!(super::vector_pest::parse_vwidth("vl8re32.v"), Some(super::vector_inc::VWidth::E32)));
    assert!(matches!(super::vector_pest::parse_vwidth("vlseg8e64.v"), Some(super::vector_inc::VWidth::E64)));
    assert!(matches!(super::vector_pest::parse_vwidth("vl1r.v"), Some(super::vector_inc::VWidth::E8)));

    // 2. Legal narrowing vfncvtbf16.f.f.w vd == vs2 must succeed (while widening vfwcvtbf16.f.f.v vd == vs2 fails)
    assert_eq!(encode_one("vfncvtbf16.f.f.w v8, v8").unwrap(), (0x12 << 26) | (1 << 25) | (8 << 20) | (29 << 15) | (1 << 12) | (8 << 7) | 0x57);

    // 3. RVV 1.0 overlap rejections & indexed load/store x-register rejection
    for bad_rvv in [
        "vfwcvtbf16.f.f.v v8, v8",
        "vcompress.vm v8, v8, v4",
        "vcompress.vm v8, v4, v8",
        "vmsbf.m v8, v8",
        "vmsof.m v8, v8",
        "vmsif.m v8, v8",
        "viota.m v8, v8",
        "vrgather.vv v8, v8, v4",
        "vrgather.vv v8, v4, v8",
        "vrgatherei16.vv v8, v8, v4",
        "vrgatherei16.vv v8, v4, v8",
        "vrgather.vx v8, v8, a1",
        "vrgather.vi v8, v8, 2",
        "vslideup.vx v8, v8, a1",
        "vslideup.vi v8, v8, 1",
        "vslide1up.vx v8, v8, a1",
        "vluxei32.v v8, (a0), x4",
        "vloxseg2ei16.v v8, (a0), x4",
    ] {
        let mut cfg = CodeGenConfiguration::default();
        let res = Instruction::from_string(bad_rvv, &mut cfg).and_then(|ins| {
            let regs = Register::new();
            for i in &ins {
                emit_vector_instruction(i, &regs, 0)?;
            }
            Ok(())
        });
        assert!(res.is_err(), "expected error on illegal RVV form '{bad_rvv}'");
    }
}
