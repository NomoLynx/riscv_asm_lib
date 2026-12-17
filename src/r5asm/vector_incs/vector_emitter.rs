use super::vector_inc::VectorInc;
use super::vector_pest::{base_vector_mnemonic, parse_vtypei};
use crate::r5asm::asm_error::AsmError;
use crate::r5asm::instruction::Instruction;
use crate::r5asm::machinecode::MachineCode;
use crate::r5asm::register::Register;

fn invalid(msg: impl Into<String>) -> AsmError {
    AsmError::GeneralError((file!(), line!()).into(), msg.into())
}

fn raw_reg_name<'a>(inc: &'a Instruction, slot: usize) -> Result<&'a str, AsmError> {
    let opt = match slot {
        0 => inc.get_r0(),
        1 => inc.get_r1(),
        2 => inc.get_r2(),
        _ => inc.get_r3(),
    };
    opt.map(|s| s.as_str())
        .ok_or_else(|| invalid(format!("missing operand #{slot} in '{}'", inc.get_name())))
}

fn parse_vreg(inc: &Instruction, regs: &Register, slot: usize, allow_legacy_x: bool) -> Result<u32, AsmError> {
    let raw = raw_reg_name(inc, slot)?;
    let lower = raw.to_ascii_lowercase();
    let is_v = lower.starts_with('v') && lower[1..].chars().all(|c| c.is_ascii_digit());
    let is_legacy_x = allow_legacy_x && lower.starts_with('x') && lower[1..].chars().all(|c| c.is_ascii_digit());
    if !is_v && !is_legacy_x {
        return Err(invalid(format!("expected vector register in '{}', got '{raw}'", inc.get_name())));
    }
    let val = regs.get_register_value(Some(&raw.to_string()))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid vector register '{raw}' in '{}'", inc.get_name())))
}

fn parse_xreg(inc: &Instruction, regs: &Register, slot: usize) -> Result<u32, AsmError> {
    let raw = raw_reg_name(inc, slot)?;
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with('v') || (lower.starts_with('f') && lower != "fp") {
        return Err(invalid(format!("expected integer register in '{}', got '{raw}'", inc.get_name())));
    }
    let val = regs.get_register_value(Some(&raw.to_string()))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid integer register '{raw}' in '{}'", inc.get_name())))
}

fn parse_freg(inc: &Instruction, regs: &Register, slot: usize) -> Result<u32, AsmError> {
    let raw = raw_reg_name(inc, slot)?;
    if !Register::is_float_register_name(raw) {
        return Err(invalid(format!(
            "expected floating-point register in '{}', got '{raw}'",
            inc.get_name()
        )));
    }
    let val = regs.get_register_value(Some(&raw.to_string()))?;
    u32::try_from(val)
        .ok()
        .filter(|v| *v < 32)
        .ok_or_else(|| invalid(format!("invalid floating-point register '{raw}' in '{}'", inc.get_name())))
}

fn parse_raw_imm_range(inc: &Instruction, name: &str, low: i64, high: i64) -> Result<i64, AsmError> {
    let imm = inc
        .get_imm_value_from_imm_string()
        .map(i64::from)
        .ok_or_else(|| invalid(format!("cannot parse vector immediate in '{name}'")))?;
    if !(low..=high).contains(&imm) {
        return Err(invalid(format!(
            "immediate for '{name}' must be in [{low},{high}], got {imm}"
        )));
    }
    Ok(imm)
}

fn parse_imm_range(inc: &Instruction, name: &str, low: i64, high: i64) -> Result<u32, AsmError> {
    let imm = parse_raw_imm_range(inc, name, low, high)?;
    Ok((imm as u32) & 0x1f)
}

fn parse_vtype_bits(inc: &Instruction, name: &str) -> Result<u16, AsmError> {
    inc.option
        .as_deref()
        .and_then(parse_vtypei)
        .ok_or_else(|| invalid(format!("cannot parse vtypei for '{name}' from {:?}", inc.option)))
}

fn parse_vm_bit(inc: &Instruction, name: &str, allow_mask: bool) -> Result<u32, AsmError> {
    match inc.option.as_deref() {
        None => Ok(1),
        Some(opt) if opt.eq_ignore_ascii_case("v0.t") => {
            if !allow_mask {
                Err(invalid(format!("'{name}' does not accept v0.t masking")))
            } else {
                Ok(0)
            }
        }
        Some(other) => Err(invalid(format!("unsupported vector option '{other}' on '{name}'"))),
    }
}

fn to_machine_code(vector_inc: VectorInc, offset: usize) -> MachineCode {
    let bytes = vector_inc.to_le_bytes();
    let raw = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    MachineCode::new(raw, offset)
}

fn encode_arith(funct6: u32, vm: u32, vs2: u32, vs1: u32, funct3: u32, vd: u32) -> u32 {
    (funct6 << 26) | (vm << 25) | (vs2 << 20) | (vs1 << 15) | (funct3 << 12) | (vd << 7) | 0x57
}

fn encode_op_p(funct6: u32, vs2: u32, vs1: u32, vd: u32) -> u32 {
    (funct6 << 26) | (1 << 25) | (vs2 << 20) | (vs1 << 15) | (2 << 12) | (vd << 7) | 0x77
}

fn eew_code(eew_str: &str) -> Option<u32> {
    match eew_str {
        "8" => Some(0),
        "16" => Some(5),
        "32" => Some(6),
        "64" => Some(7),
        _ => None,
    }
}

