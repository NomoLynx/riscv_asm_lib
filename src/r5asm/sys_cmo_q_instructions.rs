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
    if !Register::is_integer_register_name(raw) {
        return Err(invalid(format!(
            "expected integer register in '{mnemonic}', got '{raw}'"
        )));
    }
    let val = Register::new().get_register_value(Some(raw))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid integer register '{raw}' in '{mnemonic}'")))
}

fn parse_freg(name: Option<&String>, mnemonic: &str) -> Result<u32, AsmError> {
    let raw = name.ok_or_else(|| invalid(format!("missing floating-point register in '{mnemonic}'")))?;
    if !Register::is_float_register_name(raw) {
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

fn parse_rm(opt: Option<&str>, default_rm: u32, mnemonic: &str) -> Result<u32, AsmError> {
    let Some(raw) = opt else {
        return Ok(default_rm);
    };
    match raw.to_ascii_lowercase().as_str() {
        "rne" => Ok(0b000),
        "rtz" => Ok(0b001),
        "rdn" => Ok(0b010),
        "rup" => Ok(0b011),
        "rmm" => Ok(0b100),
        "dyn" => Ok(0b111),
        _ => Err(invalid(format!(
            "invalid rounding mode '{raw}' in '{mnemonic}'"
        ))),
    }
}

fn split_amo_order_suffix(raw: &str) -> (String, Option<&'static str>) {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("ssamoswap.") {
        for (suffix, order) in [(".aqrl", "aqrl"), (".aq", "aq"), (".rl", "rl")] {
            if lower.ends_with(suffix) {
                return (lower[..lower.len() - suffix.len()].to_string(), Some(order));
            }
        }
    }
    (lower, None)
}

fn parse_amo_order(opt: Option<&str>, mnemonic: &str) -> Result<u32, AsmError> {
    match opt.map(|s| s.to_ascii_lowercase()).as_deref() {
        None => Ok(0b00),
        Some("rl") | Some("rel") => Ok(0b01),
        Some("aq") => Ok(0b10),
        Some("aqrl") | Some("aqrel") => Ok(0b11),
        Some(other) => Err(invalid(format!(
            "invalid atomic ordering '{other}' in '{mnemonic}'"
        ))),
    }
}

pub(super) fn is_compressed(instruction: &Instruction) -> bool {
    matches!(
        instruction.name.to_ascii_lowercase().as_str(),
        "c.sspush" | "c.sspopchk"
    )
}

pub(super) fn size_bytes(instruction: &Instruction) -> usize {
    if is_compressed(instruction) {
        2
    } else {
        4
    }
}

fn parse_mem_pair<'a>(
    mnemonic: &str,
    mem_pair: &Pair<'a, Rule>,
) -> Result<(i64, Pair<'a, Rule>), AsmError> {
    let inner = mem_pair.clone().into_inner().collect::<Vec<_>>();
    match inner.as_slice() {
        [reg_pair] if reg_pair.as_rule() == Rule::registers => Ok((0, reg_pair.clone())),
        [off_pair, reg_pair]
            if off_pair.as_rule() == Rule::integer && reg_pair.as_rule() == Rule::registers =>
        {
            Ok((pair_to_i64(off_pair)?, reg_pair.clone()))
        }
        _ => Err(invalid(format!(
            "invalid memory operand `{}` in '{mnemonic}'",
            mem_pair.as_str()
        ))),
    }
}

