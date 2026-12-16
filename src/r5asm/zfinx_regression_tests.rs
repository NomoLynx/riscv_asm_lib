use super::{assembler::parse_asm, code_gen_config::CodeGenConfiguration};

fn try_assemble(body: &str, target_bytes: u8) -> Result<Vec<u8>, String> {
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
        let off = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
        Ok(elf[off..off + sz].to_vec())
    } else {
        let ph = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(elf[ph + 4..ph + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[ph + 16..ph + 20].try_into().unwrap()) as usize;
        Ok(elf[off..off + sz].to_vec())
    }
}

fn word(body: &str, target_bytes: u8) -> u32 {
    let text = try_assemble(body, target_bytes)
        .unwrap_or_else(|e| panic!("expected `{body}` at target={target_bytes} to assemble: {e}"));
    u32::from_le_bytes(text[0..4].try_into().unwrap())
}

#[test]
fn zfinx_zdinx_zhinx_and_zhinxmin_valid_encodings_assemble_cleanly() {
    // RV32 Zfinx + Zdinx + Zhinx: odd single-width GPRs allowed alongside even .d GPR pairs
    assert_eq!(
        word(".option arch, +zfinx\nfadd.s x21, x9, x13, rne", 4),
        (13 << 20) | (9 << 15) | (21 << 7) | 0x53
    );
    assert_eq!(
        word(".option arch, +zdinx\nfmadd.d x20, x8, x12, x16, rtz", 4),
        (16 << 27) | (1 << 25) | (12 << 20) | (8 << 15) | (1 << 12) | (20 << 7) | 0x43
    );
    // Mixed-width RV32 Zdinx: odd integer destination x11 on feq.d / fcvt.w.d, odd source x11 on fcvt.d.w
    assert_eq!(
        word(".option arch, +zdinx\nfeq.d x11, x8, x12", 4),
        (0x51 << 25) | (12 << 20) | (8 << 15) | (2 << 12) | (11 << 7) | 0x53
    );
    assert_eq!(
        word(".option arch, +zdinx\nfcvt.w.d x11, x8, rtz", 4),
        (0x61 << 25) | (8 << 15) | (1 << 12) | (11 << 7) | 0x53
    );
    assert_eq!(
        word(".option arch, +zdinx\nfcvt.d.w x20, x11, rne", 4),
        (0x69 << 25) | (11 << 15) | (20 << 7) | 0x53
    );
    // Minimal Zhinxmin conversions succeed without full Zhinx
    assert_eq!(
        word(".option arch, +zhinxmin\nfcvt.s.h x21, x9, rne", 4),
        (0x20 << 25) | (2 << 20) | (9 << 15) | (21 << 7) | 0x53
    );
    assert_eq!(
        word(".option arch, +zdinx, +zhinxmin\nfcvt.h.d x11, x8, rmm", 4),
        (0x22 << 25) | (1 << 20) | (8 << 15) | (4 << 12) | (11 << 7) | 0x53
    );
    // RV64 Zdinx allows odd x-registers because XLEN == 64 (single register holds 64-bit .d)
    assert_eq!(
        word(".option arch, +zdinx\nfadd.d x21, x9, x13, rdn", 8),
        (0x01 << 25) | (13 << 20) | (9 << 15) | (2 << 12) | (21 << 7) | 0x53
    );
    assert_eq!(
        word(".option arch, +zhinx\nfcvt.l.h x11, x9, rtz", 8),
        (0x62 << 25) | (2 << 20) | (9 << 15) | (1 << 12) | (11 << 7) | 0x53
    );
}

