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

pub(super) fn is_compressed(instruction: &Instruction) -> bool {
    instruction.name.to_ascii_lowercase().starts_with("c.")
}

pub(super) fn size_bytes(instruction: &Instruction) -> usize {
    if is_compressed(instruction) { 2 } else { 4 }
}

pub(super) fn parse(pair: &Pair<Rule>, target_bytes: u8) -> Result<Instruction, AsmError> {
    if !matches!(target_bytes, 4 | 8) {
        return Err(invalid("Zicntr/Zihintntl/Zimop/Zcmop supports RV32 and RV64 targets only"));
    }
    let parts = pair.clone().into_inner().collect::<Vec<_>>();
    let name = parts
        .first()
        .ok_or_else(|| invalid("Missing instruction mnemonic"))?
        .as_str()
        .to_ascii_lowercase();
    let inc_type = if name.starts_with("c.") {
        InstructionTypes::COMPACT
    } else {
        InstructionTypes::UnKnown
    };
    let mut instruction = Instruction::new(
        name.clone(),
        inc_type,
        BasicInstructionExtensions::RvHintsMopInstructions,
    );
    instruction.zc_target_bytes = Some(target_bytes);

    if matches!(
        name.as_str(),
        "rdcycle" | "rdtime" | "rdinstret" | "rdcycleh" | "rdtimeh" | "rdinstreth"
    ) {
        let [_, rd] = parts.as_slice() else {
            return Err(invalid(format!("'{name}' takes a single destination register")));
        };
        instruction.set_r0(rd);
    } else if name.starts_with("mop.rr.") {
        let [_, rd, rs1, rs2] = parts.as_slice() else {
            return Err(invalid(format!("'{name}' takes rd, rs1, rs2")));
        };
        instruction.set_r0(rd);
        instruction.set_r1(rs1);
        instruction.set_r2(rs2);
    } else if name.starts_with("mop.r.") {
        let [_, rd, rs1] = parts.as_slice() else {
            return Err(invalid(format!("'{name}' takes rd, rs1")));
        };
        instruction.set_r0(rd);
        instruction.set_r1(rs1);
    } else if parts.len() != 1 {
        return Err(invalid(format!("'{name}' takes no operands")));
    }

    let _ = emit(&instruction, 0)?;
    Ok(instruction)
}

pub(super) fn emit(instruction: &Instruction, offset: usize) -> Result<Vec<MachineCode>, AsmError> {
    let target_bytes = instruction
        .zc_target_bytes
        .filter(|w| matches!(w, 4 | 8))
        .ok_or_else(|| invalid("Missing valid target width"))?;
    let name = instruction.name.to_ascii_lowercase();

    match name.as_str() {
        "rdcycle" | "rdtime" | "rdinstret" | "rdcycleh" | "rdtimeh" | "rdinstreth" => {
            if name.ends_with('h') && target_bytes != 4 {
                return Err(invalid(format!("'{name}' is RV32-only")));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let csr: u32 = match name.as_str() {
                "rdcycle" => 0xC00,
                "rdtime" => 0xC01,
                "rdinstret" => 0xC02,
                "rdcycleh" => 0xC80,
                "rdtimeh" => 0xC81,
                "rdinstreth" => 0xC82,
                _ => unreachable!(),
            };
            let word = (csr << 20) | (2 << 12) | (rd << 7) | 0x73;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "ntl.p1" | "ntl.pall" | "ntl.s1" | "ntl.all" => {
            let rs2: u32 = match name.as_str() {
                "ntl.p1" => 2,
                "ntl.pall" => 3,
                "ntl.s1" => 4,
                "ntl.all" => 5,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new((rs2 << 20) | 0x33, offset)]);
        }
        "c.ntl.p1" | "c.ntl.pall" | "c.ntl.s1" | "c.ntl.all" => {
            let hw: u16 = match name.as_str() {
                "c.ntl.p1" => 0x900A,
                "c.ntl.pall" => 0x900E,
                "c.ntl.s1" => 0x9012,
                "c.ntl.all" => 0x9016,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new_u16(hw, offset)]);
        }
        _ => {}
    }

    if let Some(idx_str) = name.strip_prefix("mop.rr.") {
        let n: u32 = idx_str
            .parse::<u32>()
            .ok()
            .filter(|&v| v <= 7 && idx_str == v.to_string())
            .ok_or_else(|| invalid(format!("invalid Zimop index in '{name}' (expected 0..7)")))?;
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
        let rs2 = parse_gpr(instruction.r2_name.as_ref(), &name)?;
        let funct7 = 0x41 | (((n >> 2) & 1) << 5) | ((n & 3) << 1);
        let word = (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (4 << 12) | (rd << 7) | 0x73;
        return Ok(vec![MachineCode::new(word, offset)]);
    }

    if let Some(idx_str) = name.strip_prefix("mop.r.") {
        let n: u32 = idx_str
            .parse::<u32>()
            .ok()
            .filter(|&v| v <= 31 && idx_str == v.to_string())
            .ok_or_else(|| invalid(format!("invalid Zimop index in '{name}' (expected 0..31)")))?;
        let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
        let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
        let imm12 = 0x81C | (((n >> 4) & 1) << 10) | (((n >> 2) & 3) << 6) | (n & 3);
        let word = (imm12 << 20) | (rs1 << 15) | (4 << 12) | (rd << 7) | 0x73;
        return Ok(vec![MachineCode::new(word, offset)]);
    }

    if let Some(idx_str) = name.strip_prefix("c.mop.") {
        let n: u16 = idx_str
            .parse::<u16>()
            .ok()
            .filter(|&v| (1..=15).contains(&v) && v % 2 == 1 && idx_str == v.to_string())
            .ok_or_else(|| invalid(format!("invalid Zcmop index in '{name}' (expected odd 1..15)")))?;
        let hw = 0x6001 | (n << 7);
        return Ok(vec![MachineCode::new_u16(hw, offset)]);
    }

    Err(invalid(format!("Unsupported hint/MOP/counter instruction '{name}'")))
}