pub(super) fn parse(pair: &Pair<Rule>, target_bytes: u8) -> Result<Instruction, AsmError> {
    if !matches!(target_bytes, 4 | 8) {
        return Err(invalid("Phase 6.5 instructions support RV32 and RV64 targets only"));
    }
    let rules = pair
        .clone()
        .into_inner()
        .map(|x| (x.as_rule(), x))
        .collect::<Vec<_>>();
    let raw_name = rules
        .first()
        .ok_or_else(|| invalid("missing instruction mnemonic"))?
        .1
        .as_str()
        .to_ascii_lowercase();
    let (name, suffix_order) = split_amo_order_suffix(&raw_name);
    let inc_type = if name.starts_with("c.") {
        InstructionTypes::COMPACT
    } else {
        InstructionTypes::UnKnown
    };

    let mut instruction = Instruction::new(
        name.clone(),
        inc_type,
        BasicInstructionExtensions::RvSysCmoQInstructions,
    );
    instruction.zc_target_bytes = Some(target_bytes);
    if let Some(ord) = suffix_order {
        instruction.option = Some(ord.to_string());
    }

    match rules.as_slice() {
        [_] => {}
        [_, (Rule::integer, imm_p)] => {
            let val = pair_to_i64(imm_p)?;
            instruction.set_imm(Some(val.to_string().into()));
        }
        [_, (Rule::atomic_mem_addr, mem)] => {
            let (off, base) = parse_mem_pair(&name, mem)?;
            instruction.set_r1(&base);
            instruction.set_imm(Some(off.to_string().into()));
        }
        [_, (Rule::registers, r0)] => {
            instruction.set_r0(r0);
        }
        [_, (Rule::registers, r0), (Rule::atomic_mem_addr, mem)] => {
            let (off, base) = parse_mem_pair(&name, mem)?;
            instruction.set_r0(r0);
            instruction.set_r1(&base);
            instruction.set_imm(Some(off.to_string().into()));
        }
        [_, (Rule::registers, rd), (Rule::registers, rs2), (Rule::atomic_mem_addr, mem)] => {
            let (off, base) = parse_mem_pair(&name, mem)?;
            instruction.set_r0(rd);
            instruction.set_r1(&base);
            instruction.set_r2(rs2);
            instruction.set_imm(Some(off.to_string().into()));
        }
        [_, (Rule::registers, rd), (Rule::registers, rs2), (Rule::atomic_mem_addr, mem), (Rule::option, opt)] => {
            if suffix_order.is_some() {
                return Err(invalid(format!(
                    "duplicate atomic ordering specifier on '{raw_name}'"
                )));
            }
            let (off, base) = parse_mem_pair(&name, mem)?;
            instruction.set_r0(rd);
            instruction.set_r1(&base);
            instruction.set_r2(rs2);
            instruction.set_imm(Some(off.to_string().into()));
            instruction.set_option(opt);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::integer, imm_p)] => {
            let off = pair_to_i64(imm_p)?;
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_imm(Some(off.to_string().into()));
        }
        [_, (Rule::registers, r0), (Rule::registers, r1)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::option, opt)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_option(opt);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::registers, r2)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_r2(r2);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::registers, r2), (Rule::option, opt)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_r2(r2);
            instruction.set_option(opt);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::registers, r2), (Rule::registers, r3)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_r2(r2);
            instruction.set_r3(r3);
        }
        [_, (Rule::registers, r0), (Rule::registers, r1), (Rule::registers, r2), (Rule::registers, r3), (Rule::option, opt)] => {
            instruction.set_r0(r0);
            instruction.set_r1(r1);
            instruction.set_r2(r2);
            instruction.set_r3(r3);
            instruction.set_option(opt);
        }
        _ => return Err(invalid(format!("invalid operands for '{name}'"))),
    }

    let _ = emit(&instruction, 0)?;
    Ok(instruction)
}

