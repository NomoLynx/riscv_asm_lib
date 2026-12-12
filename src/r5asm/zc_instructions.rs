use pest::{iterators::Pair, Parser};

use super::{
    asm_error::AsmError,
    basic_instruction_extensions::BasicInstructionExtensions,
    instruction::Instruction,
    machinecode::MachineCode,
    r5asm_pest::{InstructionTypes, R5AsmParser, Rule},
    register::Register,
};

fn invalid(message: impl Into<String>) -> AsmError {
    AsmError::GeneralError((file!(), line!()).into(), message.into())
}

fn gpr(name: &str) -> Result<u16, AsmError> {
    let name = name.to_ascii_lowercase();
    if (name.starts_with('f') && name != "fp") || name.starts_with('v') {
        return Err(invalid(format!("Zc requires an integer register, got {name}")));
    }
    let value = Register::new().get_register_value(Some(&name))?;
    u16::try_from(value)
        .ok()
        .filter(|value| *value < 32)
        .ok_or_else(|| invalid(format!("Invalid Zc integer register: {name}")))
}

fn compact(name: Option<&String>) -> Result<u16, AsmError> {
    let name = name.ok_or_else(|| invalid("Missing Zcb register"))?;
    let value = gpr(name)?;
    if !(8..=15).contains(&value) {
        return Err(invalid(format!("Zcb requires x8..x15, got {name}")));
    }
    Ok(value - 8)
}

fn saved(name: Option<&String>) -> Result<u16, AsmError> {
    let name = name.ok_or_else(|| invalid("Missing Zcmp saved register"))?;
    let value = gpr(name)?;
    match value {
        8..=9 => Ok(value - 8),
        18..=23 => Ok(value - 16),
        _ => Err(invalid(format!("Zcmp move requires s0..s7, got {name}"))),
    }
}

fn register_list(text: &str) -> Result<u16, AsmError> {
    const ORDER: [u16; 13] = [1, 8, 9, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27];
    let pair = R5AsmParser::parse(Rule::zc_register_list, text)
        .map_err(|error| invalid(format!("Invalid Zcmp register list: {error}")))?
        .next()
        .ok_or_else(|| invalid("Missing Zcmp register list"))?;
    if pair.as_str().len() != text.len() {
        return Err(invalid("Trailing input in Zcmp register list"));
    }
    let mut registers = Vec::new();
    for range in pair.clone().into_inner() {
        let parts = range.into_inner().collect::<Vec<_>>();
        match parts.as_slice() {
            [one] => registers.push(gpr(one.as_str())?),
            [first, last] => {
                let a = first.as_str().to_ascii_lowercase();
                let b = last.as_str().to_ascii_lowercase();
                if a.starts_with('s') && b.starts_with('s') {
                    let start = a[1..].parse::<usize>().map_err(|_| invalid("Invalid saved-register range"))?;
                    let end = b[1..].parse::<usize>().map_err(|_| invalid("Invalid saved-register range"))?;
                    if start > end || end > 11 {
                        return Err(invalid("Invalid saved-register range"));
                    }
                    registers.extend_from_slice(&ORDER[start + 1..=end + 1]);
                } else if a.starts_with('x') && b.starts_with('x') {
                    let start = gpr(first.as_str())?;
                    let end = gpr(last.as_str())?;
                    if start > end {
                        return Err(invalid("Register ranges must be ascending"));
                    }
                    registers.extend(start..=end);
                } else {
                    return Err(invalid("Register ranges must use matching x-register or s-register names"));
                }
            }
            _ => return Err(invalid("Invalid Zcmp register-list element")),
        }
    }
    let count = registers.len();
    if !(1..=11).contains(&count) && count != 13 {
        return Err(invalid(
            "Zcmp list must contain ra and an encodable saved-register prefix; s10 requires s11",
        ));
    }
    if registers.as_slice() != &ORDER[..count] {
        return Err(invalid("Zcmp list must be the ordered prefix ra, s0, s1, ..., s11"));
    }
    Ok(if count == 13 { 15 } else { count as u16 + 3 })
}

pub(super) fn parse(pair: &Pair<Rule>, target_bytes: u8) -> Result<Instruction, AsmError> {
    if !matches!(target_bytes, 4 | 8) {
        return Err(invalid("Zc supports RV32 and RV64 targets only"));
    }
    let parts = pair.clone().into_inner().collect::<Vec<_>>();
    let name = parts
        .first()
        .ok_or_else(|| invalid("Missing Zc mnemonic"))?
        .as_str()
        .to_ascii_lowercase();
    let mut instruction = Instruction::new(
        name.clone(),
        InstructionTypes::COMPACT,
        BasicInstructionExtensions::RvZcInstructions,
    );
    instruction.zc_target_bytes = Some(target_bytes);
    match name.as_str() {
        "c.lbu" | "c.lhu" | "c.lh" | "c.sb" | "c.sh" => {
            let [_, reg, immediate, base] = parts.as_slice() else {
                return Err(invalid("Zcb memory syntax is register, offset(base)"));
            };
            instruction.set_r0(reg);
            instruction.set_r1(base);
            instruction.set_imm_from_pair(immediate);
        }
        "c.zext.b" | "c.sext.b" | "c.zext.h" | "c.sext.h" | "c.zext.w" | "c.not" => {
            let [_, reg] = parts.as_slice() else {
                return Err(invalid("Zcb unary syntax takes one source/destination register"));
            };
            instruction.set_r0(reg);
        }
        "c.mul" | "cm.mvsa01" | "cm.mva01s" => {
            let [_, first, second] = parts.as_slice() else {
                return Err(invalid("Zc register operation takes two registers"));
            };
            instruction.set_r0(first);
            instruction.set_r1(second);
        }
        "cm.push" | "cm.pop" | "cm.popret" | "cm.popretz" => {
            let [_, list, immediate] = parts.as_slice() else {
                return Err(invalid("Zcmp stack syntax is {register-list}, signed-adjustment"));
            };
            instruction.set_option(list);
            instruction.set_imm_from_pair(immediate);
        }
        "cm.jt" | "cm.jalt" => {
            let [_, immediate] = parts.as_slice() else {
                return Err(invalid("Zcmt syntax takes one table index"));
            };
            instruction.set_imm_from_pair(immediate);
        }
        _ => return Err(invalid(format!("Unsupported Zc instruction: {name}"))),
    }
    encode(&instruction)?;
    Ok(instruction)
}

