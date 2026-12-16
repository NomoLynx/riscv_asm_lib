use super::{
    asm_error::AsmError,
    basic_instruction_extensions::BasicInstructionExtensions,
    code_option::option::CodeOption,
    instruction::Instruction,
    register::Register,
};

fn invalid(message: impl Into<String>) -> AsmError {
    AsmError::GeneralError((file!(), line!()).into(), message.into())
}

fn double_fp_operand_slots<'a>(name: &str, inc: &'a Instruction) -> Vec<Option<&'a String>> {
    match name {
        "fmadd.d" | "fmsub.d" | "fnmadd.d" | "fnmsub.d" => {
            vec![inc.get_r0(), inc.get_r1(), inc.get_r2(), inc.get_r3()]
        }
        "fadd.d" | "fsub.d" | "fmul.d" | "fdiv.d" | "fsgnj.d" | "fsgnjn.d" | "fsgnjx.d"
        | "fmin.d" | "fmax.d" | "fminm.d" | "fmaxm.d" => {
            vec![inc.get_r0(), inc.get_r1(), inc.get_r2()]
        }
        "fsqrt.d" | "fround.d" | "froundnx.d" => vec![inc.get_r0(), inc.get_r1()],
        "feq.d" | "flt.d" | "fle.d" | "fleq.d" | "fltq.d" => vec![inc.get_r1(), inc.get_r2()],
        "fclass.d" | "fcvt.w.d" | "fcvt.wu.d" | "fcvt.s.d" | "fcvt.h.d" | "fcvtmod.w.d" => {
            vec![inc.get_r1()]
        }
        "fcvt.d.w" | "fcvt.d.wu" | "fcvt.d.s" | "fcvt.d.h" | "fli.d" => vec![inc.get_r0()],
        _ => Vec::new(),
    }
}

pub(super) fn validate(
    inc: &Instruction,
    regs: &Register,
    build_target: u8,
    option: &CodeOption,
) -> Result<(), AsmError> {
    let lower = inc.get_name().to_ascii_lowercase();

    if build_target == 4 {
        if matches!(
            lower.as_str(),
            "lwu"
                | "addiw"
                | "sext.w"
                | "slliw"
                | "srliw"
                | "sraiw"
                | "addw"
                | "subw"
                | "sllw"
                | "srlw"
                | "sraw"
                | "mulw"
                | "divw"
                | "divuw"
                | "remw"
                | "remuw"
        ) {
            return Err(invalid(format!(
                "'{lower}' is RV64-only and not valid for RV32"
            )));
        }
        if matches!(lower.as_str(), "slli" | "srli" | "srai") {
            if let Ok(raw_imm) = inc.imm_to_i64() {
                let shamt = if lower == "srai" { raw_imm & !0x400 } else { raw_imm };
                if !(0..32).contains(&shamt) {
                    return Err(invalid(format!(
                        "RV32 '{lower}' shift amount must be in [0,31], got {shamt}"
                    )));
                }
            }
        }
        for slot in double_fp_operand_slots(&lower, inc).into_iter().flatten() {
            if Register::is_integer_register_name(slot) {
                let reg_num = regs.get_register_value(Some(slot))?;
                if reg_num % 2 != 0 {
                    return Err(invalid(format!(
                        "RV32 Zdinx requires an even integer register pair for '{lower}', got '{slot}'"
                    )));
                }
            }
        }
    } else if matches!(lower.as_str(), "slli" | "srli" | "srai" | "slliw" | "srliw" | "sraiw") {
        if let Ok(raw_imm) = inc.imm_to_i64() {
            let shamt = if matches!(lower.as_str(), "srai" | "sraiw") {
                raw_imm & !0x400
            } else {
                raw_imm
            };
            let max_bits = if lower.ends_with('w') { 32 } else { 64 };
            if !(0..max_bits).contains(&shamt) {
                return Err(invalid(format!(
                    "'{lower}' shift amount must be in [0,{}], got {shamt}",
                    max_bits - 1
                )));
            }
        }
    }

    if !option.has_zfinx() {
        return Ok(());
    }

    if matches!(
        lower.as_str(),
        "flw"
            | "fsw"
            | "fld"
            | "fsd"
            | "flh"
            | "fsh"
            | "flq"
            | "fsq"
            | "fmv.x.w"
            | "fmv.w.x"
            | "fmv.x.s"
            | "fmv.s.x"
            | "fmv.x.d"
            | "fmv.d.x"
            | "fmv.x.h"
            | "fmv.h.x"
            | "fmvh.x.d"
            | "fmvp.d.x"
            | "fmvh.x.q"
            | "fmvp.q.x"
            | "c.flw"
            | "c.flwsp"
            | "c.fsw"
            | "c.fswsp"
            | "c.fld"
            | "c.fldsp"
            | "c.fsd"
            | "c.fsdsp"
    ) {
        return Err(invalid(format!(
            "'{lower}' is not supported when Z*inx integer-register FP mode is enabled"
        )));
    }

    for slot in [inc.get_r0(), inc.get_r1(), inc.get_r2(), inc.get_r3()]
        .into_iter()
        .flatten()
    {
        if Register::is_float_register_name(slot) {
            return Err(invalid(format!(
                "Z*inx requires integer x-registers on '{lower}', got floating-point register '{slot}'"
            )));
        }
    }

    if matches!(
        inc.get_extension_type(),
        BasicInstructionExtensions::RvfInstructions
            | BasicInstructionExtensions::Rvf64128Instructions
            | BasicInstructionExtensions::RvZfaInstructions
            | BasicInstructionExtensions::RvSysCmoQInstructions
    ) {
        if lower.ends_with(".q") || lower.starts_with("fcvt.q.") {
            return Err(invalid(format!(
                "quad-precision '{lower}' has no ratified Z*inx extension"
            )));
        }
        let touches_d = lower.ends_with(".d") || lower.starts_with("fcvt.d.");
        if touches_d && !option.has_zdinx() {
            return Err(invalid(format!(
                "'{lower}' requires .option arch, +zdinx in integer-register FP mode"
            )));
        }
        let touches_h = lower.ends_with(".h") || lower.starts_with("fcvt.h.");
        if touches_h {
            if matches!(lower.as_str(), "fcvt.s.h" | "fcvt.h.s" | "fcvt.d.h" | "fcvt.h.d") {
                if !(option.has_zhinx() || option.has_zhinxmin()) {
                    return Err(invalid(format!(
                        "'{lower}' requires .option arch, +zhinx or +zhinxmin in integer-register FP mode"
                    )));
                }
            } else if !option.has_zhinx() {
                return Err(invalid(format!(
                    "'{lower}' requires full .option arch, +zhinx (not minimal Zhinxmin)"
                )));
            }
        }
    }

    Ok(())
}
