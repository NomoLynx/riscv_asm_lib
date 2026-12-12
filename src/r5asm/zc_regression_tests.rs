use super::{assembler::parse_asm, code_gen_config::CodeGenConfiguration, instruction::Instruction};

fn assemble(source: &str, width: u8) -> (u64, Vec<u8>) {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(width / 8);
    let mut program = parse_asm(source, &mut config).unwrap();
    program.second_round(&mut config).unwrap();
    program.third_round().unwrap();
    let bytes = program.generate_binary(&mut config).unwrap();
    let flags_offset = if width == 32 { 36 } else { 48 };
    assert_eq!(
        u32::from_le_bytes(bytes[flags_offset..flags_offset + 4].try_into().unwrap()) & 1,
        1
    );
    let offset = if width == 32 {
        let ph = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
        u32::from_le_bytes(bytes[ph + 4..ph + 8].try_into().unwrap()) as usize
    } else {
        let ph = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
        u64::from_le_bytes(bytes[ph + 8..ph + 16].try_into().unwrap()) as usize
    };
    let entry = if width == 32 {
        u64::from(u32::from_le_bytes(bytes[24..28].try_into().unwrap()))
    } else {
        u64::from_le_bytes(bytes[24..32].try_into().unwrap())
    };
    (entry, bytes[offset..].to_vec())
}

fn text_bytes(source: &str, width: u8) -> Vec<u8> {
    assemble(&format!(".text\n_start:\n{source}\n"), width).1
}

fn check_encodings(rows: &[(String, u16)], width: u8) {
    let source = rows
        .iter()
        .map(|(source, _)| source.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let bytes = text_bytes(&format!("{source}\naddi x5, x0, 7"), width);
    for (index, (source, expected)) in rows.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes(bytes[2 * index..2 * index + 2].try_into().unwrap()),
            *expected,
            "{source} at RV{width}"
        );
    }
    let end = rows.len() * 2;
    assert_eq!(&bytes[end..end + 4], &0x00700293u32.to_le_bytes());
}

#[test]
fn zc_all_legal_compressed_fields_emit_two_bytes() {
    for width in [32, 64] {
        let mut rows = Vec::new();
        for rd in 8..16u16 {
            for base in 8..16u16 {
                for (name, fixed, offsets) in [
                    ("c.lbu", 0x8000, vec![0, 1, 2, 3]),
                    ("c.lhu", 0x8400, vec![0, 2]),
                    ("c.lh", 0x8440, vec![0, 2]),
                    ("c.sb", 0x8800, vec![0, 1, 2, 3]),
                    ("c.sh", 0x8c00, vec![0, 2]),
                ] {
                    for offset in offsets {
                        let immediate = ((offset & 1) << 6) | ((offset & 2) << 4);
                        rows.push((
                            format!("{name} x{rd}, {offset}(x{base})"),
                            fixed | ((base - 8) << 7) | ((rd - 8) << 2) | immediate,
                        ));
                    }
                }
                rows.push((
                    format!("c.mul x{rd}, x{base}"),
                    0x9c41 | ((rd - 8) << 7) | ((base - 8) << 2),
                ));
            }
            for (name, fixed) in [
                ("c.zext.b", 0x9c61),
                ("c.sext.b", 0x9c65),
                ("c.zext.h", 0x9c69),
                ("c.sext.h", 0x9c6d),
                ("c.zext.w", 0x9c71),
                ("c.not", 0x9c75),
            ] {
                if width == 32 && name == "c.zext.w" {
                    continue;
                }
                rows.push((format!("{name} x{rd}"), fixed | ((rd - 8) << 7)));
            }
        }
        let saved = [8, 9, 18, 19, 20, 21, 22, 23];
        for first in 0..8u16 {
            for second in 0..8u16 {
                for (name, fixed) in [("cm.mvsa01", 0xac22), ("cm.mva01s", 0xac62)] {
                    if name == "cm.mvsa01" && first == second {
                        continue;
                    }
                    rows.push((
                        format!("{name} x{}, x{}", saved[first as usize], saved[second as usize]),
                        fixed | (first << 7) | (second << 2),
                    ));
                }
            }
        }
        for rlist in 4..16u16 {
            let count = if rlist == 15 { 13 } else { rlist - 3 };
            let list = match count {
                1 => "ra".to_string(),
                2 => "ra, s0".to_string(),
                _ => format!("ra, s0-s{}", count - 2),
            };
            let base = ((count * u16::from(width / 8) + 15) / 16) * 16;
            for extra in 0..4 {
                for (name, fixed) in [
                    ("cm.push", 0xb802),
                    ("cm.pop", 0xba02),
                    ("cm.popretz", 0xbc02),
                    ("cm.popret", 0xbe02),
                ] {
                    let adjustment = i32::from(base + 16 * extra) * if name == "cm.push" { -1 } else { 1 };
                    rows.push((
                        format!("{name} {{{list}}}, {adjustment}"),
                        fixed | (rlist << 4) | (extra << 2),
                    ));
                }
            }
        }
        for index in 0..256u16 {
            let name = if index < 32 { "cm.jt" } else { "cm.jalt" };
            rows.push((format!("{name} {index}"), 0xa002 | (index << 2)));
        }
        check_encodings(&rows, width);
    }
}

