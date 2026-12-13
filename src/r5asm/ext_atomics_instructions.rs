use pest::iterators::Pair;

use super::{
    asm_error::AsmError,
    basic_instruction_extensions::BasicInstructionExtensions,
    instruction::Instruction,
    machinecode::MachineCode,
    r5asm_pest::{pair_to_i64, InstructionTypes, Rule},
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

fn split_order_suffix(raw: &str) -> (String, Option<&'static str>) {
    let lower = raw.to_ascii_lowercase();
    for (suffix, order) in [(".aqrl", "aqrl"), (".aq", "aq"), (".rl", "rl")] {
        if lower.ends_with(suffix) {
            return (lower[..lower.len() - suffix.len()].to_string(), Some(order));
        }
    }
    (lower, None)
}

fn parse_mem_addr<'a>(mnemonic: &str, mem_pair: &Pair<'a, Rule>) -> Result<Pair<'a, Rule>, AsmError> {
    let inner = mem_pair.clone().into_inner().collect::<Vec<_>>();
    match inner.as_slice() {
        [reg_pair] if reg_pair.as_rule() == Rule::registers => Ok(reg_pair.clone()),
        [offset_pair, reg_pair]
            if offset_pair.as_rule() == Rule::integer && reg_pair.as_rule() == Rule::registers =>
        {
            let offset = pair_to_i64(offset_pair)?;
            if offset != 0 {
                return Err(invalid(format!("{mnemonic} memory operand offset must be 0, got {offset}")));
            }
            Ok(reg_pair.clone())
        }
        _ => Err(invalid(format!(
            "invalid memory operand `{}` for {mnemonic}",
            mem_pair.as_str()
        ))),
    }
}

fn order_bits(opt: Option<&str>, mnemonic: &str) -> Result<u32, AsmError> {
    match opt.map(|s| s.to_ascii_lowercase()).as_deref() {
        None => Ok(0b00),
        Some("aq") => Ok(0b10),
        Some("rl") | Some("rel") => Ok(0b01),
        Some("aqrl") | Some("aqrel") => Ok(0b11),
        Some(other) => Err(invalid(format!(
            "invalid atomic ordering option '{other}' on '{mnemonic}'"
        ))),
    }
}

