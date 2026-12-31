use super::{assembler::parse_asm, code_gen_config::CodeGenConfiguration, instruction::Instruction};
use core_utils::traits::generate_code::GenerateCode;

fn first_word(source: &str, width: u8) -> u32 {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(width / 8);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config).unwrap();
    program.second_round(&mut config).unwrap();
    program.third_round().unwrap();
    let bytes = program.generate_binary(&mut config).unwrap();
    let offset = if width == 32 {
        let ph = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
        u32::from_le_bytes(bytes[ph + 4..ph + 8].try_into().unwrap()) as usize
    } else {
        let ph = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
        u64::from_le_bytes(bytes[ph + 8..ph + 16].try_into().unwrap()) as usize
    };
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn bitmanip_immediates_preserve_all_legal_xlen_bits() {
    for (name, base, funct3, opcode) in [
        ("rori", 0x600u32, 5u32, 0x13u32),
        ("slli.uw", 0x080, 1, 0x1b),
        ("bclri", 0x480, 1, 0x13),
        ("bexti", 0x480, 5, 0x13),
        ("binvi", 0x680, 1, 0x13),
        ("bseti", 0x280, 1, 0x13),
        ("roriw", 0x600, 5, 0x1b),
    ] {
        for width in [32, 64] {
            if width == 32 && matches!(name, "slli.uw" | "roriw") {
                continue;
            }
            let bits = if name == "roriw" { 32 } else { width };
            for immediate in 0..bits {
                let source = format!("{name} x31, x30, {immediate}");
                let expected = ((base | u32::from(immediate)) << 20)
                    | (30 << 15)
                    | (funct3 << 12)
                    | (31 << 7)
                    | opcode;
                assert_eq!(first_word(&source, width), expected, "{source} at RV{width}");
            }
        }
    }
}

#[test]
fn bitmanip_immediates_reject_invalid_values_and_widths() {
    for name in ["rori", "slli.uw", "bclri", "bexti", "binvi", "bseti", "roriw"] {
        for width in [32, 64] {
            let mut config = CodeGenConfiguration::default();
            config.set_build_target(width / 8);
            let limit = if name == "roriw" { 32 } else { width };
            for immediate in [-1, i32::from(limit)] {
                assert!(
                    Instruction::from_string(&format!("{name} x31, x30, {immediate}"), &mut config).is_err(),
                    "{name} {immediate} at RV{width}"
                );
            }
            if width == 32 && matches!(name, "slli.uw" | "roriw") {
                assert!(Instruction::from_string(&format!("{name} x31, x30, 0"), &mut config).is_err());
            }
        }
    }

    for (source, invalid_width) in [
        ("packw x31, x30, x29", 32u8),
        ("add.uw x31, x30, x29", 32),
        ("sh1add.uw x31, x30, x29", 32),
        ("sh2add.uw x31, x30, x29", 32),
        ("sh3add.uw x31, x30, x29", 32),
        ("rolw x31, x30, x29", 32),
        ("rorw x31, x30, x29", 32),
        ("clzw x31, x30", 32),
        ("ctzw x31, x30", 32),
        ("cpopw x31, x30", 32),
        ("zip x31, x30", 64),
        ("unzip x31, x30", 64),
    ] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(invalid_width / 8);
        assert!(
            Instruction::from_string(source, &mut config).is_err(),
            "{source} at RV{invalid_width}"
        );
    }
}

#[test]
fn bitmanip_rev8_and_zext_halfword_use_width_specific_encodings() {
    for (source, width, expected) in [
        ("rev8 x31, x30", 32, 0x698f5f93u32),
        ("rev8 x31, x30", 64, 0x6b8f5f93),
        ("zext.h x31, x30", 32, 0x080f4fb3),
        ("zext.h x31, x30", 64, 0x080f4fbb),
    ] {
        assert_eq!(first_word(source, width), expected, "{source} at RV{width}");
    }
}

#[test]
fn bitmanip_rev8_round_trips_without_serializing_fixed_immediate() {
    let source = "rev8 t0, a0";
    for width in [32, 64] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        let instructions = Instruction::from_string(source, &mut config).unwrap();
        let rendered = instructions[0].generate_code_string();
        assert_eq!(rendered, source);
        assert_eq!(first_word(&rendered, width), first_word(source, width));
    }
}
