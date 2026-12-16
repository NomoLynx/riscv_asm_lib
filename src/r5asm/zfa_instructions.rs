use pest::iterators::Pair;

use super::{
    asm_error::AsmError,
    basic_instruction_extensions::BasicInstructionExtensions,
    instruction::Instruction,
    machinecode::MachineCode,
    r5asm_pest::{InstructionTypes, Rule},
    register::Register,
};

fn invalid(message: impl Into<String>) -> AsmError {
    AsmError::GeneralError((file!(), line!()).into(), message.into())
}

fn parse_gpr(name: Option<&String>, mnemonic: &str) -> Result<u32, AsmError> {
    let raw = name.ok_or_else(|| invalid(format!("missing integer register in '{mnemonic}'")))?;
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with('v') || (lower.starts_with('f') && lower != "fp") {
        return Err(invalid(format!("expected integer register in '{mnemonic}', got '{raw}'")));
    }
    let val = Register::new().get_register_value(Some(raw))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid integer register '{raw}' in '{mnemonic}'")))
}

fn parse_fpr(name: Option<&String>, mnemonic: &str) -> Result<u32, AsmError> {
    let raw = name.ok_or_else(|| invalid(format!("missing floating-point register in '{mnemonic}'")))?;
    let lower = raw.to_ascii_lowercase();
    if !lower.starts_with('f') || lower == "fp" {
        return Err(invalid(format!(
            "expected floating-point register in '{mnemonic}', got '{raw}'"
        )));
    }
    let val = Register::new().get_register_value(Some(raw))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid floating-point register '{raw}' in '{mnemonic}'")))
}

fn parse_fpr_or_zfinx(name: Option<&String>, mnemonic: &str, mode: FpRegMode) -> Result<u32, AsmError> {
    match mode {
        FpRegMode::FprOnly => parse_fpr(name, mnemonic),
        FpRegMode::GprOnly => parse_gpr(name, mnemonic),
        FpRegMode::Either => parse_fpr(name, mnemonic).or_else(|_| parse_gpr(name, mnemonic)),
    }
}

#[derive(Clone, Copy)]
enum FpRegMode {
    FprOnly,
    GprOnly,
    Either,
}

fn fmt_code(suffix: &str) -> Option<u32> {
    match suffix {
        "s" => Some(0),
        "d" => Some(1),
        "h" => Some(2),
        "q" => Some(3),
        _ => None,
    }
}