#[test]
fn zfinx_rejects_fregs_loads_odd_rv32_pairs_zhinxmin_arith_and_rv32_long_convs() {
    for (body, target_bytes) in [
        // Floating-point registers forbidden in Z*inx mode
        (".option arch, +zfinx\nfadd.s f20, x8, x12, rne", 4u8),
        (".option arch, +zfinx\nfadd.s x20, fa0, x12, rne", 8),
        (".option arch, +zdinx\nfmadd.d x20, x8, x12, ft0, rne", 8),
        // FP loads/stores and fmv.x.* / fmv.*.x forbidden in Z*inx mode
        (".option arch, +zfinx\nflw x8, 0(x10)", 4),
        (".option arch, +zfinx\nfsw x8, 0(x10)", 4),
        (".option arch, +zfinx\nfmv.x.w x8, x9", 4),
        (".option arch, +zfinx\nfmv.w.x x8, x9", 4),
        (".option arch, +zhinx\nflh x8, 0(x10)", 8),
        (".option arch, +zhinx\nfmv.x.h x8, x9", 8),
        // RV32 Zdinx odd register pairs rejected across rd, rs1, rs2, rs3
        (".option arch, +zdinx\nfadd.d x21, x8, x12, rne", 4),
        (".option arch, +zdinx\nfadd.d x20, x9, x12, rne", 4),
        (".option arch, +zdinx\nfadd.d x20, x8, x13, rne", 4),
        (".option arch, +zdinx\nfmadd.d x20, x8, x12, x17, rne", 4),
        (".option arch, +zdinx\nfeq.d x10, x9, x12", 4),
        (".option arch, +zdinx\nfcvt.w.d x10, x9, rtz", 4),
        (".option arch, +zdinx\nfcvt.d.w x21, x10, rne", 4),
        (".option arch, +zdinx, +zhinxmin\nfcvt.d.h x21, x9", 4),
        (".option arch, +zdinx, +zhinxmin\nfcvt.h.d x9, x21, rne", 4),
        // Missing Zdinx / Zhinx sub-extension in Z*inx mode
        (".option arch, +zfinx\nfadd.d x20, x8, x12, rne", 8),
        (".option arch, +zfinx\nfadd.h x20, x8, x12, rne", 8),
        (".option arch, +zhinxmin\nfadd.h x20, x8, x12, rne", 4),
        (".option arch, +zhinxmin\nfcvt.w.h x10, x8, rtz", 4),
        (".option arch, +zhinxmin\nfcvt.d.h x20, x8", 8),
        (".option arch, +zdinx\nfadd.q x20, x8, x12, rne", 8),
        // RV64-only .l / .lu conversions rejected on RV32
        ("fcvt.l.s f10, f8, rtz", 4),
        ("fcvt.lu.s f10, f8, rtz", 4),
        ("fcvt.s.l f10, x8, rne", 4),
        ("fcvt.l.d f10, f8, rtz", 4),
        ("fcvt.d.lu f10, x8, rne", 4),
        ("fcvt.l.h x10, x8, rtz", 4),
        ("fcvt.h.lu x10, x8, rne", 4),
        ("fmv.x.d x10, f8", 4),
    ] {
        assert!(
            try_assemble(body, target_bytes).is_err(),
            "`{body}` at target={target_bytes} must be rejected"
        );
    }
}

