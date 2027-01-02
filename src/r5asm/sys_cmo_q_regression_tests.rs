use super::{assembler::parse_asm, code_gen_config::CodeGenConfiguration};

fn build_elf(src: &str, target: u8) -> Result<Vec<u8>, String> {
    build_elf_with_symbols(src, target, true)
}

fn build_elf_with_symbols(src: &str, target: u8, symbols: bool) -> Result<Vec<u8>, String> {
    let mut cfg = CodeGenConfiguration::default();
    cfg.set_build_target(target);
    cfg.get_linker_config_mut().set_xlen(target * 8);
    cfg.get_linker_config_mut().set_strip_symbols(!symbols);
    let mut program = parse_asm(src, &mut cfg).map_err(|e| format!("{e:?}"))?;
    program.second_round(&mut cfg).map_err(|e| format!("{e:?}"))?;
    program.third_round().map_err(|e| format!("{e:?}"))?;
    program.generate_binary(&mut cfg).map_err(|e| format!("{e:?}"))
}

fn text_words(src: &str, target: u8) -> Vec<u32> {
    let body = format!(".text\n_start:\n{src}\n");
    let elf = build_elf(&body, target).unwrap_or_else(|e| panic!("assemble failed: {e}\n{body}"));
    let phoff = if target == 4 {
        u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize
    } else {
        u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize
    };
    let (file_off, filesz) = if target == 4 {
        (
            u32::from_le_bytes(elf[phoff + 4..phoff + 8].try_into().unwrap()) as usize,
            u32::from_le_bytes(elf[phoff + 16..phoff + 20].try_into().unwrap()) as usize,
        )
    } else {
        (
            u64::from_le_bytes(elf[phoff + 8..phoff + 16].try_into().unwrap()) as usize,
            u64::from_le_bytes(elf[phoff + 32..phoff + 40].try_into().unwrap()) as usize,
        )
    };
    elf[file_off..file_off + filesz]
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

#[test]
fn encodes_zawrs_cmo_and_privileged_system_instructions() {
    let asm = "\
wrs.nto
wrs.sto
cbo.inval (x5)
cbo.clean 0(x6)
cbo.flush (x7)
cbo.zero 0(x28)
prefetch.i 0(x5)
prefetch.r 64(x6)
prefetch.w -64(x7)
ecall
ebreak
mret
sret
mnret
wfi
sfence.vma
t0:
sfence.vma x5
sfence.vma x5, x6
sinval.vma x7, x28
sfence.w.inval
sfence.inval.ir
hfence.vvma
hfence.gvma x5, x6
hinval.vvma x7, x28
hinval.gvma x29, x30
csrrs x5, menvcfg, x0
csrrs x6, senvcfg, x0";
    let words = text_words(asm, 8);
    assert_eq!(
        words,
        vec![
            0x00D0_0073,
            0x01D0_0073,
            (0 << 20) | (5 << 15) | 0x200F,
            (1 << 20) | (6 << 15) | 0x200F,
            (2 << 20) | (7 << 15) | 0x200F,
            (4 << 20) | (28 << 15) | 0x200F,
            (0x000 << 20) | (5 << 15) | 0x6013,
            ((0x040 | 1) << 20) | (6 << 15) | 0x6013,
            ((0xFC0 | 3) << 20) | (7 << 15) | 0x6013,
            0x0000_0073,
            0x0010_0073,
            0x3020_0073,
            0x1020_0073,
            0x7020_0073,
            0x1050_0073,
            0x1200_0073,
            (0x09 << 25) | (5 << 15) | 0x73,
            (0x09 << 25) | (6 << 20) | (5 << 15) | 0x73,
            (0x0B << 25) | (28 << 20) | (7 << 15) | 0x73,
            0x1800_0073,
            0x1810_0073,
            (0x11 << 25) | 0x73,
            (0x31 << 25) | (6 << 20) | (5 << 15) | 0x73,
            (0x13 << 25) | (28 << 20) | (7 << 15) | 0x73,
            (0x33 << 25) | (30 << 20) | (29 << 15) | 0x73,
            (0x30A << 20) | (2 << 12) | (5 << 7) | 0x73,
            (0x10A << 20) | (2 << 12) | (6 << 7) | 0x73,
        ]
    );
}

#[test]
fn encodes_quad_precision_extension_and_pseudos() {
    let asm = "\
flq f8, 16(x5)
fsq f8, -16(x5)
fmadd.q f20, f8, f12, f16, rne
fmsub.q f20, f8, f12, f16, rtz
fnmsub.q f20, f8, f12, f16, rdn
fnmadd.q f20, f8, f12, f16, rup
fadd.q f20, f8, f12, rne
fsub.q f20, f8, f12
fmul.q f20, f8, f12, rmm
fdiv.q f20, f8, f12, dyn
fsqrt.q f20, f8, rne
fsgnj.q f20, f8, f12
fsgnjn.q f20, f8, f12
fsgnjx.q f20, f8, f12
fmv.q f20, f8
fneg.q f20, f8
fabs.q f20, f8
fmin.q f20, f8, f12
fmax.q f20, f8, f12
feq.q x10, f8, f12
flt.q x10, f8, f12
fle.q x10, f8, f12
fclass.q x10, f8
fcvt.s.q f20, f8, rne
fcvt.q.s f20, f8
fcvt.d.q f20, f8, rtz
fcvt.q.d f20, f8
fcvt.w.q x10, f8, rtz
fcvt.wu.q x10, f8, rne
fcvt.l.q x10, f8, rtz
fcvt.lu.q x10, f8, rne
fcvt.q.w f20, x10
fcvt.q.wu f20, x10
fcvt.q.l f20, x10, rne
fcvt.q.lu f20, x10, rtz";
    let words = text_words(asm, 8);
    assert_eq!(words.len(), 35);
    assert_eq!(words[0], (16 << 20) | (5 << 15) | (4 << 12) | (8 << 7) | 0x07);
    assert_eq!(
        words[1],
        ((0xFF0u32 >> 5) << 25) | (8 << 20) | (5 << 15) | (4 << 12) | ((0xFF0u32 & 0x1F) << 7) | 0x27
    );
    assert_eq!(words[2], (16 << 27) | (3 << 25) | (12 << 20) | (8 << 15) | (20 << 7) | 0x43);
    assert_eq!(words[6], (0x03 << 25) | (12 << 20) | (8 << 15) | (20 << 7) | 0x53);
    assert_eq!(words[7], (0x07 << 25) | (12 << 20) | (8 << 15) | (7 << 12) | (20 << 7) | 0x53);
    assert_eq!(words[10], (0x2F << 25) | (8 << 15) | (20 << 7) | 0x53);
    assert_eq!(words[14], (0x13 << 25) | (8 << 20) | (8 << 15) | (20 << 7) | 0x53);
    assert_eq!(words[22], (0x73 << 25) | (8 << 15) | (1 << 12) | (10 << 7) | 0x53);
    assert_eq!(words[24], (0x23 << 25) | (8 << 15) | (20 << 7) | 0x53);
    assert_eq!(words[26], (0x23 << 25) | (1 << 20) | (8 << 15) | (20 << 7) | 0x53);
    assert_eq!(words[29], (0x63 << 25) | (2 << 20) | (8 << 15) | (1 << 12) | (10 << 7) | 0x53);
    assert_eq!(words[34], (0x6B << 25) | (3 << 20) | (10 << 15) | (1 << 12) | (20 << 7) | 0x53);
}

#[test]
fn rejects_invalid_cmo_svinval_and_rv32_quad_64bit_conversions() {
    for bad_rv64 in [
        ".text\n_start:\ncbo.zero 4(x5)\n",
        ".text\n_start:\nprefetch.r 16(x5)\n",
        ".text\n_start:\nprefetch.w 2048(x5)\n",
        ".text\n_start:\nsinval.vma x5\n",
        ".text\n_start:\nfadd.q x20, f8, f12\n",
        ".text\n_start:\nfeq.q f10, f8, f12\n",
    ] {
        assert!(build_elf(bad_rv64, 8).is_err(), "expected failure for:\n{bad_rv64}");
    }
    for bad_rv32 in [
        ".text\n_start:\nfcvt.l.q x10, f8, rtz\n",
        ".text\n_start:\nfcvt.lu.q x10, f8, rtz\n",
        ".text\n_start:\nfcvt.q.l f8, x10, rne\n",
        ".text\n_start:\nfcvt.q.lu f8, x10, rne\n",
    ] {
        assert!(build_elf(bad_rv32, 4).is_err(), "expected RV32 failure for:\n{bad_rv32}");
    }
}

#[test]
fn emits_htif_symtab_only_when_both_tohost_and_fromhost_exist() {
    // Stripped builds still carry the symbol table HTIF hosts need.
    let plain = build_elf_with_symbols(".text\n_start:\naddi a0, zero, 42\necall\n", 8, false).unwrap();
    assert_eq!(u16::from_le_bytes(plain[60..62].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(plain[40..48].try_into().unwrap()), 0);

    let htif_src = "\
.text
_start:
addi a0, zero, 85
ecall
.data
tohost:
.dword 0
fromhost:
.dword 0
";
    let elf64 = build_elf_with_symbols(htif_src, 8, false).unwrap();
    // Sections: [NULL, .text, .data, .shstrtab, .strtab, .symtab] -> shnum = 6, shstrndx = 3
    assert_eq!(u16::from_le_bytes(elf64[60..62].try_into().unwrap()), 6);
    assert_eq!(u16::from_le_bytes(elf64[62..64].try_into().unwrap()), 3);

    let elf32 = build_elf_with_symbols(htif_src, 4, false).unwrap();
    assert_eq!(u16::from_le_bytes(elf32[48..50].try_into().unwrap()), 6);
    assert_eq!(u16::from_le_bytes(elf32[50..52].try_into().unwrap()), 3);
}

#[test]
fn encodes_chapter33_cfi_and_privileged_ch18_hypervisor_sctr_smrnmi() {
    let asm = "\
lpad 0
lpad 0x12345
lpad 0xfffff
sspush x1
sspush t0
sspopchk ra
sspopchk x5
ssrdp a0
ssamoswap.w a0, a1, (a2)
ssamoswap.w.aqrl a0, a1, 0(a2)
ssamoswap.d a0, a1, (a2)
ssamoswap.d.aq a0, a1, (a2)
ssamoswap.d.rl zero, ra, (sp)
sctrclr
hlv.b a0, (a1)
hlv.bu a0, 0(a1)
hlv.h a0, (a1)
hlv.hu a0, (a1)
hlv.w a0, (a1)
hlv.wu a0, (a1)
hlv.d a0, (a1)
hlvx.hu a0, (a1)
hlvx.wu a0, (a1)
hsv.b a0, (a1)
hsv.h a0, 0(a1)
hsv.w a0, (a1)
hsv.d a0, (a1)
csrrs a0, ssp, zero
csrrs a1, hstatus, zero
csrrs a2, vsatp, zero
csrrs a3, hgatp, zero
csrrs a4, mnepc, zero
csrrs a5, mncause, zero
csrrs a6, mnstatus, zero
csrrs a7, mstateen0, zero";
    let words = text_words(asm, 8);
    assert_eq!(
        words,
        vec![
            0x0000_0017,
            0x1234_5017,
            0xFFFF_F017,
            0xCE10_4073,
            0xCE50_4073,
            0xCDC0_C073,
            0xCDC2_C073,
            0xCDC0_4573,
            0x48B6_252F,
            0x4EB6_252F,
            0x48B6_352F,
            0x4CB6_352F,
            0x4A11_302F,
            0x1040_0073,
            0x6005_C573,
            0x6015_C573,
            0x6405_C573,
            0x6415_C573,
            0x6805_C573,
            0x6815_C573,
            0x6C05_C573,
            0x6435_C573,
            0x6835_C573,
            0x62A5_C073,
            0x66A5_C073,
            0x6AA5_C073,
            0x6EA5_C073,
            0x0110_2573,
            0x6000_25F3,
            0x2800_2673,
            0x6800_26F3,
            0x7410_2773,
            0x7420_27F3,
            0x7440_2873,
            0x30C0_28F3,
        ]
    );

    // Verify compressed c.sspush (0x6081) + c.sspopchk (0x6281) emit exact 16-bit halfwords and set EF_RISCV_RVC (bit 0)
    let c_src = ".text\n_start:\nc.sspush x1\nc.sspopchk x5\n";
    let elf64 = build_elf(c_src, 8).unwrap();
    let elf32 = build_elf(c_src, 4).unwrap();
    assert_eq!(u32::from_le_bytes(elf64[48..52].try_into().unwrap()) & 1, 1);
    assert_eq!(u32::from_le_bytes(elf32[36..40].try_into().unwrap()) & 1, 1);
    assert_eq!(text_words("c.sspush ra\nc.sspopchk t0", 8), vec![0x6281_6081]);
    assert_eq!(text_words("c.sspush x1\nc.sspopchk x5", 4), vec![0x6281_6081]);
    assert_eq!(text_words("hlvx.wu a0, (a1)", 4), vec![0x6835_C573]);
}

#[test]
fn rejects_invalid_cfi_and_rv64_only_hypervisor_instructions() {
    for bad_rv64 in [
        ".text\n_start:\nlpad -1\n",
        ".text\n_start:\nlpad 0x100000\n",
        ".text\n_start:\nsspush a0\n",
        ".text\n_start:\nsspopchk a0\n",
        ".text\n_start:\nssrdp zero\n",
        ".text\n_start:\nc.sspush x5\n",
        ".text\n_start:\nc.sspopchk x1\n",
        ".text\n_start:\nssamoswap.w a0, a1, 4(a2)\n",
        ".text\n_start:\nhlv.w a0, 4(a1)\n",
        ".text\n_start:\nhsv.w a0, -4(a1)\n",
    ] {
        assert!(build_elf(bad_rv64, 8).is_err(), "expected failure for:\n{bad_rv64}");
    }
    for bad_rv32 in [
        ".text\n_start:\nssamoswap.d a0, a1, (a2)\n",
        ".text\n_start:\nhlv.wu a0, (a1)\n",
        ".text\n_start:\nhlv.d a0, (a1)\n",
        ".text\n_start:\nhsv.d a0, (a1)\n",
    ] {
        assert!(build_elf(bad_rv32, 4).is_err(), "expected RV32 failure for:\n{bad_rv32}");
    }
}
