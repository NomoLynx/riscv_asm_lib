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

pub(super) fn validate(
    inc: &Instruction,
    regs: &Register,
    option: &CodeOption,
) -> Result<(), AsmError> {
    if !option.has_rve() {
        return Ok(());
    }

    let lower = inc.get_instruction_name().to_ascii_lowercase();
    for slot in [inc.get_r0(), inc.get_r1(), inc.get_r2(), inc.get_r3()]
        .into_iter()
        .flatten()
    {
        if Register::is_integer_register_name(slot) {
            let reg_num = regs.get_register_value(Some(slot))?;
            if !(0..16).contains(&reg_num) {
                return Err(invalid(format!(
                    "RVE mode allows only integer registers x0..x15 on '{lower}', got '{slot}' (x{reg_num})"
                )));
            }
        }
    }

    if inc.get_extension_type() == &BasicInstructionExtensions::RvZcInstructions
        && matches!(lower.as_str(), "cm.push" | "cm.pop" | "cm.popret" | "cm.popretz")
    {
        if let Some(rlist) = inc.option.as_deref() {
            let inner = rlist
                .trim()
                .trim_start_matches('{')
                .trim_end_matches('}');
            for part in inner.split(',') {
                let token = part.trim();
                for endpoint in token.split('-') {
                    let name = endpoint.trim();
                    if Register::is_integer_register_name(name) {
                        let reg_string = name.to_string();
                        let reg_num = regs.get_register_value(Some(&reg_string))?;
                        if !(0..16).contains(&reg_num) {
                            return Err(invalid(format!(
                                "RVE mode allows only integer registers x0..x15 in '{lower}' register list, got '{name}' (x{reg_num})"
                            )));
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