#[test]
fn literal_auipc_and_base_integer_xlen_shift_bounds_are_exact() {
    // Plain literal `auipc rd, uimm20` must encode exact uimm20 regardless of instruction PC
    let text32 = try_assemble("or x0, x0, x0\nauipc x30, 0\nauipc x30, 0x80000\nauipc x30, 0xfffff", 4).unwrap();
    let words32: Vec<u32> = text32.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(words32, vec![0x0000_6033, 0x0000_0f17, 0x8000_0f17, 0xffff_ff17]);

    let text64 = try_assemble("or x0, x0, x0\nauipc x30, 0\nauipc x30, 0x7ffff\nauipc x30, 0xfffff", 8).unwrap();
    let words64: Vec<u32> = text64.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(words64, vec![0x0000_6033, 0x0000_0f17, 0x7fff_ff17, 0xffff_ff17]);

    // RV64 6-bit shifts (32..63) and 5-bit word shifts (0..31) succeed on RV64
    assert_eq!(word("slli x30, x28, 63", 8), (63 << 20) | (28 << 15) | (1 << 12) | (30 << 7) | 0x13);
    assert_eq!(word("srli x30, x28, 63", 8), (63 << 20) | (28 << 15) | (5 << 12) | (30 << 7) | 0x13);
    assert_eq!(word("srai x30, x28, 63", 8), (0x43f << 20) | (28 << 15) | (5 << 12) | (30 << 7) | 0x13);
    assert_eq!(word("slliw x30, x28, 31", 8), (31 << 20) | (28 << 15) | (1 << 12) | (30 << 7) | 0x1b);
    assert_eq!(word("srliw x30, x28, 31", 8), (31 << 20) | (28 << 15) | (5 << 12) | (30 << 7) | 0x1b);
    assert_eq!(word("sraiw x30, x28, 31", 8), (0x41f << 20) | (28 << 15) | (5 << 12) | (30 << 7) | 0x1b);

    // Preserve clang/legacy pre-encoded srai (0x400 | shamt) and masked srliw on RV64
    assert_eq!(word("srai x18, x18, 1080", 8), (0x438 << 20) | (18 << 15) | (5 << 12) | (18 << 7) | 0x13);
    assert_eq!(word("srliw x30, x5, 0xff", 8), (31 << 20) | (5 << 15) | (5 << 12) | (30 << 7) | 0x1b);

    // Out-of-range RV32 shifts and RV64I/RV64M-only instructions on RV32 must fail
    for (bad, target_bytes) in [
        ("slli x30, x28, 32", 4u8),
        ("srli x30, x28, 32", 4),
        ("srai x30, x28, 32", 4),
        ("slli x30, x28, -1", 4),
        ("lwu x30, 0(x28)", 4),
        ("addiw x30, x28, 1", 4),
        ("slliw x30, x28, 1", 4),
        ("srliw x30, x28, 1", 4),
        ("sraiw x30, x28, 1", 4),
        ("addw x30, x28, x29", 4),
        ("subw x30, x28, x29", 4),
        ("sllw x30, x28, x29", 4),
        ("srlw x30, x28, x29", 4),
        ("sraw x30, x28, x29", 4),
        ("mulw x30, x28, x29", 4),
        ("divw x30, x28, x29", 4),
        ("divuw x30, x28, x29", 4),
        ("remw x30, x28, x29", 4),
        ("remuw x30, x28, x29", 4),
    ] {
        assert!(
            try_assemble(bad, target_bytes).is_err(),
            "`{bad}` at target={target_bytes} must be rejected"
        );
    }
}