fn rm_code(opt: Option<&str>, mnemonic: &str) -> Result<u32, AsmError> {
    match opt.map(|s| s.to_ascii_lowercase()).as_deref() {
        None | Some("dyn") => Ok(7),
        Some("rne") => Ok(0),
        Some("rtz") => Ok(1),
        Some("rdn") => Ok(2),
        Some("rup") => Ok(3),
        Some("rmm") => Ok(4),
        Some(other) => Err(invalid(format!("invalid rounding mode '{other}' in '{mnemonic}'"))),
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn parse_exact_rational(token: &str) -> Option<(bool, u128, u128)> {
    let s = token.trim();
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let lower = rest.to_ascii_lowercase();
    if let Some(hex_body) = lower.strip_prefix("0x") {
        let (mant_str, exp_str) = hex_body.split_once('p')?;
        let exp2: i32 = exp_str.parse().ok()?;
        let (int_part, frac_part) = match mant_str.split_once('.') {
            Some((a, b)) => (a, b),
            None => (mant_str, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        let digits = format!("{int_part}{frac_part}");
        if digits.len() > 30 {
            return None;
        }
        let raw_num = u128::from_str_radix(&digits, 16).ok()?;
        if raw_num == 0 {
            return Some((neg, 0, 1));
        }
        let shift = exp2.checked_sub((frac_part.len() as i32) * 4)?;
        if !(-64..=64).contains(&shift) {
            return None;
        }
        let (num, den) = if shift >= 0 {
            (raw_num.checked_shl(shift as u32)?, 1u128)
        } else {
            (raw_num, 1u128.checked_shl((-shift) as u32)?)
        };
        let g = gcd(num, den);
        return Some((neg, num / g, den / g));
    }

    let (int_part, frac_part) = match lower.split_once('.') {
        Some((a, b)) => (a, b),
        None => (lower.as_str(), ""),
    };
    if int_part.is_empty() || !int_part.chars().all(|c| c.is_ascii_digit()) || !frac_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let frac_trimmed = frac_part.trim_end_matches('0');
    if int_part.len() + frac_trimmed.len() > 34 {
        return None;
    }
    let digits = format!("{int_part}{frac_trimmed}");
    let raw_num: u128 = digits.parse().ok()?;
    if raw_num == 0 {
        return Some((neg, 0, 1));
    }
    let den = 10u128.checked_pow(frac_trimmed.len() as u32)?;
    let g = gcd(raw_num, den);
    Some((neg, raw_num / g, den / g))
}

fn parse_fli_index(token: &str, mnemonic: &str) -> Result<u32, AsmError> {
    let lower = token.trim().to_ascii_lowercase();
    match lower.as_str() {
        "min" => return Ok(1),
        "inf" | "+inf" => return Ok(30),
        "nan" => return Ok(31),
        _ => {}
    }
    const NUMERIC_TABLE: &[(u32, bool, u128, u128)] = &[
        (0, true, 1, 1),
        (2, false, 1, 65536),
        (3, false, 1, 32768),
        (4, false, 1, 256),
        (5, false, 1, 128),
        (6, false, 1, 16),
        (7, false, 1, 8),
        (8, false, 1, 4),
        (9, false, 5, 16),
        (10, false, 3, 8),
        (11, false, 7, 16),
        (12, false, 1, 2),
        (13, false, 5, 8),
        (14, false, 3, 4),
        (15, false, 7, 8),
        (16, false, 1, 1),
        (17, false, 5, 4),
        (18, false, 3, 2),
        (19, false, 7, 4),
        (20, false, 2, 1),
        (21, false, 5, 2),
        (22, false, 3, 1),
        (23, false, 4, 1),
        (24, false, 8, 1),
        (25, false, 16, 1),
        (26, false, 128, 1),
        (27, false, 256, 1),
        (28, false, 32768, 1),
        (29, false, 65536, 1),
    ];
    let (neg, num, den) = parse_exact_rational(token)
        .ok_or_else(|| invalid(format!("unrecognized fli constant '{token}' in '{mnemonic}'")))?;
    NUMERIC_TABLE
        .iter()
        .find(|(_, n, p, q)| (*n, *p, *q) == (neg, num, den))
        .map(|(idx, _, _, _)| *idx)
        .ok_or_else(|| invalid(format!("constant '{token}' is not in the 32-entry Zfa fli table for '{mnemonic}'")))
}

pub(super) fn parse(pair: &Pair<Rule>, target_bytes: u8) -> Result<Instruction, AsmError> {
    if !matches!(target_bytes, 4 | 8) {
        return Err(invalid("Zfa supports RV32 and RV64 targets only"));
    }
    let parts = pair.clone().into_inner().collect::<Vec<_>>();
    let name = parts
        .first()
        .ok_or_else(|| invalid("Missing Zfa mnemonic"))?
        .as_str()
        .to_ascii_lowercase();
    let mut instruction = Instruction::new(
        name.clone(),
        InstructionTypes::UnKnown,
        BasicInstructionExtensions::RvZfaInstructions,
    );
    instruction.zc_target_bytes = Some(target_bytes);

    if name.starts_with("fli.") {
        let [_, fd, constant] = parts.as_slice() else {
            return Err(invalid("fli syntax is fli.<fmt> fd, constant"));
        };
        instruction.set_r0(fd);
        instruction.set_option(constant);
    } else if name.starts_with("fround") {
        match parts.as_slice() {
            [_, fd, fs1] => {
                instruction.set_r0(fd);
                instruction.set_r1(fs1);
            }
            [_, fd, fs1, opt] => {
                instruction.set_r0(fd);
                instruction.set_r1(fs1);
                instruction.set_option(opt);
            }
            _ => return Err(invalid(format!("invalid operand count for '{name}'"))),
        }
    } else if name == "fcvtmod.w.d" {
        let [_, rd, fs1, opt] = parts.as_slice() else {
            return Err(invalid("fcvtmod.w.d requires explicit ', rtz' rounding mode"));
        };
        instruction.set_r0(rd);
        instruction.set_r1(fs1);
        instruction.set_option(opt);
    } else if name.starts_with("fmvh.x.") {
        let [_, rd, fs1] = parts.as_slice() else {
            return Err(invalid(format!("'{name}' takes rd, fs1")));
        };
        instruction.set_r0(rd);
        instruction.set_r1(fs1);
    } else {
        let [_, r0, r1, r2] = parts.as_slice() else {
            return Err(invalid(format!("'{name}' takes three register operands")));
        };
        instruction.set_r0(r0);
        instruction.set_r1(r1);
        instruction.set_r2(r2);
    }

    encode_with_mode(&instruction, FpRegMode::Either)?;
    Ok(instruction)
}

fn encode_with_mode(instruction: &Instruction, fp_mode: FpRegMode) -> Result<u32, AsmError> {
    let target_bytes = instruction
        .zc_target_bytes
        .filter(|w| matches!(w, 4 | 8))
        .ok_or_else(|| invalid("Missing valid Zfa target width"))?;
    let name = instruction.name.to_ascii_lowercase();

    if let Some(sfx) = name.strip_prefix("fli.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let fd = parse_fpr_or_zfinx(instruction.r0_name.as_ref(), &name, fp_mode)?;
        let token = instruction
            .option
            .as_deref()
            .ok_or_else(|| invalid(format!("missing fli constant in '{name}'")))?;
        let idx = parse_fli_index(token, &name)?;
        let funct7 = 0x78 | fmt;
        return Ok((funct7 << 25) | (1 << 20) | (idx << 15) | (fd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("fminm.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let fd = parse_fpr_or_zfinx(instruction.r0_name.as_ref(), &name, fp_mode)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let fs2 = parse_fpr_or_zfinx(instruction.r2_name.as_ref(), &name, fp_mode)?;
        return Ok(((0x14 | fmt) << 25) | (fs2 << 20) | (fs1 << 15) | (2 << 12) | (fd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("fmaxm.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let fd = parse_fpr_or_zfinx(instruction.r0_name.as_ref(), &name, fp_mode)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let fs2 = parse_fpr_or_zfinx(instruction.r2_name.as_ref(), &name, fp_mode)?;
        return Ok(((0x14 | fmt) << 25) | (fs2 << 20) | (fs1 << 15) | (3 << 12) | (fd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("froundnx.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let fd = parse_fpr_or_zfinx(instruction.r0_name.as_ref(), &name, fp_mode)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let rm = rm_code(instruction.option.as_deref(), &name)?;
        return Ok(((0x20 | fmt) << 25) | (5 << 20) | (fs1 << 15) | (rm << 12) | (fd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("fround.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let fd = parse_fpr_or_zfinx(instruction.r0_name.as_ref(), &name, fp_mode)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let rm = rm_code(instruction.option.as_deref(), &name)?;
        return Ok(((0x20 | fmt) << 25) | (4 << 20) | (fs1 << 15) | (rm << 12) | (fd << 7) | 0x53);
    }

    if name == "fcvtmod.w.d" {
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        match instruction.option.as_deref().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("rtz") => {}
            _ => return Err(invalid("'fcvtmod.w.d' requires explicit rounding mode 'rtz'")),
        }
        return Ok((0x61 << 25) | (8 << 20) | (fs1 << 15) | (1 << 12) | (rd << 7) | 0x53);
    }

    if name == "fmvh.x.d" || name == "fmvh.x.q" {
        let is_q = name.ends_with(".q");
        if (!is_q && target_bytes != 4) || (is_q && target_bytes != 8) {
            return Err(invalid(format!("'{name}' is not valid for the configured XLEN")));
        }
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let fs1 = parse_fpr(instruction.r1_name.as_ref(), &name)?;
        let funct7 = if is_q { 0x73 } else { 0x71 };
        return Ok((funct7 << 25) | (1 << 20) | (fs1 << 15) | (rd << 7) | 0x53);
    }

    if name == "fmvp.d.x" || name == "fmvp.q.x" {
        let is_q = name.starts_with("fmvp.q.");
        if (!is_q && target_bytes != 4) || (is_q && target_bytes != 8) {
            return Err(invalid(format!("'{name}' is not valid for the configured XLEN")));
        }
        let fd = parse_fpr(instruction.r0_name.as_ref(), &name)?;
        let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
        let rs2 = parse_gpr(instruction.r2_name.as_ref(), &name)?;
        let funct7 = if is_q { 0x5B } else { 0x59 };
        return Ok((funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (fd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("fleq.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let fs2 = parse_fpr_or_zfinx(instruction.r2_name.as_ref(), &name, fp_mode)?;
        return Ok(((0x50 | fmt) << 25) | (fs2 << 20) | (fs1 << 15) | (4 << 12) | (rd << 7) | 0x53);
    }

    if let Some(sfx) = name.strip_prefix("fltq.") {
        let fmt = fmt_code(sfx).ok_or_else(|| invalid(format!("unsupported format in '{name}'")))?;
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let fs1 = parse_fpr_or_zfinx(instruction.r1_name.as_ref(), &name, fp_mode)?;
        let fs2 = parse_fpr_or_zfinx(instruction.r2_name.as_ref(), &name, fp_mode)?;
        return Ok(((0x50 | fmt) << 25) | (fs2 << 20) | (fs1 << 15) | (5 << 12) | (rd << 7) | 0x53);
    }

    Err(invalid(format!("Unsupported Zfa instruction '{name}'")))
}

#[cfg(test)]
pub(super) fn emit(instruction: &Instruction, offset: usize) -> Result<Vec<MachineCode>, AsmError> {
    emit_with_zfinx(instruction, offset, false)
}

pub(super) fn emit_with_zfinx(
    instruction: &Instruction,
    offset: usize,
    use_zfinx: bool,
) -> Result<Vec<MachineCode>, AsmError> {
    let mode = if use_zfinx {
        FpRegMode::GprOnly
    } else {
        FpRegMode::FprOnly
    };
    let word = encode_with_mode(instruction, mode)?;
    Ok(vec![MachineCode::new(word, offset)])
}