fn try_emit_memory(inc: &Instruction, regs: &Register, name: &str, offset: usize) -> Result<Option<Vec<MachineCode>>, AsmError> {
    let Some(stem) = name.strip_suffix(".v") else {
        return Ok(None);
    };

    if matches!(stem, "vlm" | "vle1" | "vsm" | "vse1") {
        let vm = parse_vm_bit(inc, name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        let rs1 = parse_xreg(inc, regs, 1)?;
        let opcode = if matches!(stem, "vlm" | "vle1") { 0x07 } else { 0x27 };
        let word = (vm << 25) | (11 << 20) | (rs1 << 15) | (vd << 7) | opcode;
        return Ok(Some(vec![MachineCode::new(word, offset)]));
    }

    for count in [1u32, 2, 4, 8] {
        let load_prefix = format!("vl{count}re");
        if let Some(eew_s) = stem.strip_prefix(&load_prefix) {
            let Some(width) = eew_code(eew_s) else {
                return Ok(None);
            };
            let vm = parse_vm_bit(inc, name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vd % count != 0 {
                return Err(invalid(format!("'{name}' requires v-register aligned to {count}, got v{vd}")));
            }
            let rs1 = parse_xreg(inc, regs, 1)?;
            let word = ((count - 1) << 29) | (vm << 25) | (8 << 20) | (rs1 << 15) | (width << 12) | (vd << 7) | 0x07;
            return Ok(Some(vec![MachineCode::new(word, offset)]));
        }
        if stem == format!("vl{count}r") {
            let vm = parse_vm_bit(inc, name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vd % count != 0 {
                return Err(invalid(format!("'{name}' requires v-register aligned to {count}, got v{vd}")));
            }
            let rs1 = parse_xreg(inc, regs, 1)?;
            let word = ((count - 1) << 29) | (vm << 25) | (8 << 20) | (rs1 << 15) | (vd << 7) | 0x07;
            return Ok(Some(vec![MachineCode::new(word, offset)]));
        }
        if stem == format!("vs{count}r") {
            let vm = parse_vm_bit(inc, name, false)?;
            let vs3 = parse_vreg(inc, regs, 0, false)?;
            if vs3 % count != 0 {
                return Err(invalid(format!("'{name}' requires v-register aligned to {count}, got v{vs3}")));
            }
            let rs1 = parse_xreg(inc, regs, 1)?;
            let word = ((count - 1) << 29) | (vm << 25) | (8 << 20) | (rs1 << 15) | (vs3 << 7) | 0x27;
            return Ok(Some(vec![MachineCode::new(word, offset)]));
        }
    }

    // Normal & segment unit-stride, strided, and indexed loads/stores
    let parsed: Option<(bool, u32, u32, &str)> = if let Some(rest) = stem.strip_prefix("vluxseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix("ei").map(|w| (true, n - 1, 1, w)))
    } else if let Some(rest) = stem.strip_prefix("vloxseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix("ei").map(|w| (true, n - 1, 3, w)))
    } else if let Some(rest) = stem.strip_prefix("vsuxseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix("ei").map(|w| (false, n - 1, 1, w)))
    } else if let Some(rest) = stem.strip_prefix("vsoxseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix("ei").map(|w| (false, n - 1, 3, w)))
    } else if let Some(rest) = stem.strip_prefix("vlsseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix('e').map(|w| (true, n - 1, 2, w)))
    } else if let Some(rest) = stem.strip_prefix("vssseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix('e').map(|w| (false, n - 1, 2, w)))
    } else if let Some(rest) = stem.strip_prefix("vlseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix('e').map(|w| (true, n - 1, 0, w)))
    } else if let Some(rest) = stem.strip_prefix("vsseg") {
        let nf = rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (2..=8).contains(n));
        nf.and_then(|n| rest[1..].strip_prefix('e').map(|w| (false, n - 1, 0, w)))
    } else if let Some(w) = stem.strip_prefix("vluxei") {
        Some((true, 0, 1, w))
    } else if let Some(w) = stem.strip_prefix("vloxei") {
        Some((true, 0, 3, w))
    } else if let Some(w) = stem.strip_prefix("vsuxei") {
        Some((false, 0, 1, w))
    } else if let Some(w) = stem.strip_prefix("vsoxei") {
        Some((false, 0, 3, w))
    } else if let Some(w) = stem.strip_prefix("vlse") {
        Some((true, 0, 2, w))
    } else if let Some(w) = stem.strip_prefix("vsse") {
        Some((false, 0, 2, w))
    } else if let Some(w) = stem.strip_prefix("vle") {
        Some((true, 0, 0, w))
    } else if let Some(w) = stem.strip_prefix("vse") {
        Some((false, 0, 0, w))
    } else {
        None
    };

    let Some((is_load, nf, mop, eew_s)) = parsed else {
        return Ok(None);
    };
    let (eew_clean, is_ff) = match eew_s.strip_suffix("ff") {
        Some(clean) if is_load && mop == 0 => (clean, true),
        _ => (eew_s, false),
    };
    let Some(width) = eew_code(eew_clean) else {
        return Ok(None);
    };
    let vm = parse_vm_bit(inc, name, true)?;
    let vd = parse_vreg(inc, regs, 0, false)?;
    if is_load && vm == 0 && vd == 0 {
        return Err(invalid(format!("masked vector load '{name}' cannot write v0")));
    }
    if vd + nf >= 32 {
        return Err(invalid(format!(
            "'{name}' segment register group v{vd}..v{} exceeds v31",
            vd + nf
        )));
    }
    let rs1 = parse_xreg(inc, regs, 1)?;
    let aux = match mop {
        0 => if is_ff { 16 } else { 0 },
        2 => parse_xreg(inc, regs, 2)?,
        1 | 3 => parse_vreg(inc, regs, 2, false)?,
        _ => unreachable!(),
    };
    let opcode = if is_load { 0x07 } else { 0x27 };
    let word = (nf << 29) | (mop << 26) | (vm << 25) | (aux << 20) | (rs1 << 15) | (width << 12) | (vd << 7) | opcode;
    Ok(Some(vec![MachineCode::new(word, offset)]))
}

fn opiv_funct6(op: &str) -> Option<(u32, bool, bool)> {
    // Returns (funct6, allow_v0t_mask, is_mask_dest)
    match op {
        "vadd" => Some((0x00, true, false)),
        "vandn" => Some((0x01, true, false)),
        "vsub" => Some((0x02, true, false)),
        "vrsub" => Some((0x03, true, false)),
        "vminu" => Some((0x04, true, false)),
        "vmin" => Some((0x05, true, false)),
        "vmaxu" => Some((0x06, true, false)),
        "vmax" => Some((0x07, true, false)),
        "vand" => Some((0x09, true, false)),
        "vor" => Some((0x0A, true, false)),
        "vxor" => Some((0x0B, true, false)),
        "vrgather" => Some((0x0C, true, false)),
        "vrgatherei16" => Some((0x0E, true, false)),
        "vslideup" => Some((0x0E, true, false)),
        "vslidedown" => Some((0x0F, true, false)),
        "vmadc" => Some((0x11, false, true)),
        "vmsbc" => Some((0x13, false, true)),
        "vror" => Some((0x14, true, false)),
        "vrol" => Some((0x15, true, false)),
        "vmseq" => Some((0x18, true, true)),
        "vmsne" => Some((0x19, true, true)),
        "vmsltu" => Some((0x1A, true, true)),
        "vmslt" => Some((0x1B, true, true)),
        "vmsleu" => Some((0x1C, true, true)),
        "vmsle" => Some((0x1D, true, true)),
        "vmsgtu" => Some((0x1E, true, true)),
        "vmsgt" => Some((0x1F, true, true)),
        "vsaddu" => Some((0x20, true, false)),
        "vsadd" => Some((0x21, true, false)),
        "vssubu" => Some((0x22, true, false)),
        "vssub" => Some((0x23, true, false)),
        "vsll" => Some((0x25, true, false)),
        "vsmul" => Some((0x27, true, false)),
        "vsrl" => Some((0x28, true, false)),
        "vsra" => Some((0x29, true, false)),
        "vssrl" => Some((0x2A, true, false)),
        "vssra" => Some((0x2B, true, false)),
        "vwsll" => Some((0x35, true, false)),
        _ => None,
    }
}

fn opmv_funct6(op: &str) -> Option<(u32, bool)> {
    // Returns (funct6, is_macc_operand_order)
    match op {
        "vaaddu" => Some((0x08, false)),
        "vaadd" => Some((0x09, false)),
        "vasubu" => Some((0x0A, false)),
        "vasub" => Some((0x0B, false)),
        "vclmul" => Some((0x0C, false)),
        "vclmulh" => Some((0x0D, false)),
        "vslide1up" => Some((0x0E, false)),
        "vslide1down" => Some((0x0F, false)),
        "vdivu" => Some((0x20, false)),
        "vdiv" => Some((0x21, false)),
        "vremu" => Some((0x22, false)),
        "vrem" => Some((0x23, false)),
        "vmulhu" => Some((0x24, false)),
        "vmul" => Some((0x25, false)),
        "vmulhsu" => Some((0x26, false)),
        "vmulh" => Some((0x27, false)),
        "vmadd" => Some((0x29, true)),
        "vnmsub" => Some((0x2B, true)),
        "vmacc" => Some((0x2D, true)),
        "vnmsac" => Some((0x2F, true)),
        "vwaddu" => Some((0x30, false)),
        "vwadd" => Some((0x31, false)),
        "vwsubu" => Some((0x32, false)),
        "vwsub" => Some((0x33, false)),
        "vwmulu" => Some((0x38, false)),
        "vwmulsu" => Some((0x3A, false)),
        "vwmul" => Some((0x3B, false)),
        "vwmaccu" => Some((0x3C, true)),
        "vwmacc" => Some((0x3D, true)),
        "vwmaccus" => Some((0x3E, true)),
        "vwmaccsu" => Some((0x3F, true)),
        _ => None,
    }
}

fn opf_funct6(op: &str, is_vf: bool) -> Option<(u32, bool, bool, bool)> {
    // Returns (funct6, is_macc_order, is_mask_dest, is_widening_dst)
    match op {
        "vfadd" => Some((0x00, false, false, false)),
        "vfsub" => Some((0x02, false, false, false)),
        "vfmin" => Some((0x04, false, false, false)),
        "vfmax" => Some((0x06, false, false, false)),
        "vfsgnj" => Some((0x08, false, false, false)),
        "vfsgnjn" => Some((0x09, false, false, false)),
        "vfsgnjx" => Some((0x0A, false, false, false)),
        "vfslide1up" if is_vf => Some((0x0E, false, false, false)),
        "vfslide1down" if is_vf => Some((0x0F, false, false, false)),
        "vmfeq" => Some((0x18, false, true, false)),
        "vmfle" => Some((0x19, false, true, false)),
        "vmflt" => Some((0x1B, false, true, false)),
        "vmfne" => Some((0x1C, false, true, false)),
        "vmfgt" if is_vf => Some((0x1D, false, true, false)),
        "vmfge" if is_vf => Some((0x1F, false, true, false)),
        "vfdiv" => Some((0x20, false, false, false)),
        "vfrdiv" if is_vf => Some((0x21, false, false, false)),
        "vfmul" => Some((0x24, false, false, false)),
        "vfrsub" if is_vf => Some((0x27, false, false, false)),
        "vfmadd" => Some((0x28, true, false, false)),
        "vfnmadd" => Some((0x29, true, false, false)),
        "vfmsub" => Some((0x2A, true, false, false)),
        "vfnmsub" => Some((0x2B, true, false, false)),
        "vfmacc" => Some((0x2C, true, false, false)),
        "vfnmacc" => Some((0x2D, true, false, false)),
        "vfmsac" => Some((0x2E, true, false, false)),
        "vfnmsac" => Some((0x2F, true, false, false)),
        "vfwadd" => Some((0x30, false, false, true)),
        "vfwsub" => Some((0x32, false, false, true)),
        "vfwmul" => Some((0x38, false, false, true)),
        "vfwmacc" => Some((0x3C, true, false, true)),
        "vfwnmacc" => Some((0x3D, true, false, true)),
        "vfwmsac" => Some((0x3E, true, false, true)),
        "vfwnmsac" => Some((0x3F, true, false, true)),
        _ => None,
    }
}

pub fn emit_vector_instruction(inc: &Instruction, regs: &Register, offset: usize) -> Result<Vec<MachineCode>, AsmError> {
    let name = inc.get_name().to_ascii_lowercase();
    let base = base_vector_mnemonic(&name);

    if name == "vsetvl" {
        let rd = parse_xreg(inc, regs, 0)? as u8;
        let rs1 = parse_xreg(inc, regs, 1)? as u8;
        let rs2 = parse_xreg(inc, regs, 2)? as u8;
        return Ok(vec![to_machine_code(VectorInc::encode_vsetvl(rd, rs1, rs2), offset)]);
    }
    if name == "vsetvli" {
        let rd = parse_xreg(inc, regs, 0)? as u8;
        let rs1 = parse_xreg(inc, regs, 1)? as u8;
        let vtypei = parse_vtype_bits(inc, &name)?;
        return Ok(vec![to_machine_code(VectorInc::encode_vsetvli(rd, rs1, vtypei), offset)]);
    }
    if name == "vsetivli" {
        let rd = parse_xreg(inc, regs, 0)? as u8;
        let avl = parse_imm_range(inc, &name, 0, 31)? as u8;
        let vtypei = parse_vtype_bits(inc, &name)?;
        return Ok(vec![to_machine_code(VectorInc::encode_vsetivli(rd, avl, vtypei), offset)]);
    }

    if let Some(mem) = try_emit_memory(inc, regs, &name, offset)? {
        return Ok(mem);
    }

    // Moves & whole-register moves
    match name.as_str() {
        "vmv.v.v" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs1 = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x17, vm, 0, vs1, 0, vd), offset)]);
        }
        "vmv.v.x" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let rs1 = parse_xreg(inc, regs, 1)?;
            return Ok(vec![MachineCode::new(encode_arith(0x17, vm, 0, rs1, 4, vd), offset)]);
        }
        "vmv.v.i" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let imm5 = parse_imm_range(inc, &name, -16, 15)?;
            return Ok(vec![MachineCode::new(encode_arith(0x17, vm, 0, imm5, 3, vd), offset)]);
        }
        "vmv.x.s" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let rd = parse_xreg(inc, regs, 0)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x10, vm, vs2, 0, 2, rd), offset)]);
        }
        "vmv.s.x" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let rs1 = parse_xreg(inc, regs, 1)?;
            return Ok(vec![MachineCode::new(encode_arith(0x10, vm, 0, rs1, 6, vd), offset)]);
        }
        "vfmv.v.f" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let rs1 = parse_freg(inc, regs, 1)?;
            return Ok(vec![MachineCode::new(encode_arith(0x17, vm, 0, rs1, 5, vd), offset)]);
        }
        "vfmv.f.s" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let rd = parse_freg(inc, regs, 0)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x10, vm, vs2, 0, 1, rd), offset)]);
        }
        "vfmv.s.f" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let rs1 = parse_freg(inc, regs, 1)?;
            return Ok(vec![MachineCode::new(encode_arith(0x10, vm, 0, rs1, 5, vd), offset)]);
        }
        "vfsqrt.v" | "vfrsqrt7.v" | "vfrsqrte7.v" | "vfrec7.v" | "vfrece7.v" | "vfclass.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let sel = match name.as_str() {
                "vfsqrt.v" => 0,
                "vfrsqrt7.v" | "vfrsqrte7.v" => 4,
                "vfrec7.v" | "vfrece7.v" => 5,
                "vfclass.v" => 16,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_arith(0x13, vm, vs2, sel, 1, vd), offset)]);
        }
        "vneg.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vneg.v' cannot write v0"));
            }
            let vs = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x03, vm, vs, 0, 4, vd), offset)]);
        }
        "vnot.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vnot.v' cannot write v0"));
            }
            let vs = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x0B, vm, vs, 0x1F, 3, vd), offset)]);
        }
        "vwcvt.x.x.v" | "vwcvtu.x.x.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs = parse_vreg(inc, regs, 1, false)?;
            if vd == vs {
                return Err(invalid(format!("'{name}' forbids identical vd and vs")));
            }
            let funct6 = if name == "vwcvt.x.x.v" { 0x31 } else { 0x30 };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs, 0, 6, vd), offset)]);
        }
        "vncvt.x.x.w" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vncvt.x.x.w' cannot write v0"));
            }
            let vs = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x2C, vm, vs, 0, 4, vd), offset)]);
        }
        "vfneg.v" | "vfabs.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs = parse_vreg(inc, regs, 1, false)?;
            let funct6 = if name == "vfneg.v" { 0x09 } else { 0x0A };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs, vs, 1, vd), offset)]);
        }
        "vfcvt.xu.f.v" | "vfcvt.x.f.v" | "vfcvt.f.xu.v" | "vfcvt.f.x.v" | "vfcvt.rtz.xu.f.v" | "vfcvt.rtz.x.f.v"
        | "vfwcvt.xu.f.v" | "vfwcvt.x.f.v" | "vfwcvt.f.xu.v" | "vfwcvt.f.x.v" | "vfwcvt.f.f.v" | "vfwcvt.rtz.xu.f.v" | "vfwcvt.rtz.x.f.v"
        | "vfncvt.xu.f.w" | "vfncvt.x.f.w" | "vfncvt.f.xu.w" | "vfncvt.f.x.w" | "vfncvt.f.f.w" | "vfncvt.rod.f.f.w" | "vfncvt.rtz.xu.f.w" | "vfncvt.rtz.x.f.w" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if name.starts_with("vfwcvt.") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let sel = match name.as_str() {
                "vfcvt.xu.f.v" => 0,
                "vfcvt.x.f.v" => 1,
                "vfcvt.f.xu.v" => 2,
                "vfcvt.f.x.v" => 3,
                "vfcvt.rtz.xu.f.v" => 6,
                "vfcvt.rtz.x.f.v" => 7,
                "vfwcvt.xu.f.v" => 8,
                "vfwcvt.x.f.v" => 9,
                "vfwcvt.f.xu.v" => 10,
                "vfwcvt.f.x.v" => 11,
                "vfwcvt.f.f.v" => 12,
                "vfwcvt.rtz.xu.f.v" => 14,
                "vfwcvt.rtz.x.f.v" => 15,
                "vfncvt.xu.f.w" => 16,
                "vfncvt.x.f.w" => 17,
                "vfncvt.f.xu.w" => 18,
                "vfncvt.f.x.w" => 19,
                "vfncvt.f.f.w" => 20,
                "vfncvt.rod.f.f.w" => 21,
                "vfncvt.rtz.xu.f.w" => 22,
                "vfncvt.rtz.x.f.w" => 23,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_arith(0x12, vm, vs2, sel, 1, vd), offset)]);
        }
        "vmv1r.v" | "vmv2r.v" | "vmv4r.v" | "vmv8r.v" => {
            let count = name[3..4].parse::<u32>().unwrap();
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if vd % count != 0 || vs2 % count != 0 {
                return Err(invalid(format!("'{name}' requires v-registers aligned to {count}")));
            }
            return Ok(vec![MachineCode::new(encode_arith(0x27, vm, vs2, count - 1, 3, vd), offset)]);
        }
        "vcpop.m" | "vpopc.m" | "vfirst.m" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let rd = parse_xreg(inc, regs, 0)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let selector = if matches!(name.as_str(), "vcpop.m" | "vpopc.m") { 16 } else { 17 };
            return Ok(vec![MachineCode::new(encode_arith(0x10, vm, vs2, selector, 2, rd), offset)]);
        }
        "vmsbf.m" | "vmsof.m" | "vmsif.m" | "viota.m" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let selector = match name.as_str() {
                "vmsbf.m" => 1,
                "vmsof.m" => 2,
                "vmsif.m" => 3,
                "viota.m" => 16,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_arith(0x14, vm, vs2, selector, 2, vd), offset)]);
        }
        "vid.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vid.v' cannot write v0"));
            }
            return Ok(vec![MachineCode::new(encode_arith(0x14, vm, 0, 17, 2, vd), offset)]);
        }
        "vmclr.m" | "vmset.m" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let funct6 = if name == "vmclr.m" { 0x1B } else { 0x1F };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vd, vd, 2, vd), offset)]);
        }
        "vmmv.m" | "vmcpy.m" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x19, vm, vs, vs, 2, vd), offset)]);
        }
        "vmnot.m" | "vnot.m" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs = parse_vreg(inc, regs, 1, false)?;
            return Ok(vec![MachineCode::new(encode_arith(0x1D, vm, vs, vs, 2, vd), offset)]);
        }
        "vcompress.vm" => {
            let vm = parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let vs1 = parse_vreg(inc, regs, 2, false)?;
            if vd == vs2 || vd == vs1 {
                return Err(invalid("'vcompress.vm' forbids vd overlapping vs1 or vs2"));
            }
            return Ok(vec![MachineCode::new(encode_arith(0x17, vm, vs2, vs1, 2, vd), offset)]);
        }
        // Chapter 24 Vector BF16 (Zvfbfmin / Zvfbfwma)
        "vfncvtbf16.f.f.w" | "vfwcvtbf16.f.f.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if name == "vfwcvtbf16.f.f.v" && vd == vs2 {
                return Err(invalid("'vfwcvtbf16.f.f.v' forbids identical vd and vs2"));
            }
            let selector = if name == "vfncvtbf16.f.f.w" { 29 } else { 13 };
            return Ok(vec![MachineCode::new(encode_arith(0x12, vm, vs2, selector, 1, vd), offset)]);
        }
        "vfwmaccbf16.vv" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vfwmaccbf16.vv' cannot write v0"));
            }
            let vs1 = parse_vreg(inc, regs, 1, false)?;
            let vs2 = parse_vreg(inc, regs, 2, false)?;
            if vd == vs1 || vd == vs2 {
                return Err(invalid("'vfwmaccbf16.vv' forbids vd overlapping vs1 or vs2"));
            }
            return Ok(vec![MachineCode::new(encode_arith(0x3B, vm, vs2, vs1, 1, vd), offset)]);
        }
        "vfwmaccbf16.vf" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vfwmaccbf16.vf' cannot write v0"));
            }
            let rs1 = parse_freg(inc, regs, 1)?;
            let vs2 = parse_vreg(inc, regs, 2, false)?;
            if vd == vs2 {
                return Err(invalid("'vfwmaccbf16.vf' forbids vd overlapping vs2"));
            }
            return Ok(vec![MachineCode::new(encode_arith(0x3B, vm, vs2, rs1, 5, vd), offset)]);
        }
        // Chapter 30.12.2 Integer zero/sign extension (VXUNARY0: OPMVV funct6 = 0x12, funct3 = 2)
        "vzext.vf8" | "vsext.vf8" | "vzext.vf4" | "vsext.vf4" | "vzext.vf2" | "vsext.vf2" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let selector = match name.as_str() {
                "vzext.vf8" => 2,
                "vsext.vf8" => 3,
                "vzext.vf4" => 4,
                "vsext.vf4" => 5,
                "vzext.vf2" => 6,
                "vsext.vf2" => 7,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_arith(0x12, vm, vs2, selector, 2, vd), offset)]);
        }
        // Chapter 32 Zvbb unary .v operations (OPMVV funct6 = 0x12, funct3 = 2)
        "vbrev8.v" | "vrev8.v" | "vbrev.v" | "vclz.v" | "vctz.v" | "vcpop.v" => {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let selector = match name.as_str() {
                "vbrev8.v" => 8,
                "vrev8.v" => 9,
                "vbrev.v" => 10,
                "vclz.v" => 12,
                "vctz.v" => 13,
                "vcpop.v" => 14,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_arith(0x12, vm, vs2, selector, 2, vd), offset)]);
        }
        // Chapter 32 Vector Crypto element-group 2-reg forms (OP-P opcode 0x77, unmasked vm = 1)
        "vaesdm.vv" | "vaesdm.vs" | "vaesdf.vv" | "vaesdf.vs" | "vaesem.vv" | "vaesem.vs"
        | "vaesef.vv" | "vaesef.vs" | "vaesz.vs" | "vgmul.vv" | "vsm4r.vv" | "vsm4r.vs" => {
            parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let is_vs = name.ends_with(".vs");
            if is_vs && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let funct6 = if is_vs { 0x29 } else { 0x28 };
            let selector = match base {
                "vaesdm" => 0,
                "vaesdf" => 1,
                "vaesem" => 2,
                "vaesef" => 3,
                "vaesz" => 7,
                "vsm4r" => 16,
                "vgmul" => 17,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_op_p(funct6, vs2, selector, vd), offset)]);
        }
        // Chapter 32 Vector Crypto element-group 3-reg forms (OP-P opcode 0x77, unmasked vm = 1)
        "vsm3me.vv" | "vghsh.vv" | "vsha2ms.vv" | "vsha2ch.vv" | "vsha2cl.vv" => {
            parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let vs1 = parse_vreg(inc, regs, 2, false)?;
            if name != "vghsh.vv" && (vd == vs2 || vd == vs1) {
                return Err(invalid(format!("'{name}' forbids vd overlapping vs1 or vs2")));
            }
            let funct6 = match name.as_str() {
                "vsm3me.vv" => 0x20,
                "vghsh.vv" => 0x2C,
                "vsha2ms.vv" => 0x2D,
                "vsha2ch.vv" => 0x2E,
                "vsha2cl.vv" => 0x2F,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_op_p(funct6, vs2, vs1, vd), offset)]);
        }
        // Chapter 32 Vector Crypto element-group .vi forms (OP-P opcode 0x77, unmasked vm = 1, uimm5)
        "vsm4k.vi" | "vaeskf1.vi" | "vaeskf2.vi" | "vsm3c.vi" => {
            parse_vm_bit(inc, &name, false)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if matches!(name.as_str(), "vaeskf2.vi" | "vsm3c.vi") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let uimm5 = parse_imm_range(inc, &name, 0, 31)?;
            let funct6 = match name.as_str() {
                "vsm4k.vi" => 0x21,
                "vaeskf1.vi" => 0x22,
                "vaeskf2.vi" => 0x2A,
                "vsm3c.vi" => 0x2B,
                _ => unreachable!(),
            };
            return Ok(vec![MachineCode::new(encode_op_p(funct6, vs2, uimm5, vd), offset)]);
        }
        _ => {}
    }

    // Carry-in / merge forms with mandatory ', v0' (vm = 0)
    if let Some(op) = name.strip_suffix(".vvm") {
        let funct6 = match op {
            "vadc" => 0x10,
            "vmadc" => 0x11,
            "vsbc" => 0x12,
            "vmsbc" => 0x13,
            "vmerge" => 0x17,
            _ => return Err(invalid(format!("unsupported .vvm instruction '{name}'"))),
        };
        parse_vm_bit(inc, &name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if matches!(op, "vadc" | "vsbc" | "vmerge") && vd == 0 {
            return Err(invalid(format!("'{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let vs1 = parse_vreg(inc, regs, 2, false)?;
        return Ok(vec![MachineCode::new(encode_arith(funct6, 0, vs2, vs1, 0, vd), offset)]);
    }
    if let Some(op) = name.strip_suffix(".vxm") {
        let funct6 = match op {
            "vadc" => 0x10,
            "vmadc" => 0x11,
            "vsbc" => 0x12,
            "vmsbc" => 0x13,
            "vmerge" => 0x17,
            _ => return Err(invalid(format!("unsupported .vxm instruction '{name}'"))),
        };
        parse_vm_bit(inc, &name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if matches!(op, "vadc" | "vsbc" | "vmerge") && vd == 0 {
            return Err(invalid(format!("'{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let rs1 = parse_xreg(inc, regs, 2)?;
        return Ok(vec![MachineCode::new(encode_arith(funct6, 0, vs2, rs1, 4, vd), offset)]);
    }
    if let Some(op) = name.strip_suffix(".vim") {
        let funct6 = match op {
            "vadc" => 0x10,
            "vmadc" => 0x11,
            "vmerge" => 0x17,
            _ => return Err(invalid(format!("unsupported .vim instruction '{name}'"))),
        };
        parse_vm_bit(inc, &name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if matches!(op, "vadc" | "vmerge") && vd == 0 {
            return Err(invalid(format!("'{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let imm5 = parse_imm_range(inc, &name, -16, 15)?;
        return Ok(vec![MachineCode::new(encode_arith(funct6, 0, vs2, imm5, 3, vd), offset)]);
    }
    if name == "vfmerge.vfm" {
        parse_vm_bit(inc, &name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if vd == 0 {
            return Err(invalid("'vfmerge.vfm' cannot write v0"));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let rs1 = parse_freg(inc, regs, 2)?;
        return Ok(vec![MachineCode::new(encode_arith(0x17, 0, vs2, rs1, 5, vd), offset)]);
    }

    // Reduction instructions: vred*.vs (OPMVV funct3=2), vwredsum*.vs (OPIVV funct3=0), vfred*/vfwred* (OPFVV funct3=1)
    if name.ends_with(".vs") {
        let (funct6, funct3) = match base {
            "vredsum" => (0x00, 2),
            "vredand" => (0x01, 2),
            "vredor" => (0x02, 2),
            "vredxor" => (0x03, 2),
            "vredminu" => (0x04, 2),
            "vredmin" => (0x05, 2),
            "vredmaxu" => (0x06, 2),
            "vredmax" => (0x07, 2),
            "vwredsumu" => (0x30, 0),
            "vwredsum" => (0x31, 0),
            "vfredusum" | "vfredsum" => (0x01, 1),
            "vfredosum" => (0x03, 1),
            "vfredmin" => (0x05, 1),
            "vfredmax" => (0x07, 1),
            "vfwredusum" | "vfwredsum" => (0x31, 1),
            "vfwredosum" => (0x33, 1),
            _ => return Err(invalid(format!("unsupported vector reduction '{name}'"))),
        };
        let vm = parse_vm_bit(inc, &name, true)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let vs1 = parse_vreg(inc, regs, 2, false)?;
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, funct3, vd), offset)]);
    }

    // Widening/narrowing .wv / .wx / .wi forms
    if let Some(op) = name.strip_suffix(".wv") {
        let vm = parse_vm_bit(inc, &name, true)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if vm == 0 && vd == 0 {
            return Err(invalid(format!("masked '{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let vs1 = parse_vreg(inc, regs, 2, false)?;
        let (funct6, funct3, forbid_vd_eq_vs1) = match op {
            "vnsrl" => (0x2C, 0, false),
            "vnsra" => (0x2D, 0, false),
            "vnclipu" => (0x2E, 0, false),
            "vnclip" => (0x2F, 0, false),
            "vwaddu" => (0x34, 2, true),
            "vwadd" => (0x35, 2, true),
            "vwsubu" => (0x36, 2, true),
            "vwsub" => (0x37, 2, true),
            "vfwadd" => (0x34, 1, true),
            "vfwsub" => (0x36, 1, true),
            _ => return Err(invalid(format!("unsupported .wv instruction '{name}'"))),
        };
        if forbid_vd_eq_vs1 && vd == vs1 {
            return Err(invalid(format!("'{name}' forbids vd overlapping single-width vs1")));
        }
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, funct3, vd), offset)]);
    }
    if let Some(op) = name.strip_suffix(".wf") {
        let vm = parse_vm_bit(inc, &name, true)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if vm == 0 && vd == 0 {
            return Err(invalid(format!("masked '{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let rs1 = parse_freg(inc, regs, 2)?;
        let funct6 = match op {
            "vfwadd" => 0x34,
            "vfwsub" => 0x36,
            _ => return Err(invalid(format!("unsupported .wf instruction '{name}'"))),
        };
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, rs1, 5, vd), offset)]);
    }
    if let Some(op) = name.strip_suffix(".wx") {
        let vm = parse_vm_bit(inc, &name, true)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if vm == 0 && vd == 0 {
            return Err(invalid(format!("masked '{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let rs1 = parse_xreg(inc, regs, 2)?;
        let (funct6, funct3) = match op {
            "vnsrl" => (0x2C, 4),
            "vnsra" => (0x2D, 4),
            "vnclipu" => (0x2E, 4),
            "vnclip" => (0x2F, 4),
            "vwaddu" => (0x34, 6),
            "vwadd" => (0x35, 6),
            "vwsubu" => (0x36, 6),
            "vwsub" => (0x37, 6),
            _ => return Err(invalid(format!("unsupported .wx instruction '{name}'"))),
        };
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, rs1, funct3, vd), offset)]);
    }
    if let Some(op) = name.strip_suffix(".wi") {
        let vm = parse_vm_bit(inc, &name, true)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        if vm == 0 && vd == 0 {
            return Err(invalid(format!("masked '{name}' cannot write v0")));
        }
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let uimm5 = parse_imm_range(inc, &name, 0, 31)?;
        let funct6 = match op {
            "vnsrl" => 0x2C,
            "vnsra" => 0x2D,
            "vnclipu" => 0x2E,
            "vnclip" => 0x2F,
            _ => return Err(invalid(format!("unsupported .wi instruction '{name}'"))),
        };
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, uimm5, 3, vd), offset)]);
    }

    // Mask-register logic: vm*.mm vd, vs2, vs1 (plus legacy vmandnot.mm/vmornot.mm/vand.mm/vor.mm/vxor.mm)
    if name.ends_with(".mm") {
        let funct6 = match base {
            "vmandn" | "vmandnot" => 0x18,
            "vmand" | "vand" => 0x19,
            "vmor" | "vor" => 0x1A,
            "vmxor" | "vxor" => 0x1B,
            "vmorn" | "vmornot" => 0x1C,
            "vmnand" => 0x1D,
            "vmnor" => 0x1E,
            "vmxnor" => 0x1F,
            _ => return Err(invalid(format!("unsupported vector mask-logic instruction '{name}'"))),
        };
        let vm = parse_vm_bit(inc, &name, false)?;
        let vd = parse_vreg(inc, regs, 0, false)?;
        let vs2 = parse_vreg(inc, regs, 1, false)?;
        let vs1 = parse_vreg(inc, regs, 2, false)?;
        return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, 2, vd), offset)]);
    }

    // .vv / .vx / .vi arithmetic
    if let Some(op) = name.strip_suffix(".vv") {
        if matches!(op, "vmsgt" | "vmsgtu" | "vmsge" | "vmsgeu") {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let va = parse_vreg(inc, regs, 1, false)?;
            let vb = parse_vreg(inc, regs, 2, false)?;
            let funct6 = match op {
                "vmsgtu" => 0x1A,
                "vmsgt" => 0x1B,
                "vmsgeu" => 0x1C,
                _ => 0x1D,
            };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vb, va, 0, vd), offset)]);
        }
        if matches!(op, "vmfgt" | "vmfge") {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let va = parse_vreg(inc, regs, 1, false)?;
            let vb = parse_vreg(inc, regs, 2, false)?;
            let funct6 = if op == "vmfgt" { 0x1B } else { 0x19 };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vb, va, 1, vd), offset)]);
        }
        if let Some((funct6, allow_mask, is_mask_dest)) = opiv_funct6(op) {
            let vm = parse_vm_bit(inc, &name, allow_mask)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && !is_mask_dest && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let vs1 = parse_vreg(inc, regs, 2, false)?;
            if matches!(op, "vwsll" | "vrgather" | "vrgatherei16") && (vd == vs2 || vd == vs1) {
                return Err(invalid(format!("'{name}' forbids vd overlapping vs1 or vs2")));
            }
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, 0, vd), offset)]);
        }
        if let Some((funct6, is_macc)) = opmv_funct6(op) {
            if op == "vwmaccus" {
                return Err(invalid("'vwmaccus' only supports .vx form"));
            }
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let (vs2, vs1) = if is_macc {
                (parse_vreg(inc, regs, 2, false)?, parse_vreg(inc, regs, 1, false)?)
            } else {
                (parse_vreg(inc, regs, 1, false)?, parse_vreg(inc, regs, 2, false)?)
            };
            if op.starts_with("vw") && (vd == vs2 || vd == vs1) {
                return Err(invalid(format!("'{name}' forbids vd overlapping vs1 or vs2")));
            }
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, 2, vd), offset)]);
        }
        if let Some((funct6, is_macc, is_mask_dest, is_widening)) = opf_funct6(op, false) {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && !is_mask_dest && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let (vs2, vs1) = if is_macc {
                (parse_vreg(inc, regs, 2, false)?, parse_vreg(inc, regs, 1, false)?)
            } else {
                (parse_vreg(inc, regs, 1, false)?, parse_vreg(inc, regs, 2, false)?)
            };
            if is_widening && (vd == vs2 || vd == vs1) {
                return Err(invalid(format!("'{name}' forbids vd overlapping vs1 or vs2")));
            }
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs1, 1, vd), offset)]);
        }
    }

    if let Some(op) = name.strip_suffix(".vf") {
        if let Some((funct6, is_macc, is_mask_dest, is_widening)) = opf_funct6(op, true) {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && !is_mask_dest && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let (vs2, rs1) = if is_macc {
                (parse_vreg(inc, regs, 2, false)?, parse_freg(inc, regs, 1)?)
            } else {
                (parse_vreg(inc, regs, 1, false)?, parse_freg(inc, regs, 2)?)
            };
            if (is_widening || op == "vfslide1up") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, rs1, 5, vd), offset)]);
        }
    }

    if let Some(op) = name.strip_suffix(".vx") {
        if let Some((funct6, allow_mask, is_mask_dest)) = opiv_funct6(op) {
            let vm = parse_vm_bit(inc, &name, allow_mask)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && !is_mask_dest && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if matches!(op, "vwsll" | "vrgather" | "vslideup") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let rs1 = parse_xreg(inc, regs, 2)?;
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, rs1, 4, vd), offset)]);
        }
        if let Some((funct6, is_macc)) = opmv_funct6(op) {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let (vs2, rs1) = if is_macc {
                (parse_vreg(inc, regs, 2, false)?, parse_xreg(inc, regs, 1)?)
            } else {
                (parse_vreg(inc, regs, 1, false)?, parse_xreg(inc, regs, 2)?)
            };
            if (op.starts_with("vw") || op == "vslide1up") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, rs1, 6, vd), offset)]);
        }
    }

    if let Some(op) = name.strip_suffix(".vi") {
        if matches!(op, "vmslt" | "vmsltu" | "vmsge" | "vmsgeu") {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let imm = parse_raw_imm_range(inc, &name, -15, 16)?;
            if imm == 0 && matches!(op, "vmsltu" | "vmsgeu") {
                let funct6 = if op == "vmsltu" { 0x19 } else { 0x18 };
                return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, vs2, 0, vd), offset)]);
            }
            let funct6 = match op {
                "vmsltu" => 0x1C,
                "vmslt" => 0x1D,
                "vmsgeu" => 0x1E,
                _ => 0x1F,
            };
            let simm5 = ((imm - 1) as u32) & 0x1f;
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, simm5, 3, vd), offset)]);
        }
        if op == "vror" {
            let vm = parse_vm_bit(inc, &name, true)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && vd == 0 {
                return Err(invalid("masked 'vror.vi' cannot write v0"));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            let uimm6 = parse_raw_imm_range(inc, &name, 0, 63)? as u32;
            let funct6 = 0x14 | ((uimm6 >> 5) & 1);
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, uimm6 & 0x1f, 3, vd), offset)]);
        }
        if let Some((funct6, allow_mask, is_mask_dest)) = opiv_funct6(op) {
            let vm = parse_vm_bit(inc, &name, allow_mask)?;
            let vd = parse_vreg(inc, regs, 0, false)?;
            if vm == 0 && !is_mask_dest && vd == 0 {
                return Err(invalid(format!("masked '{name}' cannot write v0")));
            }
            let vs2 = parse_vreg(inc, regs, 1, false)?;
            if matches!(op, "vwsll" | "vrgather" | "vslideup") && vd == vs2 {
                return Err(invalid(format!("'{name}' forbids identical vd and vs2")));
            }
            let unsigned_imm = matches!(
                op,
                "vsll" | "vsrl" | "vsra" | "vssrl" | "vssra" | "vwsll" | "vrgather" | "vslideup" | "vslidedown"
            );
            let imm5 = if unsigned_imm {
                parse_imm_range(inc, &name, 0, 31)?
            } else {
                parse_imm_range(inc, &name, -16, 15)?
            };
            return Ok(vec![MachineCode::new(encode_arith(funct6, vm, vs2, imm5, 3, vd), offset)]);
        }
    }

    Err(invalid(format!("unsupported vector instruction '{name}'")))
}