#[test]
fn audit_phase10_zfinx_zfa_csrs_far_jumps_and_immediate_legality() {
    // 1. Zfinx + Zfa legality: reject f-regs and fmvh/fmvp under +zfinx, accept x-regs & enforce RV32 Zdinx even pairs
    for (bad_zfa, width) in [
        (".option arch, +zfinx\nfli.s f1, 1.0", 4u8),
        (".option arch, +zdinx\nfminm.d f1, f2, f3", 8),
        (".option arch, +zdinx\nfround.d f2, f4", 8),
        (".option arch, +zdinx\nfcvtmod.w.d a0, f4, rtz", 8),
        (".option arch, +zdinx\nfleq.d a0, f2, f4", 8),
        (".option arch, +zdinx\nfmvh.x.d a0, x8", 4),
        (".option arch, +zdinx\nfmvp.d.x x8, a0, a1", 4),
        (".option arch, +zfinx\nfli.d x8, 1.0", 8),
        (".option arch, +zdinx\nfli.d x9, 1.0", 4),
        (".option arch, +zdinx\nfminm.d x8, x9, x12", 4),
        (".option arch, +zdinx\nfcvtmod.w.d a0, x9, rtz", 4),
        (".option arch, +zdinx\nfleq.d a0, x8, x11", 4),
    ] {
        assert!(
            try_assemble(bad_zfa, width).is_err(),
            "expected Zfinx+Zfa error on `{bad_zfa}` (width={width})"
        );
    }
    assert_eq!(word(".option arch, +zfinx\nfli.s x20, 1.0", 4), 0xF018_0A53);
    assert_eq!(word(".option arch, +zdinx\nfli.d x20, 1.0", 4), 0xF218_0A53);
    assert_eq!(word(".option arch, +zdinx\nfcvtmod.w.d a2, x8, rtz", 4), 0xC284_1653);

    // 2. Zihpm (hpmcounter3..31[h]) and Zkr (seed = 0x015) CSR encodings
    assert_eq!(word("csrrs a0, hpmcounter3, x0", 8), (0xC03 << 20) | (2 << 12) | (10 << 7) | 0x73);
    assert_eq!(word("csrrs a0, hpmcounter31, x0", 8), (0xC1F << 20) | (2 << 12) | (10 << 7) | 0x73);
    assert_eq!(word("csrrs a0, hpmcounter3h, x0", 4), (0xC83 << 20) | (2 << 12) | (10 << 7) | 0x73);
    assert_eq!(word("csrrs a0, hpmcounter31h, x0", 4), (0xC9F << 20) | (2 << 12) | (10 << 7) | 0x73);
    assert_eq!(word("csrrw a0, seed, x0", 8), (0x015 << 20) | (1 << 12) | (10 << 7) | 0x73);

    // 3. Long-range (> ±1 MiB) literal j / call / tail and multi-%pcrel_hi symbolic jumps
    let far_lit = try_assemble("j 0x100000\ncall 0x100800\ntail -1048580", 8).unwrap();
    let far_words: Vec<u32> = far_lit.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(
        far_words,
        vec![
            // j +0x100000 -> auipc t0(x5), 0x100; jalr x0, t0, 0
            0x0010_0297, 0x0002_8067,
            // call +0x100800 -> auipc ra(x1), 0x101; jalr ra, ra, -2048
            0x0010_1097, 0x8000_80E7,
            // tail -1048580 (-0x100004) -> auipc t1(x6), 0xfff00; jalr x0, t1, -4
            0xFFF0_0317, 0xFFC3_0067,
        ]
    );

    // Multi-%pcrel_hi pairs across a >1 MiB .align 21 (2 MiB VA boundary: 0x81001000 -> 0x81200000) gap:
    // every pair must resolve against its own auipc PC, and .align must emit exact padding bytes in .text!
    let far_sym = try_assemble(
        "jal zero, far_a\n\
         call far_b\n\
         tail far_a\n\
         .align 21\n\
         far_a:\n\
         or x0, x0, x0\n\
         far_b:\n\
         ret",
        8,
    )
    .unwrap();
    let sym_w: Vec<u32> = far_sym[0..24].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    // Pair 1 at VA=0x81001000 -> far_a at VA=0x81200000 (delta=0x1ff000): auipc t0, 0x1ff; jalr x0, t0, 0
    assert_eq!(sym_w[0], 0x001F_F297);
    assert_eq!(sym_w[1], 0x0002_8067);
    // Pair 2 at VA=0x81001008 -> far_b at VA=0x81200004 (delta=0x1feffc): auipc ra, 0x1ff; jalr ra, ra, -4
    assert_eq!(sym_w[2], 0x001F_F097);
    assert_eq!(sym_w[3], 0xFFC0_80E7);
    // Pair 3 at VA=0x81001010 -> far_a at VA=0x81200000 (delta=0x1feff0): auipc t1, 0x1ff; jalr x0, t1, -16
    assert_eq!(sym_w[4], 0x001F_F317);
    assert_eq!(sym_w[5], 0xFF03_0067);
    // Verify .text padding placed far_a (or x0,x0,x0 = 0x00006033) at +0x1ff000 and far_b (ret = 0x00008067) at +0x1ff004
    assert_eq!(far_sym.len(), 0x1ff008);
    assert_eq!(u32::from_le_bytes(far_sym[0x1ff000..0x1ff004].try_into().unwrap()), 0x0000_6033);
    assert_eq!(u32::from_le_bytes(far_sym[0x1ff004..0x1ff008].try_into().unwrap()), 0x0000_8067);

    // 4. Immediate range, alignment, and symbol-memory scratch x0 rejections
    for (bad_imm, width) in [
        ("addi x1, x2, 2048", 8u8),
        ("addi x1, x2, -2049", 8),
        ("lw x1, 2048(x2)", 8),
        ("sw x1, 2048(x2)", 8),
        ("sw x1, -2049(x2)", 8),
        ("lui x1, 0x100000", 8),
        ("lui x1, -524289", 8),
        ("beq x1, x2, 3", 8),
        ("beq x1, x2, 4096", 8),
        ("beq x1, x2, -4098", 8),
        ("jal x1, 3", 8),
        ("jal x1, 1048576", 8),
        ("jal x1, -1048578", 8),
        ("slli x1, x2, 64", 8),
        ("srli x1, x2, 64", 8),
        ("srai x1, x2, 64", 8),
        ("lw x0, sym_var", 8),
        ("flw f1, sym_var, x0", 8),
        ("fsw f1, sym_var, zero", 8),
        ("fsd f1, sym_var, x0", 8),
    ] {
        let res = try_assemble(bad_imm, width);
        assert!(
            res.is_err(),
            "expected immediate/scratch rejection on `{bad_imm}`, got {res:02x?}"
        );
    }
}