fn immediate(instruction: &Instruction) -> Result<i64, AsmError> {
    if instruction.get_imm().is_none() {
        return Err(invalid("Missing Zc immediate"));
    }
    instruction.imm_to_i64()
}

fn encode(instruction: &Instruction) -> Result<u16, AsmError> {
    let target_bytes = instruction
        .zc_target_bytes
        .filter(|width| matches!(width, 4 | 8))
        .ok_or_else(|| invalid("Missing valid Zc target width"))?;
    let name = instruction.name.to_ascii_lowercase();
    let first = instruction.r0_name.as_ref();
    let second = instruction.r1_name.as_ref();
    match name.as_str() {
        "c.lbu" | "c.lhu" | "c.lh" | "c.sb" | "c.sh" => {
            let rd = compact(first)?;
            let base = compact(second)?;
            let offset = immediate(instruction)?;
            let byte = matches!(name.as_str(), "c.lbu" | "c.sb");
            if !(0..=3).contains(&offset) || (!byte && offset % 2 != 0) {
                return Err(invalid("Zcb byte offsets are 0..3; halfword offsets are 0 or 2"));
            }
            let fixed = match name.as_str() {
                "c.lbu" => 0x8000,
                "c.lhu" => 0x8400,
                "c.lh" => 0x8440,
                "c.sb" => 0x8800,
                "c.sh" => 0x8c00,
                _ => unreachable!(),
            };
            let offset = offset as u16;
            Ok(fixed | (base << 7) | (rd << 2) | ((offset & 1) << 6) | ((offset & 2) << 4))
        }
        "c.zext.b" | "c.sext.b" | "c.zext.h" | "c.sext.h" | "c.zext.w" | "c.not" => {
            if name == "c.zext.w" && target_bytes != 8 {
                return Err(invalid("c.zext.w is RV64-only"));
            }
            let fixed = match name.as_str() {
                "c.zext.b" => 0x9c61,
                "c.sext.b" => 0x9c65,
                "c.zext.h" => 0x9c69,
                "c.sext.h" => 0x9c6d,
                "c.zext.w" => 0x9c71,
                "c.not" => 0x9c75,
                _ => unreachable!(),
            };
            Ok(fixed | (compact(first)? << 7))
        }
        "c.mul" | "cm.mvsa01" | "cm.mva01s" => {
            let (r1, r2) = if name == "c.mul" {
                (compact(first)?, compact(second)?)
            } else {
                (saved(first)?, saved(second)?)
            };
            if name == "cm.mvsa01" && r1 == r2 {
                return Err(invalid("cm.mvsa01 destinations must differ"));
            }
            let fixed = match name.as_str() {
                "c.mul" => 0x9c41,
                "cm.mvsa01" => 0xac22,
                "cm.mva01s" => 0xac62,
                _ => unreachable!(),
            };
            Ok(fixed | (r1 << 7) | (r2 << 2))
        }
        "cm.push" | "cm.pop" | "cm.popret" | "cm.popretz" => {
            let rlist = register_list(
                instruction
                    .option
                    .as_deref()
                    .ok_or_else(|| invalid("Missing Zcmp register list"))?,
            )?;
            let count = if rlist == 15 { 13 } else { rlist - 3 };
            let minimum = ((i64::from(count) * i64::from(target_bytes) + 15) / 16) * 16;
            let adjustment = immediate(instruction)?;
            let magnitude = if name == "cm.push" {
                adjustment
                    .checked_neg()
                    .ok_or_else(|| invalid("Stack adjustment overflow"))?
            } else {
                adjustment
            };
            if magnitude < minimum || magnitude > minimum + 48 || (magnitude - minimum) % 16 != 0 {
                return Err(invalid(format!(
                    "{name} adjustment must have the proper sign and magnitude {minimum}, {}, {}, or {}",
                    minimum + 16,
                    minimum + 32,
                    minimum + 48
                )));
            }
            let fixed = match name.as_str() {
                "cm.push" => 0xb802,
                "cm.pop" => 0xba02,
                "cm.popretz" => 0xbc02,
                "cm.popret" => 0xbe02,
                _ => unreachable!(),
            };
            Ok(fixed | (rlist << 4) | (((magnitude - minimum) as u16 / 16) << 2))
        }
        "cm.jt" | "cm.jalt" => {
            let index = immediate(instruction)?;
            let legal = if name == "cm.jt" { 0..=31 } else { 32..=255 };
            if !legal.contains(&index) {
                return Err(invalid(format!("{name} index must be in {legal:?}")));
            }
            Ok(0xa002 | ((index as u16) << 2))
        }
        _ => Err(invalid(format!("Unsupported Zc instruction: {name}"))),
    }
}

pub(super) fn emit(instruction: &Instruction) -> Result<Vec<MachineCode>, AsmError> {
    let word = encode(instruction)?;
    Ok(vec![MachineCode::new_bytes(word.to_le_bytes().to_vec())])
}
