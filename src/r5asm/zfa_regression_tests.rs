use crate::r5asm::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
    instruction::Instruction,
};

fn encode_one(source: &str, target_bytes: u8) -> Result<u32, String> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    let parsed = Instruction::from_string(source, &mut config).map_err(|e| format!("{e:?}"))?;
    let emitted = super::zfa_instructions::emit(&parsed[0], 0).map_err(|e| format!("{e:?}"))?;
    let bytes = emitted[0].to_vec();
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn assemble_text_words(source: &str, target_bytes: u8) -> Vec<u32> {
    let mut config = CodeGenConfiguration::default();
    config.set_build_target(target_bytes);
    let mut program = parse_asm(&format!(".text\n_start:\n{source}\n"), &mut config).unwrap();
    program.second_round(&mut config).unwrap();
    program.third_round().unwrap();
    let elf = program.generate_binary(&mut config).unwrap();
    if target_bytes == 8 {
        let ph = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let off = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
        let sz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
        elf[off..off + sz]
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    } else {
        let ph = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(elf[ph + 4..ph + 8].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(elf[ph + 16..ph + 20].try_into().unwrap()) as usize;
        elf[off..off + sz]
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    }
}

#[test]
fn zfa_fli_all_32_table_entries_and_formats_encode_exact_spec_words() {
    let decimal_and_kw: [&str; 32] = [
        "-1.0",
        "min",
        "0.0000152587890625",
        "0.000030517578125",
        "0.00390625",
        "0.0078125",
        "0.0625",
        "0.125",
        "0.25",
        "0.3125",
        "0.375",
        "0.4375",
        "0.5",
        "0.625",
        "0.75",
        "0.875",
        "1.0",
        "1.25",
        "1.5",
        "1.75",
        "2.0",
        "2.5",
        "3.0",
        "4.0",
        "8.0",
        "16.0",
        "128.0",
        "256.0",
        "32768.0",
        "65536.0",
        "inf",
        "nan",
    ];
    for (idx, tok) in decimal_and_kw.iter().enumerate() {
        let expected_s = 0xF010_0A53 | ((idx as u32) << 15);
        assert_eq!(encode_one(&format!("fli.s f20, {tok}"), 8).unwrap(), expected_s, "index {idx} ({tok})");
        assert_eq!(encode_one(&format!("fli.s f20, {tok}"), 4).unwrap(), expected_s, "RV32 index {idx} ({tok})");
    }
    // Hex-float spellings and s/d/h/q format selectors
    assert_eq!(encode_one("fli.s f20, -0x1p+0", 8).unwrap(), 0xF010_0A53);
    assert_eq!(encode_one("fli.s f20, 0x1p-16", 8).unwrap(), 0xF011_0A53);
    assert_eq!(encode_one("fli.s f20, 0x1.4p-2", 8).unwrap(), 0xF014_8A53);
    assert_eq!(encode_one("fli.s f20, 0x1.cp+0", 8).unwrap(), 0xF019_8A53);
    assert_eq!(encode_one("fli.d f20, 1.0", 8).unwrap(), 0xF218_0A53);
    assert_eq!(encode_one("fli.h f20, 1.0", 8).unwrap(), 0xF418_0A53);
    assert_eq!(encode_one("fli.q f20, 1.0", 8).unwrap(), 0xF618_0A53);
}

#[test]
fn zfa_minmax_round_cvtmod_compare_and_pair_moves_match_spec() {
    let rv64_anchors: &[(&str, u32)] = &[
        ("fminm.s f20, f8, f9", 0x2894_2A53),
        ("fmaxm.s f20, f8, f9", 0x2894_3A53),
        ("fminm.d f20, f8, f9", 0x2A94_2A53),
        ("fmaxm.d f20, f8, f9", 0x2A94_3A53),
        ("fminm.h f20, f8, f9", 0x2C94_2A53),
        ("fmaxm.h f20, f8, f9", 0x2C94_3A53),
        ("fminm.q f20, f8, f9", 0x2E94_2A53),
        ("fmaxm.q f20, f8, f9", 0x2E94_3A53),
        ("fround.s f20, f8, rne", 0x4044_0A53),
        ("fround.s f20, f8", 0x4044_7A53),
        ("froundnx.s f20, f8, rtz", 0x4054_1A53),
        ("fround.d f20, f8, rdn", 0x4244_2A53),
        ("froundnx.d f20, f8, rup", 0x4254_3A53),
        ("fround.h f20, f8, rmm", 0x4444_4A53),
        ("froundnx.h f20, f8", 0x4454_7A53),
        ("fround.q f20, f8, rne", 0x4644_0A53),
        ("froundnx.q f20, f8, rtz", 0x4654_1A53),
        ("fcvtmod.w.d a2, f8, rtz", 0xC284_1653),
        ("fleq.s a2, f8, f9", 0xA094_4653),
        ("fltq.s a2, f8, f9", 0xA094_5653),
        ("fleq.d a2, f8, f9", 0xA294_4653),
        ("fltq.d a2, f8, f9", 0xA294_5653),
        ("fleq.h a2, f8, f9", 0xA494_4653),
        ("fltq.h a2, f8, f9", 0xA494_5653),
        ("fleq.q a2, f8, f9", 0xA694_4653),
        ("fltq.q a2, f8, f9", 0xA694_5653),
        ("fmvh.x.q a2, f8", 0xE614_0653),
        ("fmvp.q.x f20, a0, a1", 0xB6B5_0A53),
    ];
    for (src, expected) in rv64_anchors {
        assert_eq!(encode_one(src, 8).unwrap(), *expected, "{src}");
    }
    // RV32 pair moves & ELF32/ELF64 full pipeline without spurious RVC flag
    assert_eq!(encode_one("fmvh.x.d a2, f8", 4).unwrap(), 0xE214_0653);
    assert_eq!(encode_one("fmvp.d.x f20, a0, a1", 4).unwrap(), 0xB2B5_0A53);
    assert_eq!(
        assemble_text_words("fli.s fa0, 1.25\nfmvh.x.d a2, f8\nfmvp.d.x f20, a0, a1", 4),
        vec![0xF018_8553, 0xE214_0653, 0xB2B5_0A53]
    );
    assert_eq!(
        assemble_text_words("fli.d fa0, min\nfcvtmod.w.d a2, f8, rtz", 8),
        vec![0xF210_8553, 0xC284_1653]
    );
}

#[test]
fn zfa_rejects_illegal_constants_rounding_register_classes_and_xlens() {
    for (src, width) in [
        ("fli.s f20, 0.0", 8),
        ("fli.s f20, -0.0", 8),
        ("fli.s f20, -inf", 8),
        ("fli.s f20, 0.3", 8),
        ("fli.s f20, 131072.0", 8),
        ("fli.s f20, 0x1p-17", 8),
        ("fli.s a0, 1.0", 8),
        ("fli.s fp, 1.0", 8),
        ("fcvtmod.w.d a2, f8, rne", 8),
        ("fcvtmod.w.d a2, f8, dyn", 8),
        ("fcvtmod.w.d a2, f8", 8),
        ("fcvtmod.w.d f12, f8, rtz", 8),
        ("fcvtmod.w.d a2, a0, rtz", 8),
        ("fleq.s f12, f8, f9", 8),
        ("fminm.s a2, f8, f9", 8),
        ("fmvh.x.d a2, f8", 8),
        ("fmvp.d.x f20, a0, a1", 8),
        ("fmvh.x.q a2, f8", 4),
        ("fmvp.q.x f20, a0, a1", 4),
        ("fmvp.d.x f20, f10, a1", 4),
    ] {
        assert!(encode_one(src, width).is_err(), "expected error on '{src}' (width={width})");
    }
}
