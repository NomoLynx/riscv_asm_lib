use super::{assembler::parse_asm, code_gen_config::CodeGenConfiguration, instruction::Instruction};

fn assemble(source: &str, width: u8) -> Vec<u8> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(width / 8);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config)
        .expect("crypto source should parse");
    program.second_round(&mut config).expect("second pass");
    program.third_round().expect("third pass");
    program.generate_binary(&mut config).expect("crypto ELF should build")
}

fn first_word(bytes: &[u8]) -> u32 {
    let offset = if bytes[4] == 1 {
        let ph = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
        u32::from_le_bytes(bytes[ph + 4..ph + 8].try_into().unwrap()) as usize
    } else {
        let ph = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
        u64::from_le_bytes(bytes[ph + 8..ph + 16].try_into().unwrap()) as usize
    };
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn crypto_byte_select_encoding_and_range() {
    for (name, base, width) in [
        ("aes32esi", 0x22000033u32, 32),
        ("aes32esmi", 0x26000033, 32),
        ("aes32dsi", 0x2a000033, 32),
        ("aes32dsmi", 0x2e000033, 32),
        ("sm4ed", 0x30000033, 32),
        ("sm4ed", 0x30000033, 64),
        ("sm4ks", 0x34000033, 32),
        ("sm4ks", 0x34000033, 64),
    ] {
        for selector in 0..4 {
            let source = format!("{name} x31, x30, x29, {selector}");
            let bytes = assemble(&source, width);
            assert_eq!(
                first_word(&bytes),
                base | (selector << 30) | (29 << 20) | (30 << 15) | (31 << 7),
                "{source} at RV{width}"
            );
        }
        for selector in [-1, 4] {
            let mut config = CodeGenConfiguration::default();
            config.set_build_target(width / 8);
            assert!(
                Instruction::from_string(&format!("{name} x31, x30, x29, {selector}"), &mut config)
                    .is_err(),
                "{name} {selector} at RV{width}"
            );
        }
    }
}

#[test]
fn crypto_rv32_sha_and_zip_encodings() {
    for (source, expected) in [
        ("sha512sig0h x31, x30, x29", 0x5ddf0fb3u32),
        ("sha512sig0l x31, x30, x29", 0x55df0fb3),
        ("sha512sig1h x31, x30, x29", 0x5fdf0fb3),
        ("sha512sig1l x31, x30, x29", 0x57df0fb3),
        ("sha512sum0r x31, x30, x29", 0x51df0fb3),
        ("sha512sum1r x31, x30, x29", 0x53df0fb3),
        ("zip x31, x30", 0x08ff1f93),
        ("unzip x31, x30", 0x08ff5f93),
    ] {
        assert_eq!(first_word(&assemble(source, 32)), expected, "{source}");
    }
}

#[test]
fn crypto_rv32_elf_is_not_elf64() {
    let bytes = assemble("addi a0, x0, 42\naddi a7, x0, 93\necall", 32);
    assert_eq!(&bytes[..7], b"\x7fELF\x01\x01\x01");
    assert_eq!(u16::from_le_bytes(bytes[40..42].try_into().unwrap()), 52);
    assert_eq!(u16::from_le_bytes(bytes[42..44].try_into().unwrap()), 32);
    assert_eq!(u32::from_le_bytes(bytes[36..40].try_into().unwrap()), 0);
}

#[test]
fn crypto_target_width_mismatch_is_rejected() {
    for (source, width) in [
        ("aes32esi x1, x2, x3, 0", 64),
        ("aes32esmi x1, x2, x3, 0", 64),
        ("aes32dsi x1, x2, x3, 0", 64),
        ("aes32dsmi x1, x2, x3, 0", 64),
        ("sha512sig0h x1, x2, x3", 64),
        ("sha512sig0l x1, x2, x3", 64),
        ("sha512sig1h x1, x2, x3", 64),
        ("sha512sig1l x1, x2, x3", 64),
        ("sha512sum0r x1, x2, x3", 64),
        ("sha512sum1r x1, x2, x3", 64),
        ("zip x1, x2", 64),
        ("unzip x1, x2", 64),
        ("aes64ds x1, x2, x3", 32),
        ("aes64dsm x1, x2, x3", 32),
        ("aes64es x1, x2, x3", 32),
        ("aes64esm x1, x2, x3", 32),
        ("aes64im x1, x2", 32),
        ("aes64ks1i x1, x2, 0", 32),
        ("aes64ks2 x1, x2, x3", 32),
        ("sha512sig0 x1, x2", 32),
        ("sha512sig1 x1, x2", 32),
        ("sha512sum0 x1, x2", 32),
        ("sha512sum1 x1, x2", 32),
    ] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        assert!(Instruction::from_string(source, &mut config).is_err(), "{source} at RV{width}");
    }
}

#[test]
fn crypto_rv32_rejects_overflow_and_dynamic_images() {
    let mut image = super::elf_file::ElfFile::new();
    image.set_entry_point(0x1_0000_0000);
    assert!(image.to_bytes32().unwrap_err().contains("exceeds 32 bits"));
    image.set_entry_point(0x10000);
    image.add_bss_section(0xffff_f000, 0x2000);
    assert!(image.to_bytes32().unwrap_err().contains("range exceeds 32 bits"));
    let mut dynamic = super::elf_file::ElfFile::new();
    dynamic.set_to_dynamic();
    assert!(dynamic.to_bytes32().unwrap_err().contains("static executables"));
}
