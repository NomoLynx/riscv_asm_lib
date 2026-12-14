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