#[test]
fn zc_rejects_reserved_registers_offsets_lists_and_indices() {
    for width in [32, 64] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        for source in [
            "c.zext.b x7",
            "c.not x16",
            "c.mul x8, x31",
            "c.mul f8, x8",
            "c.lbu x8, -1(x9)",
            "c.lbu x8, 4(x9)",
            "c.lhu x8, 1(x9)",
            "c.sh x8, 3(x9)",
            "c.lbu x0, 0(x9)",
            "c.lbu x8, 0(f9)",
            "cm.mvsa01 s0, s0",
            "cm.mvsa01 s0, s8",
            "cm.mva01s a0, s0",
            "cm.push {ra}, 16",
            "cm.pop {ra}, -16",
            "cm.pop {ra}, 0",
            "cm.push {ra}, -17",
            "cm.push {ra}, -80",
            "cm.pop {ra, s0-s11}, 16",
            "cm.push {s0}, -16",
            "cm.push {ra, s1}, -16",
            "cm.push {ra, s0-s10}, -160",
            "cm.push {ra, ra}, -16",
            "cm.pop {x1, x8-x10}, 32",
            "cm.jt -1",
            "cm.jt 32",
            "cm.jalt 31",
            "cm.jalt 256",
        ] {
            assert!(
                Instruction::from_string(source, &mut config).is_err(),
                "{source} at RV{width}"
            );
        }
        if width == 32 {
            assert!(Instruction::from_string("c.zext.w x8", &mut config).is_err());
        }
    }
}

#[test]
fn zc_source_ranges_mixed_width_labels_and_jvt_csr_are_preserved() {
    for width in [32, 64] {
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        let parsed = Instruction::from_string("c.lbu x15, 3(x8)", &mut config).unwrap();
        assert_eq!(parsed[0].get_instruction_size().unwrap(), 2);
        assert_eq!(parsed[0].get_imm().unwrap().to_string_option().as_deref(), Some("3"));
        assert_eq!(parsed[0].get_imm_location().unwrap().start.column, 12);
        let mut changed = parsed[0].clone();
        changed.set_imm_value("2");
        let emitted = super::zc_instructions::emit(&changed).unwrap();
        assert_eq!(emitted[0].to_vec(), 0x803cu16.to_le_bytes());
        let bytes = text_bytes("c.not x8\nj after\nafter:\naddi x5, x0, 7\ncsrrw x0, jvt, x5", width);
        assert_eq!(&bytes[..2], &0x9c75u16.to_le_bytes());
        assert_eq!(&bytes[2..6], &0x0040006fu32.to_le_bytes());
        assert_eq!(&bytes[6..10], &0x00700293u32.to_le_bytes());
        assert_eq!(&bytes[10..14], &0x01729073u32.to_le_bytes());
        check_encodings(&[("cm.push {x1, x8-x9, x18-x27}, -160".to_string(), 0xb8fe)], 64);
    }
}

#[test]
fn zc_jvt_executable_literals_are_opt_in_aligned_and_checked() {
    for width in [32, 64] {
        let upper = if width == 64 { ", 0" } else { "" };
        let source = format!(
            ".option arch, +zcmt\n.text\n_start:\ncm.jt 0\ndestination:\naddi x5, x0, 7\n.align 6\njump_table:\n.word destination + 1{upper}\n"
        );
        let (entry, code) = assemble(&source, width);
        assert_eq!(&code[..2], &0xa002u16.to_le_bytes());
        assert_eq!(&code[2..6], &0x00700293u32.to_le_bytes());
        assert!(code[6..64].iter().all(|byte| *byte == 0));
        let target = if width == 32 {
            u64::from(u32::from_le_bytes(code[64..68].try_into().unwrap()))
        } else {
            u64::from_le_bytes(code[64..72].try_into().unwrap())
        };
        assert_eq!(target, entry + 3);
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width / 8);
        assert!(parse_asm(".text\n.word 1\n", &mut config).is_err());
        for expression in ["missing_label + 1", "0x100000000"] {
            let source = format!(".option arch, +zcmt\n.text\n_start:\ncm.jt 0\n.word {expression}\n");
            let mut program = parse_asm(&source, &mut config).unwrap();
            program.second_round(&mut config).unwrap();
            assert!(program.generate_binary(&mut config).is_err(), "{expression}");
        }
    }
}