pub(super) fn parse(pair: &Pair<Rule>, target_bytes: u8) -> Result<Instruction, AsmError> {
    if !matches!(target_bytes, 4 | 8) {
        return Err(invalid("Zacas/Zabha/Zalasr supports RV32 and RV64 targets only"));
    }
    let rules = pair
        .clone()
        .into_inner()
        .map(|x| (x.as_rule(), x))
        .collect::<Vec<_>>();
    let raw_name = rules
        .first()
        .ok_or_else(|| invalid("Missing atomic instruction mnemonic"))?
        .1
        .as_str()
        .to_ascii_lowercase();

    let is_zalasr = rules.first().unwrap().0 == Rule::rv_ext_atomics_zalasr_incs;
    let (canonical_name, suffix_order) = if is_zalasr {
        let (_, ord) = split_order_suffix(&raw_name);
        (raw_name.clone(), ord)
    } else {
        split_order_suffix(&raw_name)
    };

    let mut instruction = Instruction::new(
        canonical_name.clone(),
        InstructionTypes::UnKnown,
        BasicInstructionExtensions::RvExtAtomicsInstructions,
    );
    instruction.zc_target_bytes = Some(target_bytes);

    if is_zalasr {
        let is_store = canonical_name.starts_with('s');
        let (reg_pair, addr_reg) = match rules.as_slice() {
            [_, (Rule::registers, r), (Rule::atomic_mem_addr, mem)] => {
                (r, parse_mem_addr(&canonical_name, mem)?)
            }
            [_, (Rule::registers, r), (Rule::registers, rs1)] => (r, rs1.clone()),
            [_, _, _, (Rule::option, _)] => {
                return Err(invalid(format!(
                    "duplicate atomic ordering specifier on '{canonical_name}'"
                )));
            }
            _ => return Err(invalid(format!("invalid operands for '{canonical_name}'"))),
        };
        if is_store {
            instruction.r0_name = Some("x0".to_string());
            instruction.set_r1(&addr_reg);
            instruction.set_r2(reg_pair);
        } else {
            instruction.set_r0(reg_pair);
            instruction.set_r1(&addr_reg);
        }
        instruction.option = suffix_order.map(str::to_string);
    } else {
        match rules.as_slice() {
            [_, (Rule::registers, rd), (Rule::registers, rs2), (Rule::atomic_mem_addr, mem)] => {
                let addr_reg = parse_mem_addr(&canonical_name, mem)?;
                instruction.set_r0(rd);
                instruction.set_r1(&addr_reg);
                instruction.set_r2(rs2);
            }
            [_, (Rule::registers, rd), (Rule::registers, rs2), (Rule::atomic_mem_addr, mem), (Rule::option, opt)] => {
                let addr_reg = parse_mem_addr(&canonical_name, mem)?;
                instruction.set_r0(rd);
                instruction.set_r1(&addr_reg);
                instruction.set_r2(rs2);
                instruction.set_option(opt);
            }
            [_, (Rule::registers, rd), (Rule::registers, rs1), (Rule::registers, rs2)] => {
                instruction.set_r0(rd);
                instruction.set_r1(rs1);
                instruction.set_r2(rs2);
            }
            [_, (Rule::registers, rd), (Rule::registers, rs1), (Rule::registers, rs2), (Rule::option, opt)] => {
                instruction.set_r0(rd);
                instruction.set_r1(rs1);
                instruction.set_r2(rs2);
                instruction.set_option(opt);
            }
            _ => return Err(invalid(format!("invalid operands for '{canonical_name}'"))),
        }
        if let Some(order) = suffix_order {
            if instruction.option.is_some() {
                return Err(invalid(format!(
                    "duplicate atomic ordering specifier on '{canonical_name}'"
                )));
            }
            instruction.option = Some(order.to_string());
        }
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
    let aqrl = order_bits(instruction.option.as_deref(), &name)?;

    if matches!(
        name.as_str(),
        "lb.aq"
            | "lb.aqrl"
            | "lh.aq"
            | "lh.aqrl"
            | "lw.aq"
            | "lw.aqrl"
            | "ld.aq"
            | "ld.aqrl"
            | "sb.rl"
            | "sb.aqrl"
            | "sh.rl"
            | "sh.aqrl"
            | "sw.rl"
            | "sw.aqrl"
            | "sd.rl"
            | "sd.aqrl"
    ) {
        let (base_op, _) = name.split_once('.').unwrap();
        let is_store = base_op.starts_with('s');
        let width_char = base_op.chars().nth(1).unwrap();
        if width_char == 'd' && target_bytes != 8 {
            return Err(invalid(format!("'{name}' is RV64-only")));
        }
        let funct3: u32 = match width_char {
            'b' => 0,
            'h' => 1,
            'w' => 2,
            'd' => 3,
            _ => unreachable!(),
        };
        let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
        if is_store {
            if (aqrl & 0b01) == 0 {
                return Err(invalid(format!("Zalasr store '{name}' requires release ordering")));
            }
            let rs2 = parse_gpr(instruction.r2_name.as_ref(), &name)?;
            let word = (0x07 << 27) | (aqrl << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | 0x2F;
            return Ok(vec![MachineCode::new(word, offset)]);
        } else {
            if (aqrl & 0b10) == 0 {
                return Err(invalid(format!("Zalasr load '{name}' requires acquire ordering")));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let word = (0x06 << 27) | (aqrl << 25) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | 0x2F;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
    }

    let Some((op, width_str)) = name.split_once('.') else {
        return Err(invalid(format!("Unsupported extended atomic instruction '{name}'")));
    };
    let funct5: u32 = match op {
        "amoadd" => 0x00,
        "amoswap" => 0x01,
        "amoxor" => 0x04,
        "amocas" => 0x05,
        "amoor" => 0x08,
        "amoand" => 0x0C,
        "amomin" => 0x10,
        "amomax" => 0x14,
        "amominu" => 0x18,
        "amomaxu" => 0x1C,
        _ => return Err(invalid(format!("Unsupported atomic operation '{name}'"))),
    };
    let funct3: u32 = match width_str {
        "b" => 0,
        "h" => 1,
        "w" => 2,
        "d" => 3,
        "q" => 4,
        _ => return Err(invalid(format!("Unsupported atomic width in '{name}'"))),
    };
    if op != "amocas" && !matches!(width_str, "b" | "h") {
        return Err(invalid(format!("Unexpected non-Zabha/Zacas width in '{name}'")));
    }
    if width_str == "q" && target_bytes != 8 {
        return Err(invalid("amocas.q is RV64-only"));
    }

    let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
    let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
    let rs2 = parse_gpr(instruction.r2_name.as_ref(), &name)?;

    let requires_even_pair = op == "amocas"
        && ((width_str == "d" && target_bytes == 4) || (width_str == "q" && target_bytes == 8));
    if requires_even_pair && (rd % 2 != 0 || rs2 % 2 != 0) {
        return Err(invalid(format!(
            "'{name}' at RV{} requires even register pairs for rd (x{rd}) and rs2 (x{rs2})",
            target_bytes * 8
        )));
    }

    let word = (funct5 << 27)
        | (aqrl << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (rd << 7)
        | 0x2F;
    Ok(vec![MachineCode::new(word, offset)])
}