pub(super) fn emit(instruction: &Instruction, offset: usize) -> Result<Vec<MachineCode>, AsmError> {
    let target_bytes = instruction
        .zc_target_bytes
        .filter(|w| matches!(w, 4 | 8))
        .ok_or_else(|| invalid("missing valid target width"))?;
    let name = instruction.name.to_ascii_lowercase();
    let opt = instruction.option.as_deref();

    match name.as_str() {
        // Chapter 13: Zawrs
        "wrs.nto" => {
            if instruction.r0_name.is_some() || instruction.r1_name.is_some() {
                return Err(invalid("'wrs.nto' takes no operands"));
            }
            return Ok(vec![MachineCode::new(0x00D0_0073, offset)]);
        }
        "wrs.sto" => {
            if instruction.r0_name.is_some() || instruction.r1_name.is_some() {
                return Err(invalid("'wrs.sto' takes no operands"));
            }
            return Ok(vec![MachineCode::new(0x01D0_0073, offset)]);
        }
        // Privileged Chapter 18 zero-operand system instructions
        "mret" | "sret" | "mnret" | "sctrclr" | "wfi" | "sfence.w.inval" | "sfence.inval.ir" => {
            if instruction.r0_name.is_some() || instruction.r1_name.is_some() || instruction.get_imm().is_some() {
                return Err(invalid(format!("'{name}' takes no operands")));
            }
            let word: u32 = match name.as_str() {
                "sret" => 0x1020_0073,
                "sctrclr" => 0x1040_0073,
                "mret" => 0x3020_0073,
                "mnret" => 0x7020_0073,
                "wfi" => 0x1050_0073,
                "sfence.w.inval" => 0x1800_0073,
                "sfence.inval.ir" => 0x1810_0073,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 33: Zicfilp landing pad (LPAD uimm20 -> AUIPC x0, uimm20)
        "lpad" => {
            if instruction.r0_name.is_some() || instruction.r1_name.is_some() || opt.is_some() {
                return Err(invalid("'lpad' takes a single 20-bit unsigned immediate"));
            }
            let uimm20 = instruction.imm_to_i64()?;
            if !(0..=0xFFFFF).contains(&uimm20) {
                return Err(invalid(format!(
                    "'lpad' immediate {uimm20} out of 20-bit unsigned range [0, 0xfffff]"
                )));
            }
            let word = ((uimm20 as u32) << 12) | 0x0000_0017;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 33: Zicfiss 32-bit shadow-stack push/popchk/read
        "sspush" | "sspopchk" => {
            if instruction.r1_name.is_some() || instruction.get_imm().is_some() || opt.is_some() {
                return Err(invalid(format!("'{name}' takes a single link register (x1 or x5)")));
            }
            let reg = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            if !matches!(reg, 1 | 5) {
                return Err(invalid(format!(
                    "'{name}' only supports link registers x1 (ra) or x5 (t0)"
                )));
            }
            let word = if name == "sspush" {
                0xCE00_4073 | (reg << 20)
            } else {
                0xCDC0_4073 | (reg << 15)
            };
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "ssrdp" => {
            if instruction.r1_name.is_some() || instruction.get_imm().is_some() || opt.is_some() {
                return Err(invalid("'ssrdp' takes a single non-zero destination register"));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            if rd == 0 {
                return Err(invalid("'ssrdp' destination register rd must not be x0"));
            }
            let word = 0xCDC0_4073 | (rd << 7);
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 33: Zicfiss + Zcmop 16-bit compressed shadow-stack push/popchk
        "c.sspush" => {
            if instruction.r1_name.is_some() || instruction.get_imm().is_some() || opt.is_some() {
                return Err(invalid("'c.sspush' takes operand x1 (ra)"));
            }
            let reg = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            if reg != 1 {
                return Err(invalid("'c.sspush' only supports register x1 (ra)"));
            }
            return Ok(vec![MachineCode::new_u16(0x6081, offset)]);
        }
        "c.sspopchk" => {
            if instruction.r1_name.is_some() || instruction.get_imm().is_some() || opt.is_some() {
                return Err(invalid("'c.sspopchk' takes operand x5 (t0)"));
            }
            let reg = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            if reg != 5 {
                return Err(invalid("'c.sspopchk' only supports register x5 (t0)"));
            }
            return Ok(vec![MachineCode::new_u16(0x6281, offset)]);
        }
        // Chapter 33: Zicfiss shadow-stack atomic swap
        "ssamoswap.w" | "ssamoswap.d" => {
            if name == "ssamoswap.d" && target_bytes != 8 {
                return Err(invalid("'ssamoswap.d' is RV64-only"));
            }
            let disp = instruction.imm_to_i64().unwrap_or(0);
            if disp != 0 {
                return Err(invalid(format!(
                    "'{name}' memory offset must be 0, got {disp}"
                )));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let rs2 = parse_gpr(instruction.r2_name.as_ref(), &name)?;
            let aqrl = parse_amo_order(opt, &name)?;
            let funct3: u32 = if name == "ssamoswap.w" { 2 } else { 3 };
            let word = (((0x09 << 2) | aqrl) << 25)
                | (rs2 << 20)
                | (rs1 << 15)
                | (funct3 << 12)
                | (rd << 7)
                | 0x2F;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Privileged Chapter 18: Hypervisor virtual-machine loads & stores
        "hlv.b" | "hlv.bu" | "hlv.h" | "hlv.hu" | "hlvx.hu" | "hlv.w" | "hlv.wu" | "hlvx.wu" | "hlv.d" => {
            if matches!(name.as_str(), "hlv.wu" | "hlv.d") && target_bytes != 8 {
                return Err(invalid(format!("'{name}' is RV64-only")));
            }
            if instruction.r2_name.is_some() || opt.is_some() {
                return Err(invalid(format!("'{name}' takes rd, (rs1)")));
            }
            let disp = instruction.imm_to_i64().unwrap_or(0);
            if disp != 0 {
                return Err(invalid(format!(
                    "'{name}' memory offset must be 0, got {disp}"
                )));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let (f7, rs2_sel): (u32, u32) = match name.as_str() {
                "hlv.b" => (0x30, 0x00),
                "hlv.bu" => (0x30, 0x01),
                "hlv.h" => (0x32, 0x00),
                "hlv.hu" => (0x32, 0x01),
                "hlvx.hu" => (0x32, 0x03),
                "hlv.w" => (0x34, 0x00),
                "hlv.wu" => (0x34, 0x01),
                "hlvx.wu" => (0x34, 0x03),
                "hlv.d" => (0x36, 0x00),
                _ => unreachable!(),
            };
            let word = (f7 << 25) | (rs2_sel << 20) | (rs1 << 15) | (4 << 12) | (rd << 7) | 0x73;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "hsv.b" | "hsv.h" | "hsv.w" | "hsv.d" => {
            if name == "hsv.d" && target_bytes != 8 {
                return Err(invalid("'hsv.d' is RV64-only"));
            }
            if instruction.r2_name.is_some() || opt.is_some() {
                return Err(invalid(format!("'{name}' takes rs2, (rs1)")));
            }
            let disp = instruction.imm_to_i64().unwrap_or(0);
            if disp != 0 {
                return Err(invalid(format!(
                    "'{name}' memory offset must be 0, got {disp}"
                )));
            }
            let rs2 = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let f7: u32 = match name.as_str() {
                "hsv.b" => 0x31,
                "hsv.h" => 0x33,
                "hsv.w" => 0x35,
                "hsv.d" => 0x37,
                _ => unreachable!(),
            };
            let word = (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (4 << 12) | 0x73;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Privileged virtual-memory fences (0, 1, or 2 GPRs for *fence.*, exact 2 GPRs for *inval.*)
        "sfence.vma" | "hfence.vvma" | "hfence.gvma" | "sinval.vma" | "hinval.vvma" | "hinval.gvma" => {
            let is_inval = name.contains("inval.");
            if is_inval && (instruction.r0_name.is_none() || instruction.r1_name.is_none()) {
                return Err(invalid(format!("'{name}' requires two integer registers rs1, rs2")));
            }
            if instruction.r2_name.is_some() || opt.is_some() {
                return Err(invalid(format!("too many operands for '{name}'")));
            }
            let rs1 = if instruction.r0_name.is_some() {
                parse_gpr(instruction.r0_name.as_ref(), &name)?
            } else {
                0
            };
            let rs2 = if instruction.r1_name.is_some() {
                parse_gpr(instruction.r1_name.as_ref(), &name)?
            } else {
                0
            };
            let funct7: u32 = match name.as_str() {
                "sfence.vma" => 0x09,
                "sinval.vma" => 0x0B,
                "hfence.vvma" => 0x11,
                "hinval.vvma" => 0x13,
                "hfence.gvma" => 0x31,
                "hinval.gvma" => 0x33,
                _ => unreachable!(),
            };
            let word = (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | 0x73;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 19: Zicbom & Zicboz
        "cbo.inval" | "cbo.clean" | "cbo.flush" | "cbo.zero" => {
            let disp = instruction.imm_to_i64().unwrap_or(0);
            if disp != 0 {
                return Err(invalid(format!(
                    "'{name}' memory offset must be 0, got {disp}"
                )));
            }
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let subop: u32 = match name.as_str() {
                "cbo.inval" => 0,
                "cbo.clean" => 1,
                "cbo.flush" => 2,
                "cbo.zero" => 4,
                _ => unreachable!(),
            };
            let word = (subop << 20) | (rs1 << 15) | (2 << 12) | 0x0F;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 19: Zicbop
        "prefetch.i" | "prefetch.r" | "prefetch.w" => {
            let disp = instruction.imm_to_i64().unwrap_or(0);
            if !(-2048..=2016).contains(&disp) || disp % 32 != 0 {
                return Err(invalid(format!(
                    "'{name}' offset must be 32-byte aligned in [-2048, 2016], got {disp}"
                )));
            }
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let subop: u32 = match name.as_str() {
                "prefetch.i" => 0,
                "prefetch.r" => 1,
                "prefetch.w" => 3,
                _ => unreachable!(),
            };
            let imm12 = ((disp as i32 as u32) & 0xFE0) | subop;
            let word = (imm12 << 20) | (rs1 << 15) | (6 << 12) | 0x13;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 22: Quad-precision memory
        "flq" => {
            let disp = instruction.imm_to_i64()?;
            if !(-2048..=2047).contains(&disp) {
                return Err(invalid(format!("'flq' offset {disp} out of 12-bit signed range")));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let u12 = (disp as i32 as u32) & 0xFFF;
            let word = (u12 << 20) | (rs1 << 15) | (4 << 12) | (fd << 7) | 0x07;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fsq" => {
            let disp = instruction.imm_to_i64()?;
            if !(-2048..=2047).contains(&disp) {
                return Err(invalid(format!("'fsq' offset {disp} out of 12-bit signed range")));
            }
            let fs2 = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let u12 = (disp as i32 as u32) & 0xFFF;
            let word = ((u12 >> 5) << 25) | (fs2 << 20) | (rs1 << 15) | (4 << 12) | ((u12 & 0x1F) << 7) | 0x27;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 22: Quad-precision FMA
        "fmadd.q" | "fmsub.q" | "fnmsub.q" | "fnmadd.q" => {
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let fs2 = parse_freg(instruction.r2_name.as_ref(), &name)?;
            let fs3 = parse_freg(instruction.r3_name.as_ref(), &name)?;
            let rm = parse_rm(opt, 0b111, &name)?;
            let opc: u32 = match name.as_str() {
                "fmadd.q" => 0x43,
                "fmsub.q" => 0x47,
                "fnmsub.q" => 0x4B,
                "fnmadd.q" => 0x4F,
                _ => unreachable!(),
            };
            let word = (fs3 << 27) | (3 << 25) | (fs2 << 20) | (fs1 << 15) | (rm << 12) | (fd << 7) | opc;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 22: Quad-precision binary arithmetic
        "fadd.q" | "fsub.q" | "fmul.q" | "fdiv.q" => {
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let fs2 = parse_freg(instruction.r2_name.as_ref(), &name)?;
            let rm = parse_rm(opt, 0b111, &name)?;
            let f7: u32 = match name.as_str() {
                "fadd.q" => 0x03,
                "fsub.q" => 0x07,
                "fmul.q" => 0x0B,
                "fdiv.q" => 0x0F,
                _ => unreachable!(),
            };
            let word = (f7 << 25) | (fs2 << 20) | (fs1 << 15) | (rm << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fsqrt.q" => {
            if instruction.r2_name.is_some() {
                return Err(invalid("'fsqrt.q' takes fd, fs1[, rm]"));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let rm = parse_rm(opt, 0b111, &name)?;
            let word = (0x2F << 25) | (fs1 << 15) | (rm << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fsgnj.q" | "fsgnjn.q" | "fsgnjx.q" | "fmin.q" | "fmax.q" => {
            if opt.is_some() {
                return Err(invalid(format!("'{name}' does not accept a rounding mode")));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let fs2 = parse_freg(instruction.r2_name.as_ref(), &name)?;
            let (f7, f3): (u32, u32) = match name.as_str() {
                "fsgnj.q" => (0x13, 0),
                "fsgnjn.q" => (0x13, 1),
                "fsgnjx.q" => (0x13, 2),
                "fmin.q" => (0x17, 0),
                "fmax.q" => (0x17, 1),
                _ => unreachable!(),
            };
            let word = (f7 << 25) | (fs2 << 20) | (fs1 << 15) | (f3 << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fmv.q" | "fabs.q" | "fneg.q" => {
            if instruction.r2_name.is_some() || opt.is_some() {
                return Err(invalid(format!("'{name}' takes fd, fs1")));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let f3: u32 = match name.as_str() {
                "fmv.q" => 0,
                "fneg.q" => 1,
                "fabs.q" => 2,
                _ => unreachable!(),
            };
            let word = (0x13 << 25) | (fs1 << 20) | (fs1 << 15) | (f3 << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "feq.q" | "flt.q" | "fle.q" => {
            if opt.is_some() {
                return Err(invalid(format!("'{name}' does not accept a rounding mode")));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let fs2 = parse_freg(instruction.r2_name.as_ref(), &name)?;
            let f3: u32 = match name.as_str() {
                "fle.q" => 0,
                "flt.q" => 1,
                "feq.q" => 2,
                _ => unreachable!(),
            };
            let word = (0x53 << 25) | (fs2 << 20) | (fs1 << 15) | (f3 << 12) | (rd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fclass.q" => {
            if instruction.r2_name.is_some() || opt.is_some() {
                return Err(invalid("'fclass.q' takes rd, fs1"));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let word = (0x73 << 25) | (fs1 << 15) | (1 << 12) | (rd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        // Chapter 22: Quad-precision float<->float and int<->float conversions
        "fcvt.s.q" | "fcvt.d.q" | "fcvt.q.s" | "fcvt.q.d" => {
            if instruction.r2_name.is_some() {
                return Err(invalid(format!("'{name}' takes fd, fs1[, rm]")));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let (f7, rs2_sel, def_rm): (u32, u32, u32) = match name.as_str() {
                "fcvt.s.q" => (0x20, 3, 0b111),
                "fcvt.d.q" => (0x21, 3, 0b111),
                "fcvt.q.s" => (0x23, 0, 0b000),
                "fcvt.q.d" => (0x23, 1, 0b000),
                _ => unreachable!(),
            };
            let rm = parse_rm(opt, def_rm, &name)?;
            let word = (f7 << 25) | (rs2_sel << 20) | (fs1 << 15) | (rm << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fcvt.w.q" | "fcvt.wu.q" | "fcvt.l.q" | "fcvt.lu.q" => {
            if (name == "fcvt.l.q" || name == "fcvt.lu.q") && target_bytes != 8 {
                return Err(invalid(format!("'{name}' is RV64-only")));
            }
            if instruction.r2_name.is_some() {
                return Err(invalid(format!("'{name}' takes rd, fs1[, rm]")));
            }
            let rd = parse_gpr(instruction.r0_name.as_ref(), &name)?;
            let fs1 = parse_freg(instruction.r1_name.as_ref(), &name)?;
            let rs2_sel: u32 = match name.as_str() {
                "fcvt.w.q" => 0,
                "fcvt.wu.q" => 1,
                "fcvt.l.q" => 2,
                "fcvt.lu.q" => 3,
                _ => unreachable!(),
            };
            let rm = parse_rm(opt, 0b111, &name)?;
            let word = (0x63 << 25) | (rs2_sel << 20) | (fs1 << 15) | (rm << 12) | (rd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        "fcvt.q.w" | "fcvt.q.wu" | "fcvt.q.l" | "fcvt.q.lu" => {
            if (name == "fcvt.q.l" || name == "fcvt.q.lu") && target_bytes != 8 {
                return Err(invalid(format!("'{name}' is RV64-only")));
            }
            if instruction.r2_name.is_some() {
                return Err(invalid(format!("'{name}' takes fd, rs1[, rm]")));
            }
            let fd = parse_freg(instruction.r0_name.as_ref(), &name)?;
            let rs1 = parse_gpr(instruction.r1_name.as_ref(), &name)?;
            let rs2_sel: u32 = match name.as_str() {
                "fcvt.q.w" => 0,
                "fcvt.q.wu" => 1,
                "fcvt.q.l" => 2,
                "fcvt.q.lu" => 3,
                _ => unreachable!(),
            };
            let rm = parse_rm(opt, 0b000, &name)?;
            let word = (0x6B << 25) | (rs2_sel << 20) | (rs1 << 15) | (rm << 12) | (fd << 7) | 0x53;
            return Ok(vec![MachineCode::new(word, offset)]);
        }
        _ => Err(invalid(format!("Unsupported Phase 6.5 instruction '{name}'"))),
    }
}

pub(super) fn append_htif_symtab(
    elf: &mut Vec<u8>,
    is_elf32: bool,
    tohost_va: u64,
    fromhost_va: u64,
) {
    let pad8 = |buf: &mut Vec<u8>| {
        while buf.len() % 8 != 0 {
            buf.push(0);
        }
    };
    pad8(elf);
    let shstrtab = b"\x00.shstrtab\x00.strtab\x00.symtab\x00";
    let strtab = b"\x00tohost\x00fromhost\x00";
    let st_info: u8 = (1 << 4) | 1; // STB_GLOBAL | STT_OBJECT

    let mut symtab = Vec::new();
    if is_elf32 {
        // Elf32_Sym: st_name(4), st_value(4), st_size(4), st_info(1), st_other(1), st_shndx(2) = 16 bytes
        symtab.extend_from_slice(&[0u8; 16]);
        for (name_off, va) in [(1u32, tohost_va as u32), (8u32, fromhost_va as u32)] {
            symtab.extend_from_slice(&name_off.to_le_bytes());
            symtab.extend_from_slice(&va.to_le_bytes());
            symtab.extend_from_slice(&8u32.to_le_bytes());
            symtab.push(st_info);
            symtab.push(0);
            symtab.extend_from_slice(&0xFFF1u16.to_le_bytes());
        }
    } else {
        // Elf64_Sym: st_name(4), st_info(1), st_other(1), st_shndx(2), st_value(8), st_size(8) = 24 bytes
        symtab.extend_from_slice(&[0u8; 24]);
        for (name_off, va) in [(1u32, tohost_va), (8u32, fromhost_va)] {
            symtab.extend_from_slice(&name_off.to_le_bytes());
            symtab.push(st_info);
            symtab.push(0);
            symtab.extend_from_slice(&0xFFF1u16.to_le_bytes());
            symtab.extend_from_slice(&va.to_le_bytes());
            symtab.extend_from_slice(&8u64.to_le_bytes());
        }
    }

    let off_shstr = elf.len();
    elf.extend_from_slice(shstrtab);
    pad8(elf);
    let off_str = elf.len();
    elf.extend_from_slice(strtab);
    pad8(elf);
    let off_sym = elf.len();
    elf.extend_from_slice(&symtab);
    pad8(elf);
    let shoff = elf.len();

    if is_elf32 {
        let push_sh32 = |buf: &mut Vec<u8>, fields: [u32; 10]| {
            for v in fields {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        };
        push_sh32(elf, [0; 10]);
        push_sh32(elf, [1, 3, 0, 0, off_shstr as u32, shstrtab.len() as u32, 0, 0, 1, 0]);
        push_sh32(elf, [11, 3, 0, 0, off_str as u32, strtab.len() as u32, 0, 0, 1, 0]);
        push_sh32(elf, [19, 2, 0, 0, off_sym as u32, symtab.len() as u32, 2, 1, 4, 16]);
        elf[32..36].copy_from_slice(&(shoff as u32).to_le_bytes());
        elf[46..48].copy_from_slice(&40u16.to_le_bytes());
        elf[48..50].copy_from_slice(&4u16.to_le_bytes());
        elf[50..52].copy_from_slice(&1u16.to_le_bytes());
    } else {
        let push_sh64 = |buf: &mut Vec<u8>, name: u32, ty: u32, off: u64, sz: u64, link: u32, info: u32, align: u64, entsz: u64| {
            buf.extend_from_slice(&name.to_le_bytes());
            buf.extend_from_slice(&ty.to_le_bytes());
            buf.extend_from_slice(&0u64.to_le_bytes());
            buf.extend_from_slice(&0u64.to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&sz.to_le_bytes());
            buf.extend_from_slice(&link.to_le_bytes());
            buf.extend_from_slice(&info.to_le_bytes());
            buf.extend_from_slice(&align.to_le_bytes());
            buf.extend_from_slice(&entsz.to_le_bytes());
        };
        push_sh64(elf, 0, 0, 0, 0, 0, 0, 0, 0);
        push_sh64(elf, 1, 3, off_shstr as u64, shstrtab.len() as u64, 0, 0, 1, 0);
        push_sh64(elf, 11, 3, off_str as u64, strtab.len() as u64, 0, 0, 1, 0);
        push_sh64(elf, 19, 2, off_sym as u64, symtab.len() as u64, 2, 1, 8, 24);
        elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
        elf[58..60].copy_from_slice(&64u16.to_le_bytes());
        elf[60..62].copy_from_slice(&4u16.to_le_bytes());
        elf[62..64].copy_from_slice(&1u16.to_le_bytes());
    }
}
