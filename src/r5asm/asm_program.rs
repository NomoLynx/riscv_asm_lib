use std::collections::{HashMap, HashSet};

use core_utils::diagnostics::current_reporter;
use parser_lib::common::pascal;
use pest::iterators::Pair;

use core_utils::traits::generate_code::GenerateCode;
use crate::r5asm::code_option::extension::Ext;
use crate::r5asm::code_option::option::CodeOption;
use crate::r5asm::code_option::option_operation::OptionOperation;

use super::basic_instruction_extensions::BasicInstructionExtensions;
use super::code_gen_config::CodeGenConfiguration;
use super::diagnostics;
use super::compact_inc::get_machine_code_from_compact_inc_with_zclsd;
use super::directive::{Directive, DirectiveName};
use super::dynamic_structure::{ELFDynamicStructure, ELFPLTSection};
use super::external_label::ExternalLabel;
use super::imm::Imm;
use super::imm_macro::ImmMacro;
use super::instruction::Instruction;
use super::label_offset::{LabelOffsetTable, LabelOffsetTableEntry, LabelTable};
use super::linker_layout::{self, LinkerLayout, PAGE_SIZE};
use super::elf_file::code_section::CodeSection;
use super::elf_file::data_section::ReadOnlySection;
use super::elf_file::data_section::DataSection;
use super::elf_file::traits::ToMarkdown as ElfToMarkdown;
use super::elf_section::*;
use super::elf_file::*;
use super::machinecode::MachineCode;
use super::round_to_usize;
use super::opcode::OpCode;
use super::r5asm_pest::{EquTable, InstructionRegisterName, InstructionTypes, Rule, SectionItem, SectionItem2};
use super::register::Register;
use super::section::Section;
use super::traits::{SectionSizeTrait, ToMarkdown};
use super::vector_incs::vector_emitter::emit_vector_instruction;
use super::{OPTIMIZE_CODE_GEN, asm_error::*, reverse_string};
use core_utils::debug::*;
use core_utils::filesystem::write_binary_to_file;

#[derive(Debug, Clone)]
pub struct AsmProgram {
    sections : Vec<Section>,
    options: Vec<CodeOption>,
    leading_weak: Vec<Directive>,
    /// Object text laid out for linker relaxation: worst-case alignment and relocated branches.
    linker_relaxable: bool,
}

struct TextWordContext<'a> {
    labels: &'a HashMap<String, usize>,
    location: usize,
}

impl parser_lib::expr_lang::ExpressionContextTrait for TextWordContext<'_> {
    fn get_value(&self, identifier: &str) -> Option<super::ExprValue> {
        let address = if identifier == "." {
            self.location
        } else {
            *self.labels.get(identifier)?
        };
        i64::try_from(address).ok().map(super::ExprValue::from_i64)
    }
}

#[derive(Clone)]
struct TrackedSymbolicBranch {
    item_idx: usize,
    label: String,
    uncompressed_base: Option<Instruction>,
}

enum BranchWidenAction {
    WidenTo4B(Instruction, String),
    ExpandFar(Instruction, String),
}

/// `.option` state that applies to the instructions following it, restored by `push`/`pop`.
#[derive(Clone, Copy)]
struct CodeState {
    relax: bool,
    compress: bool,
}

impl AsmProgram {
    fn apply_code_option(
        token: &str,
        state: &mut CodeState,
        stack: &mut Vec<CodeState>,
    ) -> Result<(), AsmError> {
        match token {
            "relax" => state.relax = true,
            "norelax" => state.relax = false,
            "rvc" => state.compress = true,
            "norvc" => state.compress = false,
            "push" => stack.push(*state),
            "pop" => {
                *state = stack.pop().ok_or_else(|| AsmError::GeneralError(
                    (file!(), line!()).into(),
                    ".option pop without a matching .option push".to_string(),
                ))?;
            }
            _ => {}
        }
        Ok(())
    }

    pub (crate) fn from_pair(pair:&Pair<Rule>, config:&mut CodeGenConfiguration) -> Result<Self, AsmError> {
        let pairs = pair.to_owned().into_inner().into_iter().map(|x| (x.as_rule(), x)).collect::<Vec<_>>();
        
        let mut sections = Vec::default();
        let mut options = Vec::default();
        let mut leading_weak = Vec::new();
        let mut code_state = CodeState { relax: true, compress: true };
        let mut code_state_stack = Vec::new();

        for (r, p) in pairs {
            match r {
                Rule::global_option => {
                    for param in p.clone().into_inner().filter(|p| p.as_rule() == Rule::option_directive_param) {
                        Self::apply_code_option(param.as_str(), &mut code_state, &mut code_state_stack)?;
                    }
                    let items_vec = p.into_inner()
                        .map(|x| (x.as_rule(), x))
                        .collect::<Vec<_>>();
                    let items = items_vec.as_slice();

                    match items {
                        [(Rule::option_directive_name, _p), (Rule::option_arch, p2)] => {
                            let mut option = CodeOption::default();
                            option.apply_option_arch(&p2, config.get_xlen());
                            option.recompute(config.get_xlen());
                            options.push(option);
                        }
                        [(Rule::option_directive_name, _p), params@..] => {
                            let mut option = CodeOption::default();
                            for (rule, param) in params {
                                assert!(*rule == Rule::option_directive_param);

                                let param_str = param.as_str();
                                match param_str {
                                    "pic" => option.set_pic(true),
                                    "nopic" => option.set_pic(false),
                                    "relax" => option.set_relax(true),
                                    "norelax" => option.set_relax(false),
                                    "rvc" => option.add_compact(),
                                    "norvc" => option.remove_compact(),
                                    "pop" |
                                    "push" => { 
                                        let op = OptionOperation::from_str(param_str);
                                        if let Some(op) = op {
                                            option.set_operation(Some(op));
                                        }
                                        else {
                                            return Err(AsmError::GeneralError(
                                                (file!(), line!()).into(),
                                                format!("unknown option operation '{}'", param_str),
                                            ));
                                        }
                                    }
                                    _ => return Err(AsmError::GeneralError(
                                        (file!(), line!()).into(),
                                        format!("unknown option parameter '{}'", param_str),
                                    )),
                                }
                            }

                            option.recompute(config.get_xlen());
                            options.push(option);
                        }
                        _ => return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            format!("unknown option format"),
                        )),
                    }
                },
                Rule::weak_directive => leading_weak.push(Directive::from_pair(&p, config)?),
                Rule::section => {
                    if let Some(mut section) = Section::from_pair(&p, config)? {
                        let local_vendor_option = section.get_all_items().iter()
                            .filter_map(|item| item.get_directive())
                            .filter(|directive| directive.get_name() == &DirectiveName::Option)
                            .flat_map(|directive| directive.get_parameters().iter())
                            .flat_map(|param| param.split(',').map(str::trim))
                            .find_map(|token| match token {
                                "+xtheadba" | "-xtheadba" => Some("XTheadBa"),
                                "+xtheadbb" | "-xtheadbb" => Some("XTheadBb"),
                                _ => None,
                            });
                        if let Some(extension) = local_vendor_option {
                            return Err(AsmError::GeneralError(
                                (file!(), line!()).into(),
                                format!("{extension} is a whole-file option; set it before the first section"),
                            ));
                        }
                        for item in section.get_all_items_mut() {
                            if let Some(directive) = item.get_directive() {
                                if directive.get_name() == &DirectiveName::Option {
                                    for token in directive.get_parameters().iter()
                                        .flat_map(|param| param.split(',').map(str::trim))
                                    {
                                        Self::apply_code_option(token, &mut code_state, &mut code_state_stack)?;
                                    }
                                }
                            }
                            if let Some(inc) = item.get_inc_mut() {
                                inc.relaxation_enabled = code_state.relax;
                                inc.compression_enabled = code_state.compress;
                            }
                        }
                        sections.push(section);
                    }
                },
                _ => {}
            }
        }

        Self::bind_numeric_labels(&mut sections)?;
        Ok(Self {
            sections,
            options,
            leading_weak,
            linker_relaxable: false,
        })
    }

    fn numeric_label_number(label: &str) -> Option<&str> {
        if label.is_empty() || !label.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number = label.trim_start_matches('0');
        Some(if number.is_empty() { "0" } else { number })
    }

    fn bind_numeric_labels(sections: &mut [Section]) -> Result<(), AsmError> {
        const PREFIX: &str = ".Lr5asm_num_";
        let mut used = HashSet::new();
        for item in sections.iter().flat_map(|section| section.get_all_items()) {
            let names = [
                item.get_label().map(String::as_str),
                item.get_directive().and_then(|d| d.get_equ()).map(|(name, _)| name.as_str()),
                item.get_inc().and_then(|inc| match inc.get_imm()? {
                    Imm::Value(value) => Some(value.as_str()),
                    Imm::ImmMacro(_) => None,
                }),
            ];
            used.extend(names.into_iter().flatten().filter(|name| name.starts_with(PREFIX)).map(str::to_owned));
        }

        // Resolve by source order, rather than address: consecutive labels and
        // the instruction immediately after a label can have the same address.
        let mut definitions: HashMap<String, Vec<((usize, usize), String)>> = HashMap::new();
        for (section_index, section) in sections.iter_mut().enumerate() {
            for (item_index, item) in section.get_all_items_mut().iter_mut().enumerate() {
                if let Some(number) = item.get_label().and_then(|name| Self::numeric_label_number(name)) {
                    let mut symbol = format!("{PREFIX}{section_index}_{item_index}");
                    while !used.insert(symbol.clone()) {
                        symbol.push('_');
                    }
                    definitions.entry(number.to_owned()).or_default()
                        .push(((section_index, item_index), symbol.clone()));
                    item.set_label(&symbol);
                }
            }
        }
        for (section_index, section) in sections.iter_mut().enumerate() {
            for (item_index, item) in section.get_all_items_mut().iter_mut().enumerate() {
                let Some(Imm::Value(reference)) = item.get_inc().and_then(Instruction::get_imm) else { continue };
                let (number, forward) = if let Some(number) = reference.strip_suffix('f') {
                    (number, true)
                } else if let Some(number) = reference.strip_suffix('b') {
                    (number, false)
                } else {
                    continue;
                };
                let Some(number) = Self::numeric_label_number(number) else { continue };
                let target = definitions.get(number).and_then(|labels| {
                    let next = labels.partition_point(|(position, _)| *position < (section_index, item_index));
                    let index = if forward { next } else { next.checked_sub(1)? };
                    labels.get(index).map(|(_, name)| name.as_str())
                });
                let Some(target) = target else {
                    let message = format!("no {} definition for numeric label '{reference}'",
                        if forward { "following" } else { "preceding" });
                    diagnostics::note_failure("ASM_LOCAL_LABEL", &message, item.get_source().cloned(), None);
                    return Err(AsmError::NoFound((file!(), line!()).into(), message));
                };
                if let Some(instruction) = item.get_inc_mut() {
                    instruction.set_imm_value(target);
                }
            }
        }
        Ok(())
    }

    fn calculate_options(&self) -> CodeOption {
        let mut result = CodeOption::empty();
        for option in self.options.iter() {
            result = result + option.clone();
        }
        for section in &self.sections {
            for item in section.get_all_items() {
                if let SectionItem::Directive(directive) = item.get_item() {
                    if directive.get_name() == &DirectiveName::Option {
                        for param in directive.get_parameters() {
                            for token in param.split(',').map(str::trim) {
                                if (token.starts_with('+') || token.starts_with('-')) && token.len() > 1 {
                                    result.apply_arch_ext(token);
                                }
                            }
                        }
                    }
                }
            }
        }

        result
    }

    /// validate the section instruction semantics
    pub (crate) fn validate_section_semantics(&self) -> Result<(), AsmError> {
        for section in &self.sections {
            match section.get_section_type() {
                SectionType::Data | SectionType::Readonlydata | SectionType::Bss => {
                    for item in section.get_all_items() {
                        if let SectionItem::Instruction(instruction) = item.get_item() {
                            diagnostics::note_source(item.get_source().cloned());
                            return Err(AsmError::GeneralError(
                                (file!(), line!()).into(),
                                format!(
                                    "instruction '{}' is not allowed in {} section",
                                    instruction.get_instruction_name(),
                                    section.get_section_type().generate_code_string()
                                ),
                            ));
                        }
                    }
                }
                SectionType::Text => {
                    let option = self.calculate_options();
                    assert!(!option.is_effective_empty());

                    for item in section.get_all_items() {
                        if let SectionItem::Directive(directive) = item.get_item() {
                            if directive.is_data_definition_directive()
                                && !(option.has_zcmt_text_words() && directive.get_name() == &DirectiveName::Word)
                            {
                                diagnostics::note_source(item.get_source().cloned());
                                return Err(AsmError::GeneralError(
                                    (file!(), line!()).into(),
                                    format!(
                                        "data directive '{}' is not allowed in {} section",
                                        directive.get_name().generate_code_string(),
                                        section.get_section_type().generate_code_string()
                                    ),
                                ));
                            }

                            if directive.is_extern() {
                                diagnostics::note_source(item.get_source().cloned());
                                return Err(AsmError::GeneralError(
                                    (file!(), line!()).into(),
                                    format!("extern is not allowed in {} section", 
                                        section.get_section_type().generate_code_string())
                                    )
                                );
                            }
                        }
                    }

                    for inc2 in section.get_all_items() {
                        if let Some(inc) = inc2.get_inc() {
                            if inc.get_extension_type().is_pseudoinstructions() ||
                               inc.get_extension_type().is_unknown() {
                                continue;
                            }
                            
                            let extension = super::meta::instruction_register_meta::InstructionRegisterMeta::get_inc_extension(inc);
                            if !extension.is_empty() {
                                let exts = extension.iter()
                                                            .map(|x| pascal(x).into())
                                                            .collect::<Vec<_>>();
                                let inc_contains_ext = exts.iter().any(|x| option.contains_extension(*x));
                                if !inc_contains_ext {
                                    let current_extset = option.get_effective();
                                    let exts_str = if exts.is_empty() {
                                        String::from("None")
                                    } else {
                                        exts.iter().map(|x| format!("{x:?}")).collect::<Vec<_>>().join(", ")
                                    };
                                    let err_msg = format!("{inc} requires '{exts_str}' but current extensions are '{current_extset}'", );
                                    diagnostics::note_source(inc2.get_source().cloned());
                                    return Err(AsmError::GeneralError((file!(), line!()).into(), 
                                        err_msg));
                                }
                            }
                            else {
                                warn_string(format!("cannot find extension info for '{inc}'"));
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// Check if the assembly program contains any external symbols.
    fn contains_external_symbol(&self) -> bool {
        self.sections.iter()
            .any(|x| x.contains_external_symbol())
    }

    /// Check if the assembly program contains any global directives.
    fn contains_global_directive(&self) -> bool {
        self.sections.iter()
            .any(|x| x.contains_global_directive())
    }

    fn validate_htif_compatibility(&self, config: &CodeGenConfiguration) -> Result<(), AsmError> {
        let linker_cfg = config.get_linker_config();
        if !linker_cfg.get_enable_htif() {
            return Ok(());
        }
        if linker_cfg.get_is_build_lib() {
            return Err(AsmError::GeneralError(
                (file!(), line!()).into(),
                "HTIF protocol cannot be enabled when building a shared library (is_build_lib = true)".to_string(),
            ));
        }
        if !linker_cfg.get_needed_libs().is_empty() {
            return Err(AsmError::GeneralError(
                (file!(), line!()).into(),
                "HTIF protocol cannot be combined with dynamic needed_libs".to_string(),
            ));
        }
        if self.contains_external_symbol() {
            return Err(AsmError::GeneralError(
                (file!(), line!()).into(),
                "HTIF protocol supports static bare-metal executables only and cannot be combined with .extern symbols".to_string(),
            ));
        }
        Ok(())
    }

    /// Ensure `.data` exists and contains 64-byte-aligned, 8-byte zero-initialized `tohost` and `fromhost` symbols.
    pub(crate) fn ensure_htif_data_symbols(&mut self) -> Result<(), AsmError> {
        let mut missing: Vec<&'static str> = Vec::new();
        for sym in ["tohost", "fromhost"] {
            let mut data_count = 0usize;
            for section in &self.sections {
                for item in section.get_all_items() {
                    if item.get_label().map(|s| s.as_str()) == Some(sym) {
                        if section.get_section_type() != SectionType::Data {
                            return Err(AsmError::GeneralError(
                                (file!(), line!()).into(),
                                format!(
                                    "HTIF symbol '{sym}' must be defined in .data section, found in {}",
                                    section.get_section_type().generate_code_string()
                                ),
                            ));
                        }
                        data_count += 1;
                    }
                }
            }
            if data_count > 1 {
                return Err(AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("HTIF symbol '{sym}' is defined multiple times in .data section"),
                ));
            }
            if data_count == 0 {
                missing.push(sym);
            }
        }

        if missing.is_empty() {
            return Ok(());
        }

        let data_idx = match self
            .sections
            .iter()
            .rposition(|s| s.get_section_type() == SectionType::Data)
        {
            Some(idx) => idx,
            None => {
                self.sections.push(Section::new_empty_data_section());
                self.sections.len() - 1
            }
        };

        let data_section = &mut self.sections[data_idx];
        let items = data_section.get_all_items_mut();
        for sym in missing {
            items.push(SectionItem2::new(
                0,
                SectionItem::Directive(Directive::new(".align", vec!["6".to_string()]).unwrap()),
            ));
            items.push(SectionItem2::new(0, SectionItem::new_label(sym)));
            items.push(SectionItem2::new(
                0,
                SectionItem::Directive(Directive::new(".globl", vec![sym.to_string()]).unwrap()),
            ));
            items.push(SectionItem2::new(
                0,
                SectionItem::Directive(
                    Directive::new(".type", vec![sym.to_string(), "@object".to_string()]).unwrap(),
                ),
            ));
            items.push(SectionItem2::new(
                0,
                SectionItem::Directive(Directive::new(".dword", vec!["0".to_string()]).unwrap()),
            ));
            items.push(SectionItem2::new(
                0,
                SectionItem::Directive(
                    Directive::new(".size", vec![sym.to_string(), "8".to_string()]).unwrap(),
                ),
            ));
        }
        data_section.update_item_offset()?;
        data_section.create_label_and_offset_table();

        Ok(())
    }

    fn update_all_section_offsets_with_text_base(&mut self, text_base: usize) -> Result<usize, AsmError> {
        let mut current_text_offset = text_base;
        for section in self.sections.iter_mut() {
            if section.get_section_type() == SectionType::Text {
                section.set_offset(current_text_offset);
                section.update_offset_checked()?;
                current_text_offset = current_text_offset.checked_add(section.get_section_length())
                    .ok_or_else(Section::address_overflow)?;
            } else {
                section.set_offset(0);
                section.update_item_offset()?;
            }
        }
        Ok(current_text_offset - text_base)
    }

    fn generate_unified_text_labels(&self) -> LabelOffsetTable {
        let mut table = LabelOffsetTable::default();
        let mut seq = 0usize;
        for section in self.sections.iter().filter(|s| s.get_section_type() == SectionType::Text) {
            for item in section.get_all_items() {
                if item.is_label() {
                    if let Some(label) = item.get_label() {
                        let related = item.get_related_label().unwrap_or_default();
                        table.add_entry(label.to_string(), item.get_offset(), seq, &related);
                        seq += 1;
                    }
                } else if let Some(directive) = item.get_directive() {
                    if let Some(ext) = directive.get_extern_label() {
                        table.add_entry(ext.to_string(), item.get_offset(), seq, "");
                        seq += 1;
                    }
                }
            }
        }
        table
    }

    /// Branch targets for this build: text labels plus, when it emits a PLT, the estimated
    /// entry addresses of `.extern` symbols so calls to them can relax.
    fn branch_target_labels(&self, has_plt: bool) -> LabelOffsetTable {
        let mut table = self.generate_unified_text_labels();
        if has_plt {
            let text_size = self.sections.iter()
                .filter(|section| section.get_section_type() == SectionType::Text)
                .map(Section::get_section_length).sum();
            self.append_plt_labels(&mut table, text_size, 0);
        }
        table
    }

    fn append_plt_labels(&self, table: &mut LabelOffsetTable, text_end: usize, text_base: usize) {
        let mut plt = ELFPLTSection::default();
        plt.set_offset((0x1000 + text_end - text_base) as u64);
        plt.set_virtual_address((text_base + plt.get_offset() as usize - 0x1000) as u64);
        for (index, symbol) in self.get_external_symbols().into_iter().enumerate() {
            plt.add_symbol();
            let address = plt.get_virtual_address_of_entry(index)
                .expect("PLT entry was just added") as usize;
            table.add_entry(symbol.get_name().to_string(), address, table.entries().len(), "");
        }
    }

    fn has_text_align_above_page(&self) -> bool {
        self.sections
            .iter()
            .filter(|s| s.get_section_type() == SectionType::Text)
            .flat_map(|s| s.get_all_items().iter())
            .any(|item| item.get_align().is_some_and(|pow| pow > 12))
    }

    fn simulate_text_offsets_and_labels(
        &self,
        text_base: usize,
        has_plt: bool,
    ) -> Result<(Vec<Vec<usize>>, LabelOffsetTable), AsmError> {
        let mut table = LabelOffsetTable::default();
        let mut per_section_offsets = Vec::new();
        let mut cursor = text_base;
        let mut seq = 0usize;
        for section in self.sections.iter().filter(|s| s.get_section_type() == SectionType::Text) {
            let items = section.get_all_items();
            let mut offsets = Vec::with_capacity(items.len());
            for item in items {
                offsets.push(cursor);
                if item.is_label() {
                    if let Some(label) = item.get_label() {
                        let related = item.get_related_label().unwrap_or_default();
                        table.add_entry(label.to_string(), cursor, seq, &related);
                        seq += 1;
                    }
                } else if let Some(directive) = item.get_directive() {
                    if let Some(ext) = directive.get_extern_label() {
                        table.add_entry(ext.to_string(), cursor, seq, "");
                        seq += 1;
                    }
                }
                cursor = cursor.checked_add(Section::item_size_at(item, cursor)?)
                    .ok_or_else(Section::address_overflow)?;
            }
            per_section_offsets.push(offsets);
        }
        if has_plt {
            self.append_plt_labels(&mut table, cursor, text_base);
        }
        Ok((per_section_offsets, table))
    }

    fn compact_branch_fits(inc: &Instruction, disp: i64) -> bool {
        if (disp & 1) != 0 {
            return false;
        }
        match inc.name.to_ascii_lowercase().as_str() {
            "c.beqz" | "c.bnez" | "c.bltz" | "c.bgez" => (-256..=254).contains(&disp),
            "c.j" | "c.jal" => (-2048..=2046).contains(&disp),
            _ => true,
        }
    }

    pub(crate) fn linker_relaxable(&self) -> bool {
        self.linker_relaxable
    }

    /// Object text with relaxable `call`/`tail` or symbol-address pairs is laid out so that a linker
    /// may shrink it: each alignment reserves its worst-case padding, which the linker trims. Literal
    /// PC-relative offsets cannot be relocated, so pairs whose deletion they cross stay unmarked.
    fn prepare_linker_relaxation(&mut self, compacting: bool) -> Result<(), AsmError> {
        for section in self.sections.iter_mut().filter(|section| section.get_section_type() == SectionType::Text) {
            let items = section.get_all_items();
            let rel_fun = |index: usize| items[index].get_inc().and_then(|inc| inc.rel_fun.as_deref()).unwrap_or("");
            // `(low half, deleted instruction)`: a linker drops a call's `jalr` or an address's `auipc`.
            let mut pairs = (1..items.len()).filter_map(|index| {
                let (Some(high), Some(low)) = (items[index - 1].get_inc(), items[index].get_inc()) else { return None; };
                if !high.name.eq_ignore_ascii_case("auipc") || !low.relaxation_enabled {
                    return None;
                }
                // Only `call`/`tail` and far jumps generate a `jalr` low half without a written anchor.
                if low.name.eq_ignore_ascii_case("jalr") && !low.indirect_low_anchor
                    && rel_fun(index).starts_with("%pcrel_lo") && rel_fun(index - 1).starts_with("%pcrel_hi")
                {
                    Some((index, index))
                } else if rel_fun(index) == "%pcrel_lo_la" && rel_fun(index - 1) == "%pcrel_hi_la" {
                    // `la` and symbol loads or stores use the AUIPC result only in this low half.
                    Some((index, index - 1))
                } else {
                    None
                }
            }).collect::<Vec<_>>();
            if pairs.is_empty() {
                continue;
            }
            let compressed = compacting || items.iter().filter_map(|item| item.get_inc()).any(|inc| {
                let name = inc.name.to_ascii_lowercase();
                name.starts_with("c.") || name.starts_with("cm.")
            });
            let instruction_bytes: usize = if compressed { 2 } else { 4 };
            let mut literal_spans = Vec::new();
            let mut unprotectable = false;
            for item in items {
                let Some(inc) = item.get_inc() else { continue; };
                let name = inc.name.to_ascii_lowercase();
                let Some(value) = inc.get_imm_value_from_imm_string() else { continue; };
                if name == "auipc" && inc.rel_fun.is_none() {
                    unprotectable = true;
                } else if matches!(inc.inc_type, InstructionTypes::B | InstructionTypes::J)
                    || matches!(name.as_str(), "c.j" | "c.jal" | "c.beqz" | "c.bnez" | "c.bltz" | "c.bgez")
                {
                    let offset = item.get_offset();
                    let target = offset.saturating_add_signed(value as isize);
                    literal_spans.push((offset.min(target), offset.max(target)));
                }
            }
            // Relaxation must not change the padding inside a literal span, and deleting four-byte
            // words preserves alignment only for code that starts on instruction boundaries.
            unprotectable |= items.iter().filter(|item| item.get_align().is_some()).any(|item| {
                let offset = item.get_offset();
                offset % instruction_bytes != 0
                    || literal_spans.iter().any(|&(start, end)| start <= offset && offset <= end)
            });
            if unprotectable {
                pairs.clear();
            }
            pairs.retain(|&(_, deleted)| {
                let (start, end) = (items[deleted].get_offset(), items[deleted].get_offset() + 4);
                !literal_spans.iter().any(|&(low, high)| start <= high && low < end)
            });
            let relaxable = !pairs.is_empty();
            let kept = pairs.iter().flat_map(|&(low, _)| [low - 1, low]).collect::<HashSet<_>>();
            for (index, item) in section.get_all_items_mut().iter_mut().enumerate() {
                if relaxable {
                    if let Some(power) = item.get_align() {
                        let alignment = 1usize.checked_shl(power).ok_or_else(Section::address_overflow)?;
                        if alignment > instruction_bytes {
                            item.reserve_padding(u32::try_from(alignment - instruction_bytes)
                                .map_err(|_| Section::address_overflow())?);
                        }
                    }
                }
                if let Some(inc) = item.get_inc_mut() {
                    // A pair left out of `pairs` is emitted without `R_RISCV_RELAX`.
                    if !kept.contains(&index) {
                        inc.relaxation_enabled = false;
                    }
                }
            }
            self.linker_relaxable |= relaxable;
        }
        self.update_all_section_offsets_with_text_base(0)?;
        Ok(())
    }

    fn expand_jal_to_far_pair(inc: &Instruction, label: &str) -> Result<Vec<SectionItem2>, AsmError> {
        let rd = inc.get_r0().map(|r| r.as_str()).unwrap_or("x0");
        let rd_is_zero = rd.eq_ignore_ascii_case("x0") || rd.eq_ignore_ascii_case("zero");
        let base_reg = if let Some(ref scratch) = inc.far_jump_scratch {
            scratch.as_str()
        } else if rd_is_zero {
            "t0"
        } else {
            rd
        };

        let (inc_name, inc_type) = Instruction::get_inc_and_inc_type("auipc")?;
        let mut hi = Instruction::new(inc_name, inc_type, BasicInstructionExtensions::BaseIntegerInstructions);
        hi.set_r0_value(base_reg);
        hi.set_imm_value(label);
        hi.rel_fun = Some("%pcrel_hi".to_string());
        hi.relaxation_enabled = inc.relaxation_enabled;
        hi.compression_enabled = inc.compression_enabled;

        let (inc_name2, inc_type2) = Instruction::get_inc_and_inc_type("jalr")?;
        let mut lo = Instruction::new(inc_name2, inc_type2, BasicInstructionExtensions::BaseIntegerInstructions);
        lo.set_r0_value(if rd_is_zero { "x0" } else { rd });
        lo.set_r1_value(base_reg);
        lo.set_imm_value(label);
        lo.rel_fun = Some("%pcrel_lo".to_string());
        lo.relaxation_enabled = inc.relaxation_enabled;
        lo.compression_enabled = inc.compression_enabled;

        Ok(vec![
            SectionItem2::new(0, SectionItem::Instruction(hi)),
            SectionItem2::new(0, SectionItem::Instruction(lo)),
        ])
    }

    /// perform replace equal value, pseudo code to real inc, and replace label in jal
    pub (crate) fn second_round(&mut self, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
        let optimize_compact = config.get_optimize_to_compact_code() || unsafe { super::OPTIMIZE_TO_COMPACT_CODE };
        self.second_round_with_compact(config, optimize_compact)
    }

    pub (crate) fn second_round_with_compact(&mut self, config:&mut CodeGenConfiguration, optimize_compact:bool) -> Result<(), AsmError> {
        diagnostics::phase("expand_relax", || {
            if !self.weak_symbols().is_empty() {
                return Err(AsmError::GeneralError(
                    (file!(), line!()).into(),
                    ".weak requires relocatable object output".to_string(),
                ));
            }
            self.second_round_inner(config, optimize_compact, &HashSet::new(), true)
        })
    }

    pub(crate) fn second_round_for_object(
        &mut self, config: &mut CodeGenConfiguration, weak_symbols: &HashSet<&str>,
    ) -> Result<(), AsmError> {
        let compact = config.get_optimize_to_compact_code();
        // Objects have no PLT: calls to external symbols must stay relocatable pairs.
        diagnostics::phase("expand_relax", || self.second_round_inner(config, compact, weak_symbols, false))
    }

    fn second_round_inner(
        &mut self, config: &mut CodeGenConfiguration, optimize_compact: bool, weak_symbols: &HashSet<&str>,
        has_plt: bool,
    ) -> Result<(), AsmError> {
        if config.get_linker_config().get_enable_htif() {
            self.validate_htif_compatibility(config)?;
            self.ensure_htif_data_symbols()?;
        }
        let equals = self.get_equals();
        let regs = Register::new();
        let build_target = *config.get_build_target();
        let layout = config.get_linker_config().layout();
        let scripted = layout.is_some();
        let va_text_base = if let Some(layout) = layout {
            self.validate_layout_mode(config, layout)?;
            let address = layout.text_address(build_target, |kind, address| self.place_scripted_section(kind, address))?;
            usize::try_from(address).map_err(|_| layout.error("text address exceeds the host address width"))?
        } else {
            (config.get_linker_config().get_effective_virtual_address_start() as usize).wrapping_add(0x1000)
        };

        for section in self.sections.iter_mut() {
            if section.get_section_type() == SectionType::Text {
                let old_items = std::mem::take(section.get_all_items_mut());
                let mut new_item_list = Vec::with_capacity(old_items.len());
                for mut item in old_items {
                    Self::replace_equ(&mut item, &equals, config)?;

                    if let Some(inc) = item.get_inc() {
                        if !inc.relaxation_enabled && inc.name.eq_ignore_ascii_case("jal") {
                            if let Some(scratch) = inc.far_jump_scratch.as_deref() {
                                let rd = inc.get_r0().map(String::as_str).unwrap_or("x0");
                                let replacements = Instruction::expand_far_literal_jump(
                                    rd, scratch, inc.imm_to_i64()?, "call/tail",
                                )?;
                                let compress = inc.compression_enabled;
                                new_item_list.extend(replacements.into_iter().map(|mut inc| {
                                    inc.relaxation_enabled = false;
                                    inc.compression_enabled = compress;
                                    SectionItem2::new(0, SectionItem::Instruction(inc))
                                }));
                                continue;
                            }
                        }
                    }

                    if item.is_pseodu_inc() {
                        let new_items = Self::get_inc_from_pseduo(&item)?;
                        new_item_list.extend(new_items);
                    } else {
                        if optimize_compact && config.get_optimize_to_compact_code() {
                            if let Some(inc) = item.get_inc() {
                                if let Some(new_inc) = inc.convert_to_compact_with_registers(build_target, &regs) {
                                    item.set_inc(new_inc);
                                }
                            }
                        }

                        new_item_list.push(item);
                    }
                }

                section.set_all_items(new_item_list);
            }
        }
        self.update_all_section_offsets_with_text_base(0)?;

        // Start relaxable calls at minimum size; the fixed-point pass widens out-of-range targets.
        let initial_text_labels = self.branch_target_labels(has_plt);
        for section in self.sections.iter_mut() {
            if section.get_section_type() == SectionType::Text {
                let old_items = std::mem::take(section.get_all_items_mut());
                let mut new_item_list = Vec::with_capacity(old_items.len());
                for item in old_items {
                    if item.is_pseodu_inc() {
                        let new_items = Self::get_inc_from_pseudoinc_call(&item, &initial_text_labels, weak_symbols)?;
                        new_item_list.extend(new_items);
                    } else {
                        new_item_list.push(item);
                    }
                }
                section.set_all_items(new_item_list);
            }
        }
        self.update_all_section_offsets_with_text_base(0)?;

        if !has_plt {
            self.prepare_linker_relaxation(optimize_compact)?;
        }

        if optimize_compact {
            for section in self.sections.iter_mut().filter(|section| section.get_section_type() == SectionType::Text) {
                let protected_spans = {
                    let instructions = section.get_instructions();
                    let mut spans = Vec::new();
                    for item in &instructions {
                        let inc = item.get_inc().unwrap();
                        if !matches!(inc.inc_type, InstructionTypes::B | InstructionTypes::J) {
                            continue;
                        }
                        if let Some(displacement) = inc.get_imm_value_from_imm_string().filter(|value| *value != 0) {
                            if let Some(target) = item.get_offset().checked_add_signed(displacement as isize) {
                                if instructions.binary_search_by_key(&target, |candidate| candidate.get_offset()).is_ok() {
                                    spans.push((item.get_offset().min(target), item.get_offset().max(target)));
                                }
                            }
                        }
                    }
                    spans
                };
                for item in section.get_all_items_mut() {
                    let offset = item.get_offset();
                    // Literal branches to existing instructions must keep their byte displacement.
                    if !protected_spans.is_empty()
                        && protected_spans.iter().any(|&(start, end)| start <= offset && offset <= end)
                    {
                        continue;
                    }
                    if let Some(inc) = item.get_inc() {
                        if let Some(compact) = inc.convert_to_compact_with_registers(build_target, &regs) {
                            item.set_inc(compact);
                        }
                    }
                }
            }
            self.update_all_section_offsets_with_text_base(0)?;
        }

        if scripted {
            // Size scripted text only after any instruction elision.
            diagnostics::phase("optimize", || self.third_round_inner(true))?;
            self.update_all_section_offsets_with_text_base(0)?;
        }

        // Resolve symbolic branches and jumps across the unified `.text` section sequence,
        // then run a monotonic fixed-point widening pass for both > ±1 MiB `jal` and RVC range overflow.
        let simulate_va = scripted || self.has_text_align_above_page();
        let initial_labels = self.branch_target_labels(has_plt);
        let initial_va_sim = if simulate_va {
            Some(self.simulate_text_offsets_and_labels(va_text_base, has_plt)?)
        } else {
            None
        };

        let text_sec_indices: Vec<usize> = self
            .sections
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.get_section_type() == SectionType::Text).then_some(i))
            .collect();
        let mut per_section_tracked: Vec<Vec<TrackedSymbolicBranch>> =
            Vec::with_capacity(text_sec_indices.len());

        for (text_ord, &sec_idx) in text_sec_indices.iter().enumerate() {
            let mut tracked = Vec::new();
            let old_items = std::mem::take(self.sections[sec_idx].get_all_items_mut());
            let mut new_item_list = Vec::with_capacity(old_items.len());
            for (orig_item_idx, item) in old_items.into_iter().enumerate() {
                if item.is_inc() {
                    let label_name = item
                        .get_inc()
                        .and_then(|inc| inc.get_imm())
                        .and_then(|imm| imm.get_value());
                    // A same-object weak target can still be replaced by the linker.
                    if label_name.as_deref().is_some_and(|name| weak_symbols.contains(name)) {
                        new_item_list.push(item);
                        continue;
                    }
                    let va_disp = if let (Some((ref va_offs, ref va_lbls)), Some(ref lbl)) =
                        (&initial_va_sim, &label_name)
                    {
                        let va_cur = va_offs[text_ord][orig_item_idx];
                        va_lbls
                            .get_single_label_offset_checked(lbl, Some(va_cur))?
                            .map(|t| (t as i64).wrapping_sub(va_cur as i64))
                    } else {
                        None
                    };
                    let new_items = Self::get_offset_in_jal_with_va(&item, &initial_labels, va_disp)?;
                    if new_items.is_empty() {
                        new_item_list.push(item);
                    } else if new_items.len() == 1 {
                        let mut new_item = new_items.into_iter().next().unwrap();
                        let mut uncompressed_base = None;
                        if optimize_compact {
                            if let Some(base_inc) = new_item.get_inc().cloned() {
                                if let Some(compact_inc) =
                                    base_inc.convert_to_compact_with_registers(build_target, &regs)
                                {
                                    let va_ok = va_disp
                                        .is_none_or(|d| Self::compact_branch_fits(&compact_inc, d));
                                    if va_ok {
                                        uncompressed_base = Some(base_inc);
                                        new_item.set_inc(compact_inc);
                                    }
                                }
                            }
                        }
                        if let Some(lbl) = label_name {
                            tracked.push(TrackedSymbolicBranch {
                                item_idx: new_item_list.len(),
                                label: lbl,
                                uncompressed_base,
                            });
                        }
                        new_item_list.push(new_item);
                    } else {
                        new_item_list.extend(new_items);
                    }
                } else {
                    new_item_list.push(item);
                }
            }
            self.sections[sec_idx].set_all_items(new_item_list);
            per_section_tracked.push(tracked);
        }

        loop {
            self.update_all_section_offsets_with_text_base(0)?;
            let stabilized_labels = self.branch_target_labels(has_plt);
            let va_sim = if simulate_va {
                Some(self.simulate_text_offsets_and_labels(va_text_base, has_plt)?)
            } else {
                None
            };

            let mut section_actions: Vec<HashMap<usize, BranchWidenAction>> =
                Vec::with_capacity(text_sec_indices.len());
            let mut any_widened = false;

            for (text_ord, &sec_idx) in text_sec_indices.iter().enumerate() {
                let mut actions = HashMap::new();
                let all_items = self.sections[sec_idx].get_all_items();
                for entry in &per_section_tracked[text_ord] {
                    let current_offset = all_items[entry.item_idx].get_offset();
                    let Some(target_offset) = stabilized_labels
                        .get_single_label_offset_checked(&entry.label, Some(current_offset))?
                    else {
                        continue;
                    };
                    let disp = target_offset as i64 - current_offset as i64;
                    let va_disp = if let Some((ref va_offs, ref va_lbls)) = va_sim {
                        let va_cur = va_offs[text_ord][entry.item_idx];
                        va_lbls
                            .get_single_label_offset_checked(&entry.label, Some(va_cur))?
                            .map(|t| (t as i64).wrapping_sub(va_cur as i64))
                    } else {
                        None
                    };
                    let disp = va_disp.unwrap_or(disp);
                    let Some(inc) = all_items[entry.item_idx].get_inc() else {
                        continue;
                    };

                    if let Some(ref base_inc) = entry.uncompressed_base {
                        let fits_rvc = Self::compact_branch_fits(inc, disp);
                        if !fits_rvc {
                            let is_jal = base_inc.name.eq_ignore_ascii_case("jal");
                            let fits_1m = Instruction::is_within_1m(disp);
                            if is_jal && !fits_1m {
                                actions.insert(
                                    entry.item_idx,
                                    BranchWidenAction::ExpandFar(base_inc.clone(), entry.label.clone()),
                                );
                            } else {
                                actions.insert(
                                    entry.item_idx,
                                    BranchWidenAction::WidenTo4B(base_inc.clone(), entry.label.clone()),
                                );
                            }
                            any_widened = true;
                        }
                    } else if inc.name.eq_ignore_ascii_case("jal") {
                        let fits_1m = Instruction::is_within_1m(disp);
                        if !fits_1m {
                            actions.insert(
                                entry.item_idx,
                                BranchWidenAction::ExpandFar(inc.clone(), entry.label.clone()),
                            );
                            any_widened = true;
                        }
                    }
                }
                section_actions.push(actions);
            }

            if !any_widened {
                for (text_ord, &sec_idx) in text_sec_indices.iter().enumerate() {
                    let all_items = self.sections[sec_idx].get_all_items_mut();
                    for entry in &per_section_tracked[text_ord] {
                        let current_offset = all_items[entry.item_idx].get_offset();
                        if let Some(target_offset) = stabilized_labels
                            .get_single_label_offset_checked(&entry.label, Some(current_offset))?
                        {
                            let offset = target_offset as i64 - current_offset as i64;
                            if let Some(inc) = all_items[entry.item_idx].get_inc_mut() {
                                inc.symbolic_branch_target = Some(entry.label.clone());
                                inc.set_imm_value(&offset.to_string());
                                inc.set_virtual_address(offset as u32);
                            }
                        }
                    }
                }
                break;
            }

            for (text_ord, &sec_idx) in text_sec_indices.iter().enumerate() {
                let mut actions = std::mem::take(&mut section_actions[text_ord]);
                if actions.is_empty() {
                    continue;
                }
                let mut tracked_by_idx: HashMap<usize, TrackedSymbolicBranch> =
                    std::mem::take(&mut per_section_tracked[text_ord])
                        .into_iter()
                        .map(|e| (e.item_idx, e))
                        .collect();
                let old_items = std::mem::take(self.sections[sec_idx].get_all_items_mut());
                let mut rebuilt = Vec::with_capacity(old_items.len() + actions.len());
                let mut next_tracked = Vec::with_capacity(tracked_by_idx.len());

                for (idx, mut item) in old_items.into_iter().enumerate() {
                    if let Some(action) = actions.remove(&idx) {
                        match action {
                            BranchWidenAction::WidenTo4B(base_inc, lbl) => {
                                item.set_inc(base_inc);
                                next_tracked.push(TrackedSymbolicBranch {
                                    item_idx: rebuilt.len(),
                                    label: lbl,
                                    uncompressed_base: None,
                                });
                                rebuilt.push(item);
                            }
                            BranchWidenAction::ExpandFar(base_inc, lbl) => {
                                let expanded = Self::expand_jal_to_far_pair(&base_inc, &lbl)?;
                                rebuilt.extend(expanded);
                            }
                        }
                    } else {
                        if let Some(mut entry) = tracked_by_idx.remove(&idx) {
                            entry.item_idx = rebuilt.len();
                            next_tracked.push(entry);
                        }
                        rebuilt.push(item);
                    }
                }
                self.sections[sec_idx].set_all_items(rebuilt);
                per_section_tracked[text_ord] = next_tracked;
            }
        }

        let labeled_items = self.get_labeled_directive_size()?;
        for section in self.sections.iter_mut() {
            if section.get_section_type() == SectionType::Text {
                //calculate relocation function
                for item in section.get_all_items_mut() {
                    Self::cal_rel_fun(item, &labeled_items)?;
                }
            }
        }

        // enrich the label table data (e.g. set global, set global label size)
        for section in self.sections.iter_mut() {
            section.create_label_and_offset_table();
        }

        Ok(())
    }

    /// mainly for optimization
    pub (crate) fn third_round(&mut self) -> Result<(), AsmError> {
        diagnostics::phase("optimize", || self.third_round_inner(false))
    }

    fn third_round_inner(&mut self, scripted: bool) -> Result<(), AsmError> {
        if unsafe { !OPTIMIZE_CODE_GEN } {
            return Ok(())
        }
        
        for section in self.sections.iter_mut() {
            if section.get_section_type() == SectionType::Text {
                for inc in section.get_all_items_mut() {
                    let source = inc.get_source().cloned();
                    match inc.get_inc_mut() {
                        Some(n) => {
                            if !matches!(
                                n.inc_extensions_and_type,
                                BasicInstructionExtensions::RvZcInstructions
                                    | BasicInstructionExtensions::RvVInstructions
                                    | BasicInstructionExtensions::RvZfaInstructions
                                    | BasicInstructionExtensions::RvHintsMopInstructions
                                    | BasicInstructionExtensions::RvExtAtomicsInstructions
                                    | BasicInstructionExtensions::RvSysCmoQInstructions
                            )
                                && n.get_op_code()? == OpCode::Addi
                                && (!scripted || n.rel_fun.is_none())
                                && n.imm_to_u32()? == 0
                            {
                                diagnostics::transformation(source, "elide_zero_addi", || {
                                    core_utils::diagnostics::details_object([
                                        ("source_text", n.generate_code_string().into()),
                                        ("opcode", n.get_instruction_name().into()),
                                        ("emitted_after", false.into()),
                                    ])
                                });
                                n.set_is_generate(false)
                            }
                        }
                        None => {}
                    }
                }
                if scripted {
                    section.get_all_items_mut().retain(|item| item.get_inc().is_none_or(|inc| inc.is_generate));
                }
            }
        }

        Ok(())
    }

    pub fn get_non_text_section_items(&self) -> Vec<&SectionItem2> {
        let mut r = Vec::default();
        for section in self.sections.iter() {
            if section.get_section_type() != SectionType::Text {
                for item in section.get_all_items() {
                    r.push(item);
                }
            }
        }

        r
    }

    pub fn get_text_section_items(&self) -> Vec<&SectionItem2> {
        let mut r = Vec::default();
        for section in self.sections.iter() {
            if section.get_section_type() == SectionType::Text {
                for item in section.get_all_items() {
                    r.push(item);
                }
            }
        }

        r
    }

    fn get_labeled_section_item(&self, lable:&str) -> Option<&SectionItem2> {
        let l = self.get_non_text_section_items();
        if let Some(pos) = l.iter().position(|x| x.is_label() && x.get_label().unwrap() == lable) {
            l.iter().nth(pos+1).copied()
        }
        else {
            None
        }
    }

    fn get_labeled_directive_size(&self) -> Result<HashMap<String, usize>, AsmError> {
        let l = self.get_labels()?;
        let labels = l.keys();
        let mut r = HashMap::default();
        for n in labels.into_iter() {
            let name = n.get_real_name().to_string();
            if let Some(item) = self.get_labeled_section_item(&name) {
                if let Some(directive) = item.get_directive() {
                    r.insert(name, directive.get_directive_size()?);
                }
            }
        }

        Ok(r)
    }

    /// calculate some rel functions like %len
    fn cal_rel_fun(item:&mut SectionItem2, item_list:&HashMap<String, usize>) -> Result<(), AsmError> {
        if let Some(inc) = item.get_inc_mut() {
            if let Some(rel) = &inc.rel_fun {
                if rel.to_lowercase().as_str() == "%len" {
                    if let Some(label_name) = inc.get_imm().and_then(|x| x.get_value()) {
                        if item_list.contains_key(&label_name) {
                            let size = item_list[&label_name];
                            inc.set_imm(Some(format!("{size}").into()));
                            inc.rel_fun = None; //clear the rel function so it won't cause more panic
                        }
                        else {
                            return Err(AsmError::NoFound((file!(), line!()).into(), format!("cannot find lable name = '{label_name}'")))
                        }
                    }
                }
            }
        }
        
        Ok(())
    }
    /// replace equ value in instruction or directive
    fn get_inc_from_pseduo(item:&SectionItem2) -> Result<Vec<SectionItem2>, AsmError> {
        diagnostics::at_source(item.get_source().cloned(), || Self::get_inc_from_pseudo_inner(item))
            .map(|items| diagnostics::replacements(item, items, "pseudo_expansion"))
    }

    fn get_inc_from_pseudo_inner(item:&SectionItem2) -> Result<Vec<SectionItem2>, AsmError> {
        if !item.is_pseodu_inc() {
            return Err(AsmError::WrongType((file!(), line!()).into(), format!("Can only convert a non-pesuedo code. The current code is {item:?}")))
        }

        let inc = item.get_inc().unwrap();
        match inc.name.to_lowercase().as_str() {
            "ld" | "li" => {
                let rd = inc.r0_name.as_deref().unwrap_or("x0");
                let imm = inc.imm_to_i64()?;
                let target_bytes = inc.zc_target_bytes.unwrap_or(8);
                let incs = Instruction::li_from_imm_for_target(rd, imm, target_bytes)?;
                Ok(incs.into_iter().map(|mut i| {
                    i.compression_enabled = inc.compression_enabled;
                    SectionItem2::new(0, SectionItem::Instruction(i))
                }).collect())
            }
            "call" | "tail" => { 
                // don't process here and leave for next function
                Ok(vec![item.clone()])
            }
            _ => {
                Err(AsmError::NoFound((file!(), line!()).into(), format!("need to add process logic for {inc:?} when convert psudeo code")))
            }
        }
    }

    /// get offset in branch and jump instructions, 
    /// if the offset is not label, return empty vec which means current function does not process the instruction
    fn get_offset_in_jal_with_va(
        item: &SectionItem2,
        label_offset: &LabelOffsetTable,
        va_disp: Option<i64>,
    ) -> Result<Vec<SectionItem2>, AsmError> {
        diagnostics::at_source(item.get_source().cloned(), || {
            Self::get_offset_in_jal_with_va_inner(item, label_offset, va_disp)
        })
        .map(|items| diagnostics::replacements(item, items, "symbolic_branch_resolution"))
    }

    fn get_offset_in_jal_with_va_inner(
        item: &SectionItem2,
        label_offset: &LabelOffsetTable,
        va_disp: Option<i64>,
    ) -> Result<Vec<SectionItem2>, AsmError> {
        if !item.is_inc() {
            return Err(AsmError::WrongType(
                (file!(), line!()).into(),
                format!("Can only convert an inc. The current code is {item:?}"),
            ));
        }

        let inc = item.get_inc().unwrap();
        let current_offset = item.get_offset();
        let name = inc.name.to_lowercase();
        match name.as_str() {
            "blt"
            | "bge"
            | "bltu"
            | "bgeu"
            | "bne"
            | "beq"
            | "jal"
            | "c.bltz"
            | "c.bgez"
            | "c.beqz"
            | "c.bnez"
            | "c.j"
            | "c.jal" => {
                if let Some(label) = inc.get_imm().and_then(|x| x.get_value()) {
                    if let Some(target_offset) =
                        label_offset.get_single_label_offset_checked(&label, Some(current_offset))?
                    {
                        let offset = va_disp.unwrap_or(target_offset as i64 - current_offset as i64);
                        let fits_1m = Instruction::is_within_1m(offset);
                        if name == "jal" && !fits_1m {
                            return Self::expand_jal_to_far_pair(inc, &label);
                        }

                        let (inc_name, inc_type) = Instruction::get_inc_and_inc_type(&name)?;
                        let mut r = Instruction::new(inc_name, inc_type, inc.inc_extensions_and_type.clone());
                        if let Some(r0) = inc.get_r0() {
                            r.set_r0_value(r0);
                        }
                        if let Some(r1) = inc.get_r1() {
                            r.set_r1_value(r1);
                        }
                        r.symbolic_branch_target = Some(label);
                        r.far_jump_scratch = inc.far_jump_scratch.clone();
                        r.relaxation_enabled = inc.relaxation_enabled;
                        r.compression_enabled = inc.compression_enabled;
                        r.set_imm_value(&offset.to_string());
                        r.set_virtual_address(offset as u32);
                        Ok(vec![SectionItem2::new(0, SectionItem::Instruction(r))])
                    } else {
                        Ok(vec![])
                    }
                } else {
                    Err(AsmError::GeneralError(
                        (file!(), line!()).into(),
                        "cannot find imm value in the instruction".to_string(),
                    ))
                }
            }
            _ => Ok(vec![]),
        }
    }

    fn get_inc_from_pseudoinc_call(
        item: &SectionItem2, label_offset: &LabelOffsetTable, weak_symbols: &HashSet<&str>,
    ) -> Result<Vec<SectionItem2>, AsmError> {
        diagnostics::at_source(item.get_source().cloned(), || {
            Self::get_inc_from_pseudoinc_call_inner(item, label_offset, weak_symbols)
        }).map(|items| diagnostics::replacements(item, items, "call_tail_lowering"))
    }

    fn get_inc_from_pseudoinc_call_inner(
        item: &SectionItem2, label_offset: &LabelOffsetTable, weak_symbols: &HashSet<&str>,
    ) -> Result<Vec<SectionItem2>, AsmError> {
        if !item.is_pseodu_inc() {
            return Err(AsmError::WrongType((file!(), line!()).into(), format!("Can only convert a non-pesuedo code. The current code is {item:?}")))
        }
        
        let inc = item.get_inc().unwrap();
        let current_offset = item.get_offset();
        match inc.name.to_lowercase().as_str() {
            "call" | "tail" => {
                let label = inc.get_imm().and_then(|imm| imm.get_value()).ok_or_else(||
                    AsmError::GeneralError((file!(), line!()).into(),
                        "cannot find imm value in call/tail instruction".to_string()))?;
                let is_tail = inc.name.eq_ignore_ascii_case("tail");
                let weak = weak_symbols.contains(label.as_str());
                let (name, kind) = Instruction::get_inc_and_inc_type("jal")?;
                let mut jump = Instruction::new(name, kind, BasicInstructionExtensions::BaseIntegerInstructions);
                jump.set_r0_value(if is_tail { "x0" } else { "ra" });
                jump.set_imm_value(&label);
                jump.far_jump_scratch = Some(if is_tail { "x6" } else { "ra" }.to_string());
                jump.relaxation_enabled = inc.relaxation_enabled;
                jump.compression_enabled = inc.compression_enabled;
                if inc.relaxation_enabled && !weak && label_offset
                    .get_single_label_offset_checked(&label, Some(current_offset))?.is_some()
                {
                    return Ok(vec![SectionItem2::new(0, SectionItem::Instruction(jump))]);
                }
                // External, weak or `.option norelax` targets keep the `auipc` + `jalr` pair.
                let mut pair = Self::expand_jal_to_far_pair(&jump, &label)?;
                if weak {
                    // The linker may bind a weak symbol elsewhere, so the low half names the symbol.
                    if let Some(low) = pair[1].get_inc_mut() {
                        low.rel_fun = Some("%pcrel_lo_la".to_string());
                    }
                }
                Ok(pair)
            }
            _ => {
                error_string(String::new());
                Err(AsmError::NoFound((file!(), line!()).into(), format!("need to add process logic for {inc:?} when convert psudeo code")))
            }
        }
    }

    fn replace_equ(item:&mut SectionItem2, equals:&EquTable, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
        if let Some(inc) = item.get_inc_mut() {
            if let Some(imm_value) = inc.get_imm().and_then(|x| x.get_value()) {
                if equals.contains_key(&imm_value) {
                    let new_value = equals[&imm_value].to_string();
                    inc.set_imm(Some(new_value.into()));
                }
            }
            else if let Some(macro_value) = inc.get_imm().and_then(|x| x.get_macro_value()) {
                let imm = match macro_value { 
                    ImmMacro::PtrSize => *config.get_build_target(),
                };
                
                inc.set_imm(Some(imm.into()))
            }
        }

        Ok(())
    }

    /// update the section's offset value
    /// this function also process the alignment for the item in data section
    /// it returns the total length of the section
    pub (crate) fn update_section(&mut self, section_type:SectionType, offset: usize) -> usize {
        let mut length = 0;
        let sections = self.sections.iter_mut().filter(|x| x.get_section_type() == section_type);
        let mut current_section_offset = offset;
        for section in sections {
            section.set_offset(current_section_offset);
            section.update_offset();
            length += section.get_section_length();
            current_section_offset += section.get_section_length();
        }

        core_utils::diagnostics::event(core_utils::diagnostics::EventKind::Layout, "section placed", || {
            core_utils::diagnostics::details_object([
                ("section", section_type.generate_code_string().into()),
                ("address", offset.into()),
                ("bytes", length.into()),
            ])
        });
        length
    }

    fn get_duplicated_text_labels(&self) -> HashSet<String> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for section in self.get_txt_sections() {
            let labels = section.get_labels_and_next_items();
            for (label, _) in labels {
                if let Some(name) = label.get_label() {
                    *counts.entry(name.to_string()).or_insert(0usize) += 1;
                }
            }
        }

        counts.into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(name, _)| name)
            .collect()
    }

    fn get_machine_code_from_data(&self, section_type:SectionType) -> Result<Vec<MachineCode>, AsmError> {
        let mut data_bin = Vec::default();
        let labels = self.get_labels()?;
        let duplicated_text_labels = self.get_duplicated_text_labels();
        let sections = self.sections.iter().filter(|x| x.get_section_type() == section_type);
        for section in sections {
            for item2 in section.get_all_items() {
                let item = item2.get_item();
                let offset = item2.get_offset();
                match item {
                    SectionItem::Lable(_n) => {
                        //debug_string(format!("label '{n}' @ {offset}/0x{offset:X}"));
                        // labels are not processed here, they are used for linking and debugging
                    },
                    SectionItem::Instruction(_) => return Err(AsmError::GeneralError((file!(), line!()).into(), format!("instruction cannot be processed here. It has other function."))),
                    SectionItem::Directive(n) => {
                        // Resolve symbolic operands in data directives, e.g. `.word function_add`.
                        let mut directive = n.clone();
                        let floating = matches!(directive.get_name(), DirectiveName::Float | DirectiveName::Double);
                        let references_label = |directive: &Directive, name: &str| {
                            directive.contains_parameter(name) && !(floating && name.parse::<f64>().is_ok())
                        };
                        if let Some(duplicated_label) = duplicated_text_labels.iter()
                                                                        .find(|name| references_label(&directive, name)) {
                            return Err(AsmError::GeneralError(
                                (file!(), line!()).into(),
                                format!("label '{duplicated_label}' is defined multiple times in .text and cannot be referenced from data section"),
                            ));
                        }

                        for label in labels.keys() {
                            let label_name = label.name();
                            if duplicated_text_labels.contains(label_name) {
                                continue;
                            }

                            if !references_label(&directive, label_name) {
                                continue;
                            }

                            if let Some(label_item) = labels.get(label_name) {
                                let addr = label_item.get_offset();
                                directive.replace_parameter(label_name, &addr.to_string());
                            }
                        }

                        if let Some(data) = directive.get_machine_code() {
                            //debug_string(format!("Directive Generation: {n:?} => {data:?} @ {offset}/0x{offset:X}"));
                            data_bin.push(data)
                        }
                        else if directive.is_data_definition_directive() {
                            warn_string(format!("ignore generating machine code from {n:?} @ {offset}/0x{offset:X}"));
                        }
                    }
                }
            }
        }

        Ok(data_bin)
    }

    /// this function is to generate binary and work as linker function
    pub (crate) fn link_to_bin(&mut self, file_path:&str, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
        let data = self.generate_binary(config)?;
        let bytes = data.len();
        diagnostics::phase("emit", || {
            write_binary_to_file(file_path, &data)
                .map_err(|error| diagnostics::io_error("write ELF", file_path, error))
        })?;
        core_utils::diagnostics::event(core_utils::diagnostics::EventKind::Artifact, "ELF output written", || {
            core_utils::diagnostics::details_object([("path", file_path.into()), ("bytes", bytes.into())])
        });
        Ok(())
    }

    /// update the virtual address for all incs in the text section, 
    /// the virtual address is real value after consider label, register and external symbols
    /// this value is used to generate the final binary code
    pub (crate) fn update_label_virtual_address(&mut self, dynamic_structure:Option<&ELFDynamicStructure>) -> Result<(), AsmError> {
        diagnostics::phase("resolve_symbols", || self.update_label_virtual_address_inner(dynamic_structure, false))
    }

    fn update_label_virtual_address_inner(&mut self, dynamic_structure:Option<&ELFDynamicStructure>, scripted: bool) -> Result<(), AsmError> {
        let mut external_symbols = self.get_external_symbols();

        // update external symbol virtual address
        if let Some(ds) = dynamic_structure {
            for ext in external_symbols.iter_mut() {
                ext.update_value(ds)?;                
            }
        }

        let regs = Register::new();
        let labels: LabelOffsetTable = self.get_labels()?.into();
        let text_labels = self.generate_unified_text_labels();
        let all_sections = &mut self.sections;
        let sections = all_sections.iter_mut().filter(|x| x.get_section_type() == SectionType::Text);
        for section in sections {
            for inc in section.get_all_items_mut().iter_mut().filter(|x| x.is_inc()) {
                let source = inc.get_source().cloned();
                let current_offset = inc.get_offset();
                let symbolic_target = inc
                    .get_inc()
                    .and_then(|i| i.symbolic_branch_target.as_ref())
                    .map(|sym| {
                        let external = external_symbols.iter().find(|symbol| symbol.get_name() == sym);
                        let address = if let Some(symbol) = external {
                            symbol.get_value().get_address().map(|address| address as usize)
                        } else {
                            text_labels.get_offset(sym, current_offset, None)
                        };
                        (sym.clone(), address, external.is_some())
                    });
                if let Some((symbol, address, external)) = symbolic_target {
                    let address = address.ok_or_else(|| AsmError::NoFound(
                        (file!(), line!()).into(), format!("cannot resolve branch target '{symbol}'"),
                    ))?;
                    let disp = address as i128 - current_offset as i128;
                    if let Some(instruction) = inc.get_inc_mut() {
                        if scripted {
                            diagnostics::at_source(source.clone(), || instruction.check_layout_branch(disp))?;
                        }
                        let disp = disp as i64;
                        if external && !Instruction::is_within_1m(disp) {
                            return Err(AsmError::ConversionFailed((file!(), line!()).into(),
                                format!("PLT entry for '{symbol}' is out of JAL range")));
                        }
                        instruction.set_imm_value(&disp.to_string());
                        instruction.set_virtual_address(disp as u32);
                        if external {
                            instruction.set_external_label(symbol);
                        }
                    }
                    core_utils::diagnostics::event_with_source(core_utils::diagnostics::EventKind::Layout, "instruction address bound", source, || {
                        core_utils::diagnostics::details_object([("offset", current_offset.into()), ("value", (disp as i64).into())])
                    });
                    continue;
                }
                let virtual_offset = diagnostics::at_source(source.clone(), || {
                    if scripted {
                        if let Some(value) = inc.layout_immediate(&labels)? {
                            return Ok(value);
                        }
                    }
                    inc.get_imm_value(&labels, &regs, &external_symbols)
                })?;
                core_utils::diagnostics::event_with_source(core_utils::diagnostics::EventKind::Layout, "instruction address bound", source, || {
                    core_utils::diagnostics::details_object([("offset", inc.get_offset().into()), ("value", virtual_offset.into())])
                });
                if let Some(instruction) = inc.get_inc_mut() {
                    instruction.set_virtual_address(virtual_offset);
                }
            }
        }

        Ok(())
    }

    /// get all external symbols defined in the program
    pub fn get_external_symbols(&self) -> Vec<ExternalLabel> {
        let mut r = Vec::default();
        for section in self.sections.iter() {
            for item in section.get_all_items() {
                if let SectionItem::Directive(n) = item.get_item() {
                    if let Some(imm) = n.get_extern_label() {
                        r.push(imm.into());
                    }
                }
            }
        }

        r
    }

    pub(crate) fn external_symbol_source(&self, name: &str) -> Option<core_utils::diagnostics::SourceSpan> {
        self.sections.iter().flat_map(|section| section.get_all_items()).find(|item| {
            item.get_external_label().is_some_and(|label| label == name)
        }).and_then(|item| item.get_source().cloned())
    }

    /// write debug asm code to file text_section_debug.s
    /// this function is mainly for debug purpose
    fn generate_debug_asm_code(&self, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
        let labels = self.get_labels()?;
        let regs = Register::new();

        if !diagnostics::artifacts_enabled() {
            return Ok(())
        } 

        let mut code = Vec::default();
        let text_sections = self.sections.iter()
                                         .filter(|x| x.get_section_type() == SectionType::Text)
                                         .collect::<Vec<_>>();
        for section in &text_sections {
            for inc in section.get_instructions() {
                let machine_codes = self.get_machine_code_list_for_target(inc, &regs, &labels, *config.get_build_target())?;
                let machine_code_str = machine_codes.iter().map(|x| format!("{v:?}", v=x.get_code_data())).collect::<Vec<_>>();
                let external_label_str = if inc.get_external_symbol().is_some() { inc.get_external_symbol().unwrap().to_string() } else { String::new() };
                let line = format!("0x{:X}: {}\t\t# {} {} imm/offset = {}", 
                            inc.get_offset(), 
                            inc.get_item().generate_code_string(), 
                            external_label_str, 
                            machine_code_str.join(" | "),
                            inc.get_virtual_address().map(|x| format!("0x{:X}", x)).unwrap_or_else(|| "N/A".to_string()));
                code.push(line);
            }
        }

        if !code.is_empty() {
            // add lablels to the end of the text section debug file
            code.push(format!("\r\n\r\n#####"));
            code.push(format!("# label list"));
            code.push(format!("#####\r\n"));
            for section in text_sections {
                for item in section.get_all_items() {
                    if item.is_label() {
                        let label = item.get_label().unwrap();
                        let line = format!("# {} @ 0x{:X}", label, item.get_offset());
                        code.push(line);
                    }
                }
            }
            code.push(format!("\r\n\r\n#####"));

            code.push("\n\n".to_string());
            code.push(labels.to_markdown());

            diagnostics::artifact("text.s", || code.join("\r\n").into_bytes());
        }

        Ok(())
    }

    /// The largest alignment a section's contents ask for, and at least a cache line, so that a
    /// segment start that used to be page aligned stays aligned enough.
    fn segment_alignment(&self, section_type: SectionType) -> u64 {
        self.sections.iter().filter(|section| section.get_section_type() == section_type)
            .flat_map(|section| section.get_all_items())
            .filter_map(|item| item.get_align().and_then(|power| 1u64.checked_shl(power)).or_else(|| {
                let directive = item.get_directive()?;
                (*directive.get_name() == DirectiveName::BAlign).then_some(directive)?
                    .get_parameters().first()?.parse().ok()
            }))
            .filter(|alignment| alignment.is_power_of_two())
            .fold(64, u64::max)
    }

    /// generate segment headers and set the virtual address for each section
    /// the virtual address is used to generate the final binary code
    /// this function also process alignment for the item in data section
    fn generate_program_headers(&mut self, config:&mut CodeGenConfiguration) -> Result<SegmentHeaderList, AsmError> {
        let va_offset = config.get_linker_config().get_effective_virtual_address_start() as u64;
        let mut segment_headers = SegmentHeaderList::default();

        //iterate all sections to mark section offset, in the order of 
        // all .text sections, data, bss, rodata.
        let offset_init = 0x1000;
        let mut offset = offset_init;   //this address must be equal to the virutal address defined below

        let segment_size = self.update_section(SectionType::Text, offset + va_offset as usize);
        let text_segment = ProgramHeader::new3(SectionType::Text, offset as u64, offset as u64 + va_offset, segment_size as u64);
        segment_headers.add((text_segment, SectionType::Text).into());

        // Each later segment starts on its own page. Addresses stay page aligned unless packing is
        // requested, then the file bytes follow the previous ones. HTIF images are never packed.
        let pack = config.get_pack_load_segments() && !config.get_linker_config().get_enable_htif();
        let mut memory_end = (offset + segment_size) as u64 + va_offset;
        let mut file_end = memory_end;
        let next_segment = |alignment, memory_end, file_end| if pack {
            linker_layout::packed_address(memory_end, file_end, alignment)
        } else {
            linker_layout::align_up(memory_end, PAGE_SIZE)
        }.ok_or_else(Section::address_overflow);

        let address = next_segment(self.segment_alignment(SectionType::Data), memory_end, file_end)?;
        let segment_size = self.update_section(SectionType::Data, address as usize) as u64;
        let data_segment = ProgramHeader::new3(SectionType::Data, address - va_offset, address, segment_size);
        segment_headers.add((data_segment, SectionType::Data).into());
        if segment_size > 0 {
            (memory_end, file_end) = (address + segment_size, address + segment_size);
        }

        let address = linker_layout::align_up(memory_end, PAGE_SIZE).ok_or_else(Section::address_overflow)?;
        let segment_size = self.update_section(SectionType::Bss, address as usize) as u64;
        let bss_segment = ProgramHeader::new_bss(address - va_offset, address, segment_size);
        segment_headers.add((bss_segment, SectionType::Bss).into());
        if segment_size > 0 {
            memory_end = address + segment_size;
        }

        let address = next_segment(self.segment_alignment(SectionType::Readonlydata), memory_end, file_end)?;
        let segment_size = self.update_section(SectionType::Readonlydata, address as usize) as u64;
        let ro_segment = ProgramHeader::new3(SectionType::Readonlydata, address - va_offset, address, segment_size);
        segment_headers.add((ro_segment, SectionType::Readonlydata).into());

        // note header
        let note_segment = config.get_note_section();
        offset = segment_headers.len() * ProgramHeader::SERIALIZED_SIZE as usize + ELFHeader::SERIALIZED_SIZE; // +2 is for phdr and phdr for phdr segment
        let note_segment_header = ProgramHeader::new_note(offset as u64, offset as u64, note_segment.get_size_in_bytes() as u64, 0x4);
        segment_headers.add((note_segment_header, SectionType::Note).into());

        Ok(segment_headers)
    }

    fn validate_layout_mode(&self, config: &CodeGenConfiguration, layout: &LinkerLayout) -> Result<(), AsmError> {
        let linker = config.get_linker_config();
        if linker.get_is_build_lib() || !linker.get_needed_libs().is_empty() || self.need_dynamic_structure_with_config(config) {
            return Err(layout.error("r5ld-v1 only supports whole-program static executables"));
        }
        for section in self.sections.iter().filter(|section| !section.get_all_items().is_empty()) {
            let kind = section.get_section_type();
            if !layout.maps(&kind) {
                return Err(layout.error(format!("no placement rule for {}", kind.generate_code_string())));
            }
        }
        Ok(())
    }

    fn place_scripted_section(&mut self, kind: &SectionType, address: u64) -> Result<u64, AsmError> {
        let start = usize::try_from(address).map_err(|_| Section::address_overflow())?;
        let mut end = start;
        for section in self.sections.iter_mut().filter(|section| &section.get_section_type() == kind) {
            section.set_offset(end);
            section.update_offset_checked()?;
            end = end.checked_add(section.get_section_length()).ok_or_else(Section::address_overflow)?;
        }
        Ok((end - start) as u64)
    }

    fn scripted_program_headers(&mut self, layout: &LinkerLayout, target: u8) -> Result<SegmentHeaderList, AsmError> {
        let mut placements = layout.place(target, |kind, address| self.place_scripted_section(kind, address))?;
        placements.sort_by_key(|section| section.address);
        let mut headers = SegmentHeaderList::new();
        let mut cursor = PAGE_SIZE;
        for placement in placements.into_iter().filter(|section| section.size != 0) {
            let (offset, file_size) = if placement.section == SectionType::Bss {
                (0, 0)
            } else {
                let offset = linker_layout::align_up(cursor, PAGE_SIZE)
                    .ok_or_else(|| layout.error("ELF file offset overflow"))?;
                cursor = offset.checked_add(placement.size)
                    .ok_or_else(|| layout.error("ELF file size overflow"))?;
                (offset, placement.size)
            };
            if target == 4 && (placement.size > u64::from(u32::MAX) || cursor > u64::from(u32::MAX)) {
                return Err(layout.error("ELF32 segment size or file offset exceeds 32 bits"));
            }
            let header = ProgramHeader::new2(
                placement.section.clone(), offset, placement.address, file_size, placement.size, PAGE_SIZE,
            );
            core_utils::diagnostics::event(core_utils::diagnostics::EventKind::Layout, "section placed", || {
                core_utils::diagnostics::details_object([
                    ("section", placement.section.generate_code_string().into()),
                    ("address", placement.address.into()),
                    ("file_offset", offset.into()),
                    ("bytes", placement.size.into()),
                ])
            });
            headers.add((header, placement.section).into());
        }
        Ok(headers)
    }

    /// this function performs two actions:
    /// - generate segment headers 
    /// - and set the virtual address for each section in the dynamic structure
    fn generate_dynamic_program_headers(&mut self, config:&mut CodeGenConfiguration, dynamic_struture:&mut ELFDynamicStructure) 
        -> Result<SegmentHeaderList, AsmError> 
    {
        let linker_config = config.get_linker_config();
        let va_offset = linker_config.get_effective_virtual_address_start() as u64;
        let mut segment_headers = SegmentHeaderList::default();

        //iterate all sections to mark section offset, in the order of 
        // all .text sections, data, bss, rodata.
        let offset_init = 0x1000;
        let mut offset = offset_init;   //this address must be equal to the virutal address defined below
        let virtual_address_unit = 0x1000;

        // text segment contains code and plt section size
        let text_segment_size = self.update_section(SectionType::Text, offset + va_offset as usize); 
        dynamic_struture.set_text_segment_address((offset + text_segment_size) as u64, linker_config); // the address of text segment is after the text section
        let segment_size = text_segment_size + dynamic_struture.get_text_segment_size();
        let text_segment = ProgramHeader::new3(SectionType::Text, offset as u64, offset as u64 + va_offset, segment_size as u64);
        segment_headers.add(text_segment.into());

        // data segment contains data, dyn entry list size, and got section size
        offset = round_to_usize(offset + segment_size, virtual_address_unit);  
        let data_segment_size = self.update_section(SectionType::Data, offset + va_offset as usize);
        dynamic_struture.set_data_segment_address((offset + data_segment_size) as u64, linker_config); // the address of data segment is after the data section    
        let segment_size = data_segment_size + dynamic_struture.get_data_segment_size();
        let data_segment = ProgramHeader::new3(SectionType::Data, offset as u64, offset as u64 + va_offset, segment_size as u64);
        segment_headers.add((data_segment, SectionType::Data).into());

        offset = round_to_usize(offset + segment_size, virtual_address_unit);
        let segment_size = self.update_section(SectionType::Bss, offset + va_offset as usize);
        let bss_segment = ProgramHeader::new_bss(offset as u64, offset as u64 + va_offset, segment_size as u64);
        segment_headers.add((bss_segment, SectionType::Bss).into());

        // rodata segment contains read only data, dynamic symbol table, dynamic string table, rela.plt, interp is also embedded in rodata segment
        offset = round_to_usize(offset + segment_size, virtual_address_unit);
        let intrep_length = dynamic_struture.get_interp().unwrap_or_default().len() + 1;  // +1 for null terminator
        let rosegment_size = self.update_section(SectionType::Readonlydata, offset + va_offset as usize);
        dynamic_struture.set_rosections_address((offset + rosegment_size) as u64, linker_config); // the address of rodata segment is after the rodata section
        let segment_size = rosegment_size + dynamic_struture.get_readonly_segment_size();
        let ro_segment = ProgramHeader::new3(SectionType::Readonlydata, offset as u64, offset as u64 + va_offset, segment_size as u64);
        segment_headers.add((ro_segment, SectionType::Readonlydata).into());

        // generate interp segment only for executables (shared libraries must not emit PT_INTERP)
        if !linker_config.get_is_build_lib() {
            let interp_offset = dynamic_struture.get_interp_offset(); 
            let interp_segment = ProgramHeader::new_interp(interp_offset as u64, interp_offset as u64 + va_offset, intrep_length as u64, intrep_length as u64);
            segment_headers.add((interp_segment, SectionType::Interp).into());
        }

        //dynamic headers
        let segment_size = dynamic_struture.get_section_data_size() as u64;
        let dynamic_segment = ProgramHeader::new_dynamic(dynamic_struture.get_offset(), 
                        dynamic_struture.get_virtual_address(), 
                    segment_size, 
                            dynamic_struture.get_alignment().into());
        segment_headers.add((dynamic_segment, SectionType::Dynamic).into());

        // note header
        let note_segment = config.get_note_section();
        offset = segment_headers.len() + 2 * ProgramHeader::SERIALIZED_SIZE as usize + ELFHeader::SERIALIZED_SIZE; // +2 is for phdr and phdr for phdr segment
        let note_segment_header = ProgramHeader::new_note(offset as u64, offset as u64, note_segment.get_size_in_bytes() as u64, 0x4);
        segment_headers.add((note_segment_header, SectionType::Note).into());

        // add phdr tells loader where the program header table itself is located, mandatory for dynamic elf
        let segments_size = (segment_headers.len() + 1) * ProgramHeader::SERIALIZED_SIZE ; // +1 is the phdr segment itself
        let phdr_segment = ProgramHeader::new_phdr(segments_size as u64, va_offset);
        let segment_for_phdr = ProgramHeader::new_rodata_for_phdr(phdr_segment.get_file_size() + Elf64Header::SERIALIZED_SIZE as u64, va_offset);
        segment_headers.insert(0, (segment_for_phdr, SectionType::Phdrsegment).into());
        segment_headers.insert(0, (phdr_segment, SectionType::Phdr).into()); //phdr is always the first segment

        Ok(segment_headers)
    }

    /// get entry address, with assumption that the text segment is always the 1st segment and entry address is from the segment offset
    /// return error when neither _start nor main is defined
    pub fn get_entry_address2(&self) -> Result<usize, AsmError> {
        let labels = self.get_labels()?;
        if let Some(start) = labels.get_checked("_start")? {
            let entry_address = start.get_offset();
            output_string(format!("Entry label '_start' @ {entry_address} (0x{entry_address:X})"));
            Ok(entry_address)
        } else if let Some(main) = labels.get_checked("main")? {
            let entry_address = main.get_offset();
            output_string(format!("Entry label 'main' @ {entry_address} (0x{entry_address:X})"));
            Ok(entry_address)
        } else {
            Err(AsmError::NoFound(
                (file!(), line!()).into(),
                "cannot find entry label: expected '_start' or 'main'".to_string(),
            ))
        }
    }

    fn scripted_entry(&self, layout: &LinkerLayout, text: Option<&ProgramHeader>) -> Result<u64, AsmError> {
        let labels = self.get_labels()?;
        let name = match layout.entry() {
            Some(name) => name,
            None if labels.get_checked("_start")?.is_some() => "_start",
            None => "main",
        };
        let invalid = || layout.entry_error(format!("entry '{name}' must name a label in executable text"));
        let label = labels.get_checked(name)?.ok_or_else(invalid)?;
        let text = text.ok_or_else(invalid)?;
        let address = label.get_offset() as u64;
        if address & 1 != 0
            || !address.checked_sub(text.get_virtual_address()).is_some_and(|offset| offset < text.get_memory_size())
            || !self.get_txt_sections().iter().any(|section| section.get_all_items().iter().any(|item| std::ptr::eq(item, label)))
        {
            return Err(invalid());
        }
        Ok(address)
    }

    fn set_compact_elf_flag(&self, elf_file:&mut ElfFile) -> Result<(), AsmError> {
        for item in self.get_text_section_items() {
            if let Some(inc) = item.get_inc() {
                if !inc.is_generate
                    || matches!(
                        inc.inc_extensions_and_type,
                        BasicInstructionExtensions::RvVInstructions
                            | BasicInstructionExtensions::RvZfaInstructions
                            | BasicInstructionExtensions::RvExtAtomicsInstructions
                    )
                {
                    continue;
                }
                if inc.inc_extensions_and_type == BasicInstructionExtensions::RvSysCmoQInstructions {
                    if super::sys_cmo_q_instructions::is_compressed(inc) {
                        elf_file.header.set_e_flags(elf_file.header.get_e_flags() | 1);
                        break;
                    }
                    continue;
                }
                if inc.inc_extensions_and_type == BasicInstructionExtensions::RvHintsMopInstructions {
                    if super::hints_mop_instructions::is_compressed(inc) {
                        elf_file.header.set_e_flags(elf_file.header.get_e_flags() | 1);
                        break;
                    }
                    continue;
                }
                if inc.inc_extensions_and_type == BasicInstructionExtensions::RvZcInstructions
                    || inc.get_op_code()?.is_compact_inc()
                {
                    elf_file.header.set_e_flags(elf_file.header.get_e_flags() | 1);
                    break;
                }
            }
        }
        Ok(())
    }

    /// generate non-dynamic elf file
    fn generate_non_dynamic_elf(&self, code_bin:TextSection, segment_headers:&SegmentHeaderList, config:&mut CodeGenConfiguration) -> Result<ElfFile, AsmError> {
        type ELFDataSection = super::elf_section::DataSection;

        // generate data sections
        let data_bin_data : ELFDataSection = self.get_machine_code_from_data(SectionType::Data)?.into();
        let rodata_bin_data : ROSection = self.get_machine_code_from_data(SectionType::Readonlydata)?.into();

        // conslidate all data into byte vec
        let mut elf_file = ElfFile::new();
        self.set_compact_elf_flag(&mut elf_file)?;
        if self.calculate_options().has_rve() {
            elf_file.header.set_e_flags((elf_file.header.get_e_flags() & !0x6) | 0x8);
        }
        let offset = if let Some(layout) = config.get_linker_config().layout() {
            elf_file.set_entry_point(self.scripted_entry(layout, segment_headers.get_segment_header(&SectionType::Text))?);
            let mut text = CodeSection::from(code_bin).into_data();
            let mut data = super::elf_file::data_section::DataSection::from(data_bin_data).into_data();
            let mut rodata = ReadOnlySection::from(rodata_bin_data).into_data();
            for (kind, header) in segment_headers.iter() {
                let bytes = match kind {
                    SectionType::Text => std::mem::take(&mut text),
                    SectionType::Data => std::mem::take(&mut data),
                    SectionType::Readonlydata => std::mem::take(&mut rodata),
                    SectionType::Bss => Vec::new(),
                    _ => return Err(layout.error(format!("unexpected static section {}", kind.generate_code_string()))),
                };
                if bytes.len() as u64 != header.get_file_size() {
                    return Err(layout.error(format!("{} encoded {} bytes, but placement requires {}", kind.generate_code_string(), bytes.len(), header.get_file_size())));
                }
                elf_file.add_placed_load(*header, bytes);
            }
            let count = (segment_headers.len() + 1) as u64;
            if *config.get_build_target() == 4 {
                52 + count * 32
            } else {
                ELFHeader::SERIALIZED_SIZE as u64 + count * ProgramHeader::SERIALIZED_SIZE as u64
            }
        } else {
            elf_file.set_entry_point(self.get_entry_address2()? as u64);
            let text_segment = &segment_headers[SectionType::Text];
            let data_segment = &segment_headers[SectionType::Data];
            let bss_segment = &segment_headers[SectionType::Bss];
            let ro_segment = &segment_headers[SectionType::Readonlydata];
            if text_segment.get_memory_size() > 0 {
                elf_file.add_code_section(code_bin.into(), text_segment.get_virtual_address());
            }
            if data_segment.get_memory_size() > 0 {
                elf_file.add_data_section(data_bin_data.into(), data_segment.get_virtual_address());
            }
            if bss_segment.get_memory_size() > 0 {
                elf_file.add_bss_section(bss_segment.get_virtual_address(), bss_segment.get_memory_size());
            }
            if ro_segment.get_memory_size() > 0 {
                elf_file.add_read_only_section(rodata_bin_data.into(), ro_segment.get_virtual_address());
            }
            (segment_headers.len() * ProgramHeader::SERIALIZED_SIZE) as u64 + ELFHeader::SERIALIZED_SIZE as u64
        };

        // add note section
        // note section is added to the beginning of the file
        // because loader won't load the note section into memory, so it won't cause problem for the virtual address of other section, 
        // and it can make sure the note section is always at a fixed location in the file which is easier for linker to find and update
        elf_file.add_note_section(config.get_note_section().clone(), offset);

        let labels = self.get_labels()?;
        let has_htif_pair = labels.get("tohost").is_some() && labels.get("fromhost").is_some();
        let linker = config.get_linker_config();
        if !linker.get_strip_symbols() || linker.get_enable_htif() || has_htif_pair {
            super::elf_section::static_symtab::attach_static_symtab(
                &mut elf_file,
                self,
                *config.get_build_target() == 4,
            )?;
        }

        Ok(elf_file)
    }

    /// generate and dynamic elf file based on program/segment headers
    /// this process also set the virtual address for each segement which combines all the sections for the segment
    fn generate_dynamic_elf(&self, dynamic_structure:&mut ELFDynamicStructure, code_bin :TextSection, segment_headers:&SegmentHeaderList, config:&mut CodeGenConfiguration) 
        -> Result<ElfFile, AsmError> 
    {
        type ELFDataSection = super::elf_section::DataSection;

        // generate data sections
        let data_bin_data : ELFDataSection = self.get_machine_code_from_data(SectionType::Data)?.into();
        let rodata_bin_data : ROSection = self.get_machine_code_from_data(SectionType::Readonlydata)?.into();

        // conslidate all data into byte vec
        let mut elf_file = ElfFile::new();
        self.set_compact_elf_flag(&mut elf_file)?;
        if self.calculate_options().has_rve() {
            elf_file.header.set_e_flags((elf_file.header.get_e_flags() & !0x6) | 0x8);
        }
        let mut section_structure = ElfSectionStructure::default();
        let linker_config = config.get_linker_config();

        elf_file.set_to_dynamic();
        if linker_config.get_is_build_lib() {
            elf_file.set_entry_point(0);
        } else {
            elf_file.set_entry_point(self.get_entry_address2()? as u64);
        }
        let text_segment = & segment_headers[SectionType::Text];
        let data_segment = & segment_headers[SectionType::Data];
        let bss_segment = & segment_headers[SectionType::Bss];
        let ro_segment = & segment_headers[SectionType::Readonlydata];
        let interp_segment = segment_headers.get_segment_header(&SectionType::Interp);
        let dynamic_section = & segment_headers[SectionType::Dynamic];
        let phdr_segment = & segment_headers[SectionType::Phdr];
        let phdr_readonly_segment = & segment_headers[SectionType::Phdrsegment];

        elf_file.add_phdr_section(phdr_segment);
        elf_file.add_segment_for_phdr(phdr_readonly_segment);

        if text_segment.get_memory_size() > 0 {
            let mut code: CodeSection = code_bin.into();
            section_structure.new_text_section_header(text_segment.get_file_offset(), text_segment.get_virtual_address(), code.get_size() as u64);
            dynamic_structure.generate_plt_code();
            code = code + dynamic_structure.to_text_segment_data();
            assert!(code.get_size() as u64 == text_segment.get_memory_size(), "code size {} must be equal to text segment size {}", code.get_size(), text_segment.get_memory_size());
            elf_file.add_code_section(code, text_segment.get_virtual_address());
        }
        if data_segment.get_memory_size() > 0 {
            let mut data :DataSection = data_bin_data.into();
            section_structure.new_data_section_header(data_segment.get_file_offset(), data_segment.get_virtual_address(), data.get_size() as u64);
            data = data + dynamic_structure.to_data_segment_data();
            assert!(data.get_size() as u64 == data_segment.get_memory_size(), "data size {} must be equal to data segment size {}", data.get_size(), data_segment.get_memory_size());
            elf_file.add_data_section(data, data_segment.get_virtual_address());            
        }
        if bss_segment.get_memory_size() > 0 {
            elf_file.add_bss_section(bss_segment.get_virtual_address(), bss_segment.get_memory_size());
        }
        if ro_segment.get_memory_size() > 0 {
            let mut code : ReadOnlySection = rodata_bin_data.into();
            section_structure.new_rodata_section_header(ro_segment.get_file_offset(), ro_segment.get_virtual_address(), code.get_size() as u64);
            code = code + dynamic_structure.to_readonly_segment_data();
            assert!(code.get_size() as u64 == ro_segment.get_memory_size(), "rodata size {} must be equal to rodata segment size {}", code.get_size(), ro_segment.get_memory_size());
            elf_file.add_read_only_section(code, ro_segment.get_virtual_address());
        }
        if let Some(interp_segment) = interp_segment {
            if interp_segment.get_memory_size() > 0 {
                elf_file.add_interpreter_section(interp_segment);
            }
        }
        if dynamic_section.get_memory_size() > 0 {
            elf_file.add_dynamic_section(dynamic_section);
        }

        let offset = (segment_headers.len() * ProgramHeader::SERIALIZED_SIZE) as u64 + ELFHeader::SERIALIZED_SIZE as u64; // after all program headers
        elf_file.add_note_section(config.get_note_section().clone(), offset);

        // add dynamic related section and then add section related data to elf file
        section_structure.set_section_offset(segment_headers.get_farest_offset() as usize);
        section_structure <<= dynamic_structure;
        section_structure.update();
        elf_file <<= &section_structure;

        Self::record_linker_artifacts(|| ElfToMarkdown::to_markdown(&elf_file));
        Ok(elf_file)
    }

    fn record_linker_artifacts(render: impl FnOnce() -> String) {
        let reporter = current_reporter().filter(|reporter| reporter.trace_enabled());
        if reporter.is_none() && !diagnostics::artifacts_enabled() {
            return;
        }
        let markdown = render();
        if let Some(reporter) = reporter {
            reporter.snapshot("asm-linker.md", &markdown);
        }
        diagnostics::artifact("linker.md", || markdown.into_bytes());
    }

    /// get all directives defined in the program
    pub fn get_all_directives(&self) -> Vec<&Directive> {
        let mut r: Vec<_> = self.leading_weak.iter().collect();
        for section in self.sections.iter() {
            for item in section.get_all_items() {
                if let SectionItem::Directive(n) = item.get_item() {
                    r.push(n);
                }
            }
        }

        r
    }

    pub(crate) fn weak_symbols(&self) -> HashSet<&str> {
        self.get_all_directives().into_iter()
            .filter(|directive| directive.get_name() == &DirectiveName::Weak)
            .flat_map(|directive| directive.get_parameters().iter().map(String::as_str))
            .collect()
    }

    /// get all global function symbol data defined in the program: name, offset, and size
    pub fn get_global_function_symbol_data(&self) -> Vec<(String, isize, usize)> {
        let mut r = Vec::default();
        for section in self.sections.iter() {
            let label_table = section.get_label_offset_table();
            for glb_item in label_table.get_global_labels() {
                let name = glb_item.get_label().name().to_string();
                let offset = glb_item.get_offset() as isize;
                let size = glb_item.get_symbol_size();
                r.push((name, offset, size));
            }
        }

        r
    }

    /// check if the program need to generate dynamic structure
    fn need_dynamic_structure(&self) -> bool {
        self.contains_external_symbol() ||
        self.contains_global_directive()
    }

    fn need_dynamic_structure_with_config(&self, config: &CodeGenConfiguration) -> bool {
        if config.get_linker_config().get_enable_htif() {
            return false;
        }
        self.need_dynamic_structure()
    }

    /// update virtual addresses for parse-only flow.
    /// - non-dynamic program: keep the historical text base pc = 100
    /// - dynamic program: build a temporary dynamic structure so external symbols
    ///   can be resolved to PLT virtual addresses
    pub (crate) fn update_virtual_address_for_parse(&mut self, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
        if config.get_linker_config().get_enable_htif() {
            self.validate_htif_compatibility(config)?;
            self.ensure_htif_data_symbols()?;
        }
        if self.need_dynamic_structure_with_config(config) {
            let mut dynamic_structure = ELFDynamicStructure::default();
            dynamic_structure.insert_required_libs_from_linker_config(config.get_linker_config());
            dynamic_structure.try_insert_external_functions(self, config)?;
            dynamic_structure.add_global_functions(self);
            dynamic_structure.create_hash_section();
            dynamic_structure.remove_unused_structures();

            self.generate_dynamic_program_headers(config, &mut dynamic_structure)?;
            self.update_label_virtual_address(Some(&dynamic_structure))?;
        } else {
            self.update_section(SectionType::Text, 100 as usize);
            self.update_label_virtual_address(None)?;
        }

        self.refresh_label_tables();
        Ok(())
    }

    fn refresh_label_tables(&mut self) {
        for section in self.sections.iter_mut() {
            section.create_label_and_offset_table();
        }
    }

    fn generate_binary_with_dynamic_structure(&mut self, config:&mut CodeGenConfiguration) -> Result<Vec<u8>, AsmError> {
        let mut dynamic_structure = ELFDynamicStructure::default();
        dynamic_structure.insert_required_libs_from_linker_config(config.get_linker_config());
        dynamic_structure.try_insert_external_functions(self, config)?;
        dynamic_structure.add_global_functions(self);
        dynamic_structure.create_hash_section();

        dynamic_structure.remove_unused_structures();

        let segment_headers = diagnostics::phase("layout_dynamic", || self.generate_dynamic_program_headers(config, &mut dynamic_structure))?;
        self.update_label_virtual_address(Some(&dynamic_structure))?;
        self.refresh_label_tables();

        for (symbol_name, offset, size) in self.get_global_function_symbol_data() {
            dynamic_structure.update_global_function_symbol(&symbol_name, offset as u64, size);
        }

        let code_bin = diagnostics::phase("encode", || self.get_code_bin(*config.get_build_target()))?;
        self.generate_debug_asm_code(config)?;

        dynamic_structure.enrich_symbols(&segment_headers);

        let elf_file = self.generate_dynamic_elf(&mut dynamic_structure, code_bin, &segment_headers, config)?;

        diagnostics::phase("serialize", || elf_file.try_to_bytes().map_err(|error| AsmError::GeneralError((file!(), line!()).into(), error)))
    }

    fn generate_binary_without_dynamic_structure(&mut self, config:&mut CodeGenConfiguration) -> Result<Vec<u8>, AsmError> {
        let scripted = config.get_linker_config().layout().is_some();
        let segment_headers = diagnostics::phase("layout_static", || {
            if let Some(layout) = config.get_linker_config().layout() {
                self.scripted_program_headers(layout, *config.get_build_target())
            } else {
                self.generate_program_headers(config)
            }
        })?;
        diagnostics::phase("resolve_symbols", || self.update_label_virtual_address_inner(None, scripted))?;
        self.refresh_label_tables();

        let code_bin = diagnostics::phase("encode", || self.get_code_bin(*config.get_build_target()))?;
        self.generate_debug_asm_code(config)?;

        let elf_file = self.generate_non_dynamic_elf(code_bin, &segment_headers, config)?;
        let is_elf32 = *config.get_build_target() == 4;
        if !is_elf32 {
            Self::record_linker_artifacts(|| ElfToMarkdown::to_markdown(&elf_file));
        }
        let bytes = diagnostics::phase("serialize", || {
            let result = if is_elf32 { elf_file.to_bytes32() } else { elf_file.try_to_bytes() };
            result.map_err(|error| AsmError::GeneralError((file!(), line!()).into(), error))
        })?;
        if is_elf32 {
            Self::record_linker_artifacts(|| elf_file.to_elf32_markdown(&bytes));
        }
        Ok(bytes)
    }

    /// this is the linker function and it generates the binary
    pub (crate) fn generate_binary(&mut self, config:&mut CodeGenConfiguration) -> Result<Vec<u8>, AsmError> {
        diagnostics::phase("link", || self.generate_binary_inner(config))
    }

    fn generate_binary_inner(&mut self, config:&mut CodeGenConfiguration) -> Result<Vec<u8>, AsmError> {
        if config.get_linker_config().get_enable_htif() {
            self.validate_htif_compatibility(config)?;
            self.ensure_htif_data_symbols()?;
        }
        let need_dynamic = self.need_dynamic_structure_with_config(config);
        if let Some(layout) = config.get_linker_config().layout() {
            self.validate_layout_mode(config, layout)?;
        }
        if *config.get_build_target() == 4 && need_dynamic {
            return Err(AsmError::GeneralError((file!(), line!()).into(),
                "RV32 output currently supports static executables only".to_string()));
        }
        if need_dynamic {
            self.generate_binary_with_dynamic_structure(config)
        } else {
            self.generate_binary_without_dynamic_structure(config)
        }
    }

    fn get_code_bin(&self, build_target:u8) -> Result<TextSection, AsmError> {
        let mut code_bin = Vec::default();
        let regs = Register::new();
        let labels = self.get_labels()?;
        let code_option = self.calculate_options();
        let literal_words = code_option.has_zcmt_text_words();
        let duplicates = if literal_words {
            self.get_duplicated_text_labels()
        } else {
            HashSet::new()
        };
        let mut addresses = HashMap::new();
        if literal_words {
            for label in labels.keys() {
                if !duplicates.contains(label.name()) {
                    if let Some(item) = labels.get(label.name()) {
                        addresses.insert(label.name().to_string(), item.get_offset());
                    }
                }
            }
        }

        for section in self.get_txt_sections() {
            for item in section.get_all_items() {
                match item.get_item() {
                    SectionItem::Instruction(_) => {
                        let mut machine_codes = self.get_machine_code_list_for_target_with_options(
                            item,
                            &regs,
                            &labels,
                            build_target,
                            &code_option,
                        )?;
                        code_bin.append(&mut machine_codes);
                    }
                    SectionItem::Directive(directive) => {
                        if literal_words && directive.get_name() == &DirectiveName::Word {
                            let context = TextWordContext {
                                labels: &addresses,
                                location: item.get_offset(),
                            };
                            code_bin.push(directive.get_checked_word_data(&context)?);
                        } else if directive.get_name() == &DirectiveName::Align {
                            code_bin.push(MachineCode::new_bytes(vec![0; directive.get_directive_size()?]));
                        } else if directive.get_name() == &DirectiveName::P2Align {
                            code_bin.push(MachineCode::new_bytes(directive.p2align_padding(true)?));
                        }
                    }
                    _ => {}
                }
            }
        }

        Ok(code_bin.into())
    }

    /// get all sections with type TEXT
    pub (crate) fn get_txt_sections(&self) -> Vec<&Section> {
        self.sections.iter()
            .filter(|x| x.get_section_type() == SectionType::Text)
            .collect::<Vec<_>>()
    }

    /// get all section with type TEXT mut 
    pub (crate) fn get_txt_sections_mut(&mut self) -> Vec<&mut Section> {
        self.sections.iter_mut()
            .filter(|x| x.get_section_type() == SectionType::Text)
            .collect::<Vec<_>>()
    }

    pub fn get_labels(&'_ self) -> Result<LabelTable<'_>, AsmError> {
        let mut r = LabelTable::default();
        let mut id = 0;
        for section in self.sections.iter() {
            let lables = section.get_labels_and_next_items();
            for (label, inc) in lables.into_iter() {
                if let Some(s) = label.get_label() {
                    let related_label = inc.and_then(|x| x.get_related_label()).unwrap_or_default();
                    let key = LabelOffsetTableEntry::new(s.into(), label.get_offset(), id, &related_label);
                    id += 1;
                    r.add(key, label);
                } else if let Some(s2) = label.get_external_label() {
                    let key = LabelOffsetTableEntry::new(s2.into(), label.get_offset(), id, "");
                    id += 1;
                    r.add(key, label);
                }
            }
        }

        for section in self.get_txt_sections() {
            for item in section.get_all_items() {
                if let Some(inc) = item.get_inc() {
                    if inc.is_pcrel_hi() {
                        let label = inc.get_rel_fun().unwrap();
                        let related_label = inc.get_imm().unwrap().get_value().unwrap();
                        let key = LabelOffsetTableEntry::new(label.into(), item.get_offset(), id, &related_label);
                        id += 1;
                        r.add(key, item);
                    }
                }
            }
        }

        Ok(r)
    }

    pub (crate) fn get_equals(&self) -> EquTable {
        let mut r = HashMap::default();

        for section in self.sections.iter() {
            let hash = section.get_equ_list();
            for key in hash.keys() {
                r.insert(key.to_string(), hash[key].to_string());
            }
        } 

        r
    }

    fn substring(input:&str, start_index:usize, length:usize) -> String {
        let end_index = start_index + length;
        let r = &input[start_index..end_index];
        r.to_string()
    }

    fn reverse(input:&str) -> String {
        reverse_string(input)
    }

    pub fn get_machine_code_list(&self, item:&SectionItem2, regs:&Register, labels:&LabelTable) -> Result<Vec<MachineCode>, AsmError> {
        self.get_machine_code_list_for_target(item, regs, labels, 8)
    }

    pub fn get_machine_code_list_for_target(&self, item:&SectionItem2, regs:&Register, labels:&LabelTable, build_target:u8) -> Result<Vec<MachineCode>, AsmError> {
        let code_option = self.calculate_options();
        self.get_machine_code_list_for_target_with_options(item, regs, labels, build_target, &code_option)
    }

    fn get_machine_code_list_for_target_with_options(
        &self,
        item: &SectionItem2,
        regs: &Register,
        labels: &LabelTable,
        build_target: u8,
        code_option: &CodeOption,
    ) -> Result<Vec<MachineCode>, AsmError> {
        let result = self.encode_item(item, regs, labels, build_target, code_option);
        if result.is_err() {
            diagnostics::note_source(item.get_source().cloned());
        }
        result
    }

    fn encode_item(
        &self, item: &SectionItem2, regs: &Register, labels: &LabelTable, build_target: u8, code_option: &CodeOption,
    ) -> Result<Vec<MachineCode>, AsmError> {
        let inc = item.get_inc().unwrap();
        let inc_offset = item.get_offset();

        if !inc.is_generate {
            return Ok(Vec::default());
        }

        super::rve_validation::validate(inc, regs, code_option)?;
        super::zfinx_validation::validate(inc, regs, build_target, code_option)?;

        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvVInstructions {
            return emit_vector_instruction(inc, regs, inc_offset);
        }
        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvZcInstructions {
            return super::zc_instructions::emit(inc);
        }
        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvZfaInstructions {
            return super::zfa_instructions::emit_with_zfinx(inc, inc_offset, code_option.has_zfinx());
        }
        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvHintsMopInstructions {
            return super::hints_mop_instructions::emit(inc, inc_offset);
        }
        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvExtAtomicsInstructions {
            return super::ext_atomics_instructions::emit(inc, inc_offset);
        }
        if inc.inc_extensions_and_type == BasicInstructionExtensions::RvSysCmoQInstructions {
            return super::sys_cmo_q_instructions::emit(inc, inc_offset);
        }

        // debug_string(format!("Generate binary for {inc:?} @ 0x{:x}", item.offset));
        let op_code = inc.get_op_code()?;
        let inc_type = op_code.get_instruction_type();
        let op_code_str = format!("{:0>7b}", op_code.get_value());
        let rr = match inc_type {
            InstructionTypes::B => {
                let rs1 = inc.get_register_id_as_string(InstructionRegisterName::Rs0, regs)?;
                let rs2 = inc.get_register_id_as_string(InstructionRegisterName::Rs1, regs)?;

                assert!(inc.get_imm().is_some());  //branch instruction must have imm value

                //if imm string has been replaced as number, it means the offset is calcuated at previous stage
                // otherwise, lable value will be calculated here
                let disp: i64 = if let Ok(parsed_disp) = inc.imm_to_i64() {
                    parsed_disp
                }
                else {
                    let label = inc.get_imm().and_then(|x| x.get_value()).unwrap();
                    let label_offset = labels.get(&label).unwrap().get_offset();
                    label_offset as i64 - item.get_offset() as i64
                };
                if !(-4096..=4094).contains(&disp) || (disp & 1) != 0 {
                    return Err(AsmError::ConversionFailed(
                        (file!(), line!()).into(),
                        format!("branch displacement {disp} out of aligned 13-bit range [-4096, 4094]"),
                    ));
                }
                let imm = disp as u32;

                let funct3 = if let Some(n) = inc.get_option_value_str() { n } 
                                     else { op_code.get_funct3_str()? };
                let imm13 = (imm as i32) & 0x1fff;
                let imm12 = ((imm13 >> 12) & 1) as u32;
                let imm11 = ((imm13 >> 11) & 1) as u32;
                let imm10_5 = ((imm13 >> 5) & 0x3f) as u32;
                let imm4_1 = ((imm13 >> 1) & 0xf) as u32;
                let rs1_value = u32::from_str_radix(&rs1, 2)
                    .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), "cannot decode branch rs1".into()))?;
                let rs2_value = u32::from_str_radix(&rs2, 2)
                    .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), "cannot decode branch rs2".into()))?;
                let funct3_value = u32::from_str_radix(&funct3, 2)
                    .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), "cannot decode branch funct3".into()))?;
                let opcode_value = u32::from_str_radix(&op_code_str, 2)
                    .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), "cannot decode branch opcode".into()))?;
                let machine_code = MachineCode::new(
                    (imm12 << 31)
                        | (imm10_5 << 25)
                        | (rs2_value << 20)
                        | (rs1_value << 15)
                        | (funct3_value << 12)
                        | (imm4_1 << 8)
                        | (imm11 << 7)
                        | opcode_value,
                    inc_offset,
                );
                Ok([machine_code].to_vec())
            }
            InstructionTypes::I => {
                let rd = inc.get_register_id_as_string(InstructionRegisterName::Rd, regs)?;
                if op_code == OpCode::Ld && build_target == 4 {
                    if !code_option.has_zilsd() {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "ld on RV32 requires .option arch, +zilsd".into(),
                        ));
                    }
                    let raw_rd = inc.r0_name.as_deref().unwrap_or_default().to_ascii_lowercase();
                    let rd_num = u32::from_str_radix(&rd, 2).unwrap_or(1);
                    if raw_rd.starts_with('v')
                        || (raw_rd.starts_with('f') && raw_rd != "fp")
                        || rd_num % 2 != 0
                    {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            format!("Zilsd ld on RV32 requires an even integer register pair, got '{raw_rd}'"),
                        ));
                    }
                }
                let funct3 = if let Some(n) = inc.get_option_value_str() { n } 
                                     else { op_code.get_funct3_str()? };
                let imm_len = 12;

                if op_code.is_control_register_as_imm() {
                    let rs1: String;
                    if inc.r2_name.is_some() {
                        rs1 = inc.get_register_id_as_string(InstructionRegisterName::Rs2, regs)?;  //reg in rs2 location will be treated as rs1
                    }
                    else {
                        let uimm = inc.imm_to_i64()?;
                        if !(0..=31).contains(&uimm) {
                            return Err(AsmError::ConversionFailed(
                                (file!(), line!()).into(),
                                format!("CSR immediate {uimm} out of 5-bit unsigned range 0..=31"),
                            ));
                        }
                        rs1 = format!("{uimm:0>5b}");
                    }
                    let value = if let Ok(reg_bits) = inc.get_register_id_as_string(InstructionRegisterName::Rs1, regs) {
                        u32::from_str_radix(&reg_bits, 2).unwrap()
                    } else if let Some(csr_raw) = inc.r1_name.as_ref() {
                        let parsed = core_utils::number::get_i64_from_str(csr_raw).map_err(|_| {
                            AsmError::ConversionFailed((file!(), line!()).into(), format!("invalid CSR specifier '{csr_raw}'"))
                        })?;
                        if !(0..=0xfff).contains(&parsed) {
                            return Err(AsmError::ConversionFailed(
                                (file!(), line!()).into(),
                                format!("CSR address {csr_raw} out of 12-bit range 0..=0xfff"),
                            ));
                        }
                        parsed as u32
                    } else {
                        return Err(AsmError::ConversionFailed((file!(), line!()).into(), "missing CSR operand".into()));
                    };
                    let mut imm_str: String = format!("{value:0>imm_len$b}");

                    if imm_str.len() > imm_len {
                        imm_str = Self::reverse(imm_str.as_str());
                        imm_str = Self::reverse(&imm_str[0..imm_len]);
                    }

                    let machine_code_str = format!("{imm_str}{rs1}{funct3}{rd}{op_code_str}");
                    if machine_code_str.len() > 32 {
                        debug_string(format!("imm_str = {imm_str} with len = {}", imm_str.len()));
                        return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} with len = {} is too long to convert in I inc type", machine_code_str.len())));
                    }
                    let machine_code = MachineCode::from_string(&machine_code_str, inc_offset)?;                
                    let r = [machine_code].to_vec();
                    Ok(r)
                }
                else {                    
                    let rs1 = inc.get_register_id_as_string(InstructionRegisterName::Rs1, regs)?;
                    if inc.rel_fun.is_none() && item.get_external_symbol().is_none() {
                        let lower_op = inc.name.to_ascii_lowercase();
                        if matches!(
                            lower_op.as_str(),
                            "addi" | "addiw" | "slti" | "sltiu" | "xori" | "ori" | "andi"
                            | "lb" | "lh" | "lw" | "ld" | "lbu" | "lhu" | "lwu"
                            | "flh" | "flw" | "fld" | "flq" | "jalr"
                        ) {
                            if let Ok(raw_imm) = inc.imm_to_i64() {
                                if !(-2048..=2047).contains(&raw_imm)
                                    && !(0xffff_f800..=0xffff_ffff).contains(&raw_imm)
                                {
                                    return Err(AsmError::ConversionFailed(
                                        (file!(), line!()).into(),
                                        format!("'{lower_op}' immediate {raw_imm} out of 12-bit signed range [-2048, 2047]"),
                                    ));
                                }
                            }
                        }
                    }
                    let value = if inc.label_virtual_address == 0 && inc.rel_fun.is_none() {
                        inc.get_imm_value_from_imm_string().map(|v| v as u32).unwrap_or(0)
                    } else {
                        inc.label_virtual_address
                    };
                    let mut imm_str: String = format!("{value:0>imm_len$b}");
                    
                    if imm_str.len() > imm_len {
                        imm_str = Self::reverse(imm_str.as_str());
                        imm_str = Self::reverse(&imm_str[0..imm_len]);
                    }

                    let machine_code_str = format!("{imm_str}{rs1}{funct3}{rd}{op_code_str}");
                    if machine_code_str.len() > 32 {
                        debug_string(format!("imm_str = {imm_str} with len = {}", imm_str.len()));
                        return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} with len = {} is too long to convert in I inc type", machine_code_str.len())));
                    }
                    let machine_code = MachineCode::from_string(&machine_code_str, inc_offset)?;                
                    let r = [machine_code].to_vec();
                    Ok(r)
                }
            }
            InstructionTypes::J => {
                let rd = inc.get_register_id_as_string(InstructionRegisterName::Rd, regs)?;
                if inc.rel_fun.is_none() && item.get_external_symbol().is_none() {
                    if let Ok(disp) = inc.imm_to_i64() {
                        if !(-1_048_576..=1_048_574).contains(&disp) || (disp & 1) != 0 {
                            return Err(AsmError::ConversionFailed(
                                (file!(), line!()).into(),
                                format!("'jal' displacement {disp} out of aligned 21-bit range [-1048576, 1048574]"),
                            ));
                        }
                    }
                }
                let imm = inc.label_virtual_address;
                let mut imm_str: String = format!("{imm:0>21b}");
                if imm_str.len() > 21 {
                    imm_str = Self::substring(imm_str.as_str(), imm_str.len()-21, 21);
                }

                imm_str = imm_str.chars().rev().collect::<String>();
                let imm20 = Self::reverse(&Self::substring(imm_str.as_str(), 20, 1));
                let imm19_12 = Self::reverse(&Self::substring(imm_str.as_str(), 12, 8));
                let imm11 = Self::reverse(&Self::substring(imm_str.as_str(), 11, 1));
                let imm10_1 = Self::reverse(&Self::substring(imm_str.as_str(), 1, 10));          
                let machine_code_str = format!("{imm20}{imm10_1}{imm11}{imm19_12}{rd}{op_code_str}");
                if machine_code_str.len() > 32 {
                    return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} is too long to convert in J inc type")));
                }
                let r = MachineCode::from_string(&machine_code_str, inc_offset)?;
                Ok([r].to_vec())
            }
            InstructionTypes::R => {
                if op_code == OpCode::Threv {
                    if !matches!(build_target, 4 | 8) || !code_option.contains_extension(Ext::Xtheadbb) {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "th.rev requires RV32 or RV64 and .option arch, +xtheadbb".into(),
                        ));
                    }
                    if [inc.r0_name.as_deref(), inc.r1_name.as_deref()].into_iter()
                        .any(|reg| !reg.is_some_and(Register::is_integer_register_name))
                    {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "th.rev requires two integer registers".into(),
                        ));
                    }
                }
                let xtheadba_funct7 = if op_code == OpCode::Thaddsl {
                    if build_target != 8 || !code_option.contains_extension(Ext::Xtheadba) {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "th.addsl requires RV64 and .option arch, +xtheadba".into(),
                        ));
                    }
                    if [inc.r0_name.as_deref(), inc.r1_name.as_deref(), inc.r2_name.as_deref()]
                        .into_iter()
                        .any(|reg| !reg.is_some_and(Register::is_integer_register_name))
                    {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "th.addsl requires three integer registers".into(),
                        ));
                    }
                    let shift = inc.imm_to_i64()?;
                    if !(0..=3).contains(&shift) {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            format!("th.addsl shift immediate must be in [0,3], got {shift}"),
                        ));
                    }
                    Some(format!("{shift:07b}"))
                } else {
                    None
                };
                let rd = inc.get_register_id_as_string(InstructionRegisterName::Rd, regs)?;
                let r1 = inc.get_register_id_as_string(InstructionRegisterName::Rs1, regs)?;
                let r2 = inc.get_register_id_as_string(InstructionRegisterName::Rs2, regs)?;
                let funct3 = if let Some(n) = inc.get_option_value_str() { n } 
                                     else { op_code.get_funct3_str()? };
                let funct7: String;
                if let Some(bits) = xtheadba_funct7 {
                    funct7 = bits;
                } else if matches!(
                    inc.get_name().to_ascii_lowercase().as_str(),
                    "aes32esi" | "aes32esmi" | "aes32dsi" | "aes32dsmi" | "sm4ed" | "sm4ks"
                ) {
                    let selector = inc
                        .get_imm_value_from_imm_string()
                        .filter(|value| (0..=3).contains(value))
                        .ok_or(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "Missing or invalid crypto byte selector".to_string(),
                        ))? as u32;
                    let base = op_code.get_funct7().ok_or(AsmError::NoFound(
                        (file!(), line!()).into(),
                        "Missing crypto opcode bits".to_string(),
                    ))? as u32;
                    funct7 = format!("{:07b}", base | (selector << 5));
                } else if inc.has_reg(InstructionRegisterName::Rs3) {  //if Rs3 present, the Rs3 will be placed in the funct7 place
                    let reg_id = regs.get_register_value(inc.r3_name.as_ref())? as u32;
                    let Some(value) = op_code.get_funct7() else {
                        return Err(AsmError::NoFound((file!(), line!()).into(), format!("cannot find funct7 from {op_code:?} when there is R3 present")))
                    };
                    let v = (value as u32) | (reg_id << 2);     //move reg_id left,those 2 bits are fmt format and set previously in opcode side
                    funct7 = format!("{v:0>7b}");
                } 
                else if inc.is_atomic() {
                    let v = inc.get_atomic_option()?;
                    let Some(value) = op_code.get_funct7() else {
                        return Err(AsmError::NoFound((file!(), line!()).into(), format!("cannot find funct7 from {op_code:?} for atomic operation")))
                    };
                    let y = ((value as u32) & !0b11) | v;
                    funct7 = format!("{y:0>7b}");
                }
                else {
                    funct7 = op_code.get_funct7_str()?;
                }
                let machine_code_str = format!("{funct7}{r2}{r1}{funct3}{rd}{op_code_str}");
                if machine_code_str.len() > 32 {
                    return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} is too long to convert in R inc type")));
                }
                let r = [MachineCode::from_string(&machine_code_str, inc_offset)?].to_vec();
                Ok(r)
            }
            InstructionTypes::S => {
                if inc.rel_fun.is_none() && item.get_external_symbol().is_none() {
                    if let Ok(raw_imm) = inc.imm_to_i64() {
                        if !(-2048..=2047).contains(&raw_imm)
                            && !(0xffff_f800..=0xffff_ffff).contains(&raw_imm)
                        {
                            return Err(AsmError::ConversionFailed(
                                (file!(), line!()).into(),
                                format!("'{}' store offset {raw_imm} out of 12-bit signed range [-2048, 2047]", inc.name.to_ascii_lowercase()),
                            ));
                        }
                    }
                }
                let imm = inc.label_virtual_address;
                let imm_len = 12;
                let mut imm_str: String = format!("{imm:0>imm_len$b}");
                if imm_str.len() > imm_len {
                    imm_str = Self::substring(imm_str.as_str(), imm_str.len()-imm_len, imm_len);
                }
                let imm4_0 = imm_str[imm_str.len() - 5..].to_string();
                let funct3 = if let Some(n) = inc.get_option_value_str() { n } 
                                     else { op_code.get_funct3_str()? };
                let r2 = inc.get_register_id_as_string(InstructionRegisterName::Rd, regs)?;
                if op_code == OpCode::Sd && build_target == 4 {
                    if !code_option.has_zilsd() {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            "sd on RV32 requires .option arch, +zilsd".into(),
                        ));
                    }
                    let raw_r2 = inc.r0_name.as_deref().unwrap_or_default().to_ascii_lowercase();
                    let r2_num = u32::from_str_radix(&r2, 2).unwrap_or(1);
                    if raw_r2.starts_with('v')
                        || (raw_r2.starts_with('f') && raw_r2 != "fp")
                        || r2_num % 2 != 0
                    {
                        return Err(AsmError::GeneralError(
                            (file!(), line!()).into(),
                            format!("Zilsd sd on RV32 requires an even integer register pair, got '{raw_r2}'"),
                        ));
                    }
                }
                let r1 = inc.get_register_id_as_string(InstructionRegisterName::Rs1, regs)?;
                let imm11_5 = Self::substring(imm_str.as_str(), 0, imm_str.len() - 5);
                let machine_code_str = format!("{imm11_5}{r2}{r1}{funct3}{imm4_0}{op_code_str}");
                if machine_code_str.len() > 32 {
                    return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} is too long to convert in S inc type")));
                }
                let r = [MachineCode::from_string(&machine_code_str, inc_offset)?].to_vec();
                Ok(r)
            }
            InstructionTypes::U => {
                let rd = inc.get_register_id_as_string(InstructionRegisterName::Rd, regs)?;
                if inc.rel_fun.is_none() && item.get_external_symbol().is_none() {
                    if let Ok(raw_imm) = inc.imm_to_i64() {
                        if !(-0x80000..=0xfffff).contains(&raw_imm) {
                            return Err(AsmError::ConversionFailed(
                                (file!(), line!()).into(),
                                format!("'{}' upper immediate {raw_imm} out of 20-bit range [-0x80000, 0xfffff]", inc.name.to_ascii_lowercase()),
                            ));
                        }
                    }
                }
                let imm_str_len = 20;
                let mut imm_str: String = format!("{:0>imm_str_len$b}", inc.label_virtual_address);
                if imm_str.len() > imm_str_len {
                    imm_str = Self::substring(imm_str.as_str(), imm_str.len()-imm_str_len, imm_str_len);
                }
                
                let machine_code_str = format!("{imm_str}{rd}{op_code_str}");
                if machine_code_str.len() > 32 {
                    return Err(AsmError::ConversionFailed((file!(), line!()).into(), format!("machine code {machine_code_str} is too long to convert in U inc type")));
                }
                let machine_code = u32::from_str_radix(machine_code_str.as_str(), 2)
                                .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), format!("cannot convert {machine_code_str} to machine code in instruction type U")))?;
                let r = [MachineCode::new(machine_code, inc_offset)].to_vec();
                Ok(r)
            }
            InstructionTypes::COMPACT => {
                let zclsd = code_option.has_zclsd();
                let r = get_machine_code_from_compact_inc_with_zclsd(inc, inc_offset, regs, build_target, zclsd)?;
                Ok([r].to_vec())
            }
            InstructionTypes::UnKnown => {
                warn_string(format!("skip generate {item:?}"));
                Ok(Vec::default())
            }
        };

        // debug_string(format!("output binary = {rr:?}"));
        rr
    }

    pub fn merge(&mut self, asm:&mut Self) {
        self.sections.append(&mut asm.sections);
        self.leading_weak.append(&mut asm.leading_weak);
    }

    /// Append an independently compiled source before layout and relaxation.
    pub fn append_link_unit(&mut self, other: &mut Self) {
        for mut section in other.sections.drain(..) {
            if let Some(existing) = self.sections.iter_mut()
                .find(|existing| existing.get_section_type() == section.get_section_type())
            {
                existing.get_all_items_mut().append(section.get_all_items_mut());
            } else {
                self.sections.push(section);
            }
        }
        self.options.append(&mut other.options);
        self.leading_weak.append(&mut other.leading_weak);
    }

    /// Qualify source-local labels and aliases, preserving exported C identities.
    pub fn namespace_local_symbols(
        &mut self,
        namespace: &str,
        exported: &HashSet<String>,
    ) -> HashMap<String, String> {
        let mut renames = HashMap::new();
        let weak_symbols = self.weak_symbols();
        for section in &self.sections {
            for item in section.get_all_items() {
                let name = item.get_label().cloned().or_else(|| {
                    item.get_directive().and_then(|d| d.get_equ()).map(|(name, _)| name.clone())
                });
                if let Some(name) = name.filter(|name| !exported.contains(name) && !weak_symbols.contains(name.as_str())) {
                    renames.insert(name.clone(), format!("{namespace}_{name}"));
                }
            }
        }
        for section in &mut self.sections {
            for item in section.get_all_items_mut() {
                let rewritten = match item.get_item() {
                    SectionItem::Lable(label) => SectionItem::Lable(
                        renames.get(label).cloned().unwrap_or_else(|| label.clone())
                    ),
                    SectionItem::Instruction(instruction) => {
                        let mut instruction = instruction.clone();
                        if let Some(value) = instruction.get_imm().and_then(|imm| imm.get_value()) {
                            instruction.set_imm_value(&Self::rewrite_source_symbols(&value, &renames));
                        }
                        SectionItem::Instruction(instruction)
                    }
                    SectionItem::Directive(directive) => {
                        let mut rewritten = directive.clone();
                        if !matches!(directive.get_name(),
                            DirectiveName::String | DirectiveName::ASCIIZ | DirectiveName::File
                            | DirectiveName::Ident | DirectiveName::Attribute | DirectiveName::Option)
                        {
                            for (index, parameter) in rewritten.get_parameters_mut().iter_mut().enumerate() {
                                if index > 0 && directive.get_name() == &DirectiveName::Type {
                                    continue;
                                }
                                *parameter = Self::rewrite_source_symbols(parameter, &renames);
                            }
                        }
                        SectionItem::Directive(rewritten)
                    }
                };
                *item = SectionItem2::new(item.get_offset(), rewritten);
            }
            section.create_label_and_offset_table();
        }
        renames
    }

    /// Referenced identifiers in operands, excluding declarations and quoted data.
    pub fn source_symbol_references(&self) -> HashSet<String> {
        let mut references = HashSet::new();
        for section in &self.sections {
            for item in section.get_all_items() {
                if let Some(instruction) = item.get_inc() {
                    if let Some(value) = instruction.get_imm().and_then(|imm| imm.get_value()) {
                        Self::visit_source_symbols(&value, |_, name| { references.insert(name.to_string()); });
                    }
                } else if let Some(directive) = item.get_directive() {
                    if directive.is_extern() || directive.get_global_label().is_some()
                        || matches!(directive.get_name(),
                            DirectiveName::Type | DirectiveName::Size | DirectiveName::String
                            | DirectiveName::ASCIIZ | DirectiveName::File | DirectiveName::Ident
                            | DirectiveName::Attribute | DirectiveName::Option | DirectiveName::Weak)
                    {
                        continue;
                    }
                    let skip = usize::from(directive.get_equ().is_some());
                    for parameter in directive.get_parameters().iter().skip(skip) {
                        Self::visit_source_symbols(parameter, |_, name| { references.insert(name.to_string()); });
                    }
                }
            }
        }
        references
    }

    pub fn remove_source_externs(&mut self, resolved_or_unused: &HashSet<String>) {
        for section in &mut self.sections {
            section.get_all_items_mut().retain(|item| {
                !item.get_external_label().is_some_and(|name| resolved_or_unused.contains(name))
            });
        }
    }

    /// get all sections in the program
    pub fn get_sections(&self) -> &Vec<Section> {
        &self.sections
    }

    fn visit_source_symbols(input: &str, mut visit: impl FnMut(usize, &str)) {
        let mut chars = input.char_indices().peekable();
        while let Some((start, ch)) = chars.next() {
            if ch == '"' || ch == '\'' {
                while let Some((_, next)) = chars.next() {
                    if next == '\\' {
                        chars.next();
                    } else if next == ch {
                        break;
                    }
                }
            } else if ch.is_ascii_digit() {
                while chars.peek().is_some_and(|(_, next)| next.is_ascii_alphanumeric() || matches!(next, '_' | '.')) {
                    chars.next();
                }
            } else if ch.is_ascii_alphabetic() || matches!(ch, '_' | '.' | '$') {
                let mut end = start + ch.len_utf8();
                while let Some(&(offset, next)) = chars.peek() {
                    if next.is_ascii_alphanumeric() || matches!(next, '_' | '.' | '$') {
                        chars.next();
                        end = offset + next.len_utf8();
                    } else {
                        break;
                    }
                }
                if !input[..start].ends_with('%') {
                    visit(start, &input[start..end]);
                }
            }
        }
    }

    fn rewrite_source_symbols(input: &str, renames: &HashMap<String, String>) -> String {
        let mut replacements = Vec::new();
        Self::visit_source_symbols(input, |start, name| {
            if let Some(replacement) = renames.get(name) {
                replacements.push((start, start + name.len(), replacement.as_str()));
            }
        });
        let mut result = String::new();
        let mut start = 0;
        for (from, to, replacement) in replacements {
            result.push_str(&input[start..from]);
            result.push_str(replacement);
            start = to;
        }
        result.push_str(&input[start..]);
        result
    }

    /// get all sections with type TEXT
    pub fn get_code_sections(&self) -> Vec<&Section> {
        self.sections.iter()
            .filter(|x| x.get_section_type() == SectionType::Text)
            .collect::<Vec<_>>()
    }

    /// get the maximum offset of all instructions in text sections
    pub fn get_maximum_instruction_offset(&self) -> Option<usize> {
        self.sections.iter()
            .filter(|x| x.get_section_type() == SectionType::Text)
            .max_by_key(|x| x.get_maximum_offset())
            .and_then(|x| x.get_maximum_offset())
    }
}

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn source_link_qualifies_labels_aliases_and_expressions_but_not_strings() {
            let mut config = CodeGenConfiguration::default();
            let mut program = crate::r5asm::assembler::parse_asm(
                ".text\npublic_fn:\n la a0, local\n ret\nfunction:\n ret\n .type function, @function\n.data\nlocal:\n .dword local+8\n .asciz \"local\"\n .equ alias, 4\n",
                &mut config,
            ).unwrap();
            let renames = program.namespace_local_symbols(
                "__tu1", &HashSet::from(["public_fn".to_string()]),
            );
            assert_eq!(renames.get("local").map(String::as_str), Some("__tu1_local"));
            assert_eq!(renames.get("alias").map(String::as_str), Some("__tu1_alias"));
            let emitted = program.sections.iter().flat_map(|section| section.get_all_items())
                .map(|item| item.get_item().generate_code_string()).collect::<Vec<_>>().join("\n");
            assert!(emitted.contains("__tu1_local+8"), "{emitted}");
            assert!(emitted.contains("\"local\""), "{emitted}");
            assert!(emitted.contains("public_fn:"), "{emitted}");
            assert!(program.source_symbol_references().contains("__tu1_local"));
            let type_directive = program.sections.iter().flat_map(|section| section.get_all_items())
                .filter_map(|item| item.get_directive())
                .find(|directive| directive.get_name() == &DirectiveName::Type).unwrap();
            assert_eq!(type_directive.get_parameters(), &["__tu1_function".to_string(), "@function".to_string()]);
        }

        fn first_text_instruction_name(program: &AsmProgram) -> String {
            program
                .get_code_sections()
                .into_iter()
                .flat_map(|section| section.get_all_items().iter())
                .find_map(|item| item.get_inc().map(|inc| inc.get_instruction_name().to_string()))
                .expect("program should contain at least one text instruction")
        }

        #[test]
        fn compact_optimization_is_off_by_default() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(false);
            let input = ".text\n_start:\nlw x8, x2, 4\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");

            assert_eq!(first_text_instruction_name(&program), "lw");
        }

        #[test]
        fn compact_optimization_uses_codegen_configuration_switch() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\nlw x8, x2, 4\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");

            assert_eq!(first_text_instruction_name(&program), "c.lwsp");
        }

        #[test]
        fn compact_optimization_converts_beq_and_bne_zero() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\nbeq x8, x0, 6\nbne x9, x0, 8\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");

            let names: Vec<String> = program
                .get_code_sections()
                .into_iter()
                .flat_map(|section| section.get_all_items().iter())
                .filter_map(|item| item.get_inc().map(|inc| inc.get_instruction_name().to_string()))
                .collect();

            assert_eq!(names, vec!["c.beqz".to_string(), "c.bnez".to_string()]);
        }

        #[test]
        fn compact_branch_zero_encodes_literal_offsets() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\nbeq x8, x0, 6\nbne x8, x0, -2\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                .expect("branches should encode")
                .into();

            assert_eq!(codes[0].to_vec(), vec![0x19, 0xc0]);
            assert_eq!(codes[1].to_vec(), vec![0x7d, 0xfc]);
        }

        #[test]
        fn compact_optimization_converts_negative_branches_and_preserves_operands() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\nbeq x8, x0, -2\nbne x9, x0, -4\nand x10, x10, x11\nsw x12, x13, 4\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");

            let names: Vec<String> = program
                .get_code_sections()
                .into_iter()
                .flat_map(|section| section.get_all_items().iter())
                .filter_map(|item| item.get_inc().map(|inc| inc.get_instruction_name().to_string()))
                .collect();

            assert_eq!(
                names,
                vec![
                    "c.beqz".to_string(),
                    "c.bnez".to_string(),
                    "c.and".to_string(),
                    "c.sw".to_string(),
                ]
            );

            let sw = program
                .get_code_sections()
                .into_iter()
                .flat_map(|section| section.get_all_items().iter())
                .filter_map(|item| item.get_inc())
                .find(|inc| inc.get_instruction_name() == "c.sw")
                .expect("c.sw should be emitted");
            assert_eq!(sw.get_r0().map(String::as_str), Some("x12"));
            assert_eq!(sw.get_r1().map(String::as_str), Some("x13"));
        }

        #[test]
        fn compact_bne_label_offset_reaches_fail() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\n\
ori x7, x0, 0\nli x8, 0\nbeq x8, x0, 6\n\
ori x7, x0, 1\nbne x7, x0, _fail\n\
li x8, 1\nbne x0, x8, 6\n\
ori x7, x0, 2\nbne x7, x0, _fail\n\
jal x0, 6\nori x7, x0, 4\nbne x7, x0, _fail\n\
li x8, 3\naddi x8, x8, -1\nbne x8, x0, -2\nbne x8, x0, _fail\n\
li a0, 42\nli a7, 93\necall\njal x0, 0\n\
_fail:\nli a0, 17\nli a7, 93\necall\njal x0, 0\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let labels = program.get_labels().expect("labels should exist");
            let fail = labels.get("_fail").expect("_fail label should exist");
            assert_eq!(fail.get_offset(), 0x3c);

            let label_bne = program
                .get_code_sections()
                .into_iter()
                .flat_map(|section| section.get_all_items().iter())
                .filter_map(|item| item.get_inc().map(|inc| (item.get_offset(), inc)))
                .find(|(offset, inc)| *offset == 0x2c && inc.get_instruction_name() == "c.bnez")
                .expect("label-backed c.bnez should exist");
            assert_eq!(
                label_bne.1.get_imm().and_then(|imm| imm.get_value()).as_deref(),
                Some("16")
            );
        }

        #[test]
        fn all_fail_branches_resolve_to_fail_label() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\n\
ori x7, x0, 0\nli x8, 0\nbeq x8, x0, 6\n\
ori x7, x0, 1\nbne x7, x0, _fail\n\
li x8, 1\nbne x0, x8, 6\n\
ori x7, x0, 2\nbne x7, x0, _fail\n\
jal x0, 6\nori x7, x0, 4\nbne x7, x0, _fail\n\
li x8, 3\naddi x8, x8, -1\nbne x8, x0, -2\nbne x8, x0, _fail\n\
li a0, 42\nli a7, 93\necall\njal x0, 0\n\
_fail:\nli a0, 17\nli a7, 93\necall\njal x0, 0\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                .expect("machine code should encode")
                .into();
            let mut code_offset = 0usize;
            for code in &codes {
                if code_offset == 0xc {
                    assert_eq!(code.to_vec(), 0x02039863u32.to_le_bytes());
                    break;
                }
                code_offset += code.to_vec().len();
            }

            let mut x7_offsets = Vec::new();
            for section in program.get_code_sections() {
                for item in section.get_all_items() {
                    if let Some(inc) = item.get_inc() {
                        let name = inc.get_instruction_name();
                        if name == "bne" || name == "c.bnez" {
                            let imm = inc.get_imm().and_then(|imm| imm.get_value());
                            if let Some(imm) = imm {
                                if let Ok(relative) = imm.parse::<i64>() {
                                    if inc.get_r0().map(String::as_str) == Some("x7") {
                                        x7_offsets.push(relative);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            assert_eq!(x7_offsets, vec![48, 36, 26]);
        }

        #[test]
        fn compact_control_instructions_encode_machine_code() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\njal x0, 6\njalr x0, x1, 0\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                .expect("control instructions should encode")
                .into();

            assert!(!codes.is_empty());
            assert!(codes.iter().all(|code| code.to_vec().len() == 2));
            assert_eq!(codes[0].to_vec(), vec![0x19, 0xa0]);
        }

        #[test]
        fn compact_li_encodes_full_destination_register() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\nli x8, 0\nli x8, 1\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                .expect("li instructions should encode")
                .into();

            assert_eq!(codes.len(), 2);
            assert_eq!(codes[0].to_vec(), vec![0x01, 0x44]);
            assert_eq!(codes[1].to_vec(), vec![0x05, 0x44]);
        }

        #[test]
        fn compact_addi_encodes_negative_immediate_and_full_register() {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(true);
            let input = ".text\n_start:\naddi x8, x8, -1\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                .expect("addi should encode")
                .into();

            assert_eq!(codes.len(), 1);
            assert_eq!(codes[0].to_vec(), vec![0x7d, 0x14]);
        }

        #[test]
        fn floating_conversion_rounding_modes_reach_instruction_bits() {
            let mut config = CodeGenConfiguration::default();
            for (mode, bits) in [
                ("rne", 0), ("rtz", 1), ("rdn", 2),
                ("rup", 3), ("rmm", 4), ("dyn", 7),
            ] {
                let source = format!(".text\n_start:\nfcvt.l.s x31, f30, {mode}\n");
                let mut program = crate::r5asm::assembler::parse_asm(&source, &mut config)
                    .expect("legal conversion rounding mode should parse");
                program.second_round(&mut config).expect("second round should pass");
                program.third_round().expect("third round should pass");
                let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())
                    .expect("conversion should encode").into();
                let bytes = codes.iter().flat_map(|code| code.to_vec()).collect::<Vec<_>>();
                let expected = 0xc020_0053u32 | (30 << 15) | (bits << 12) | (31 << 7);
                assert_eq!(bytes, expected.to_le_bytes(), "{mode}");
            }
            assert!(crate::r5asm::assembler::parse_asm(
                ".text\n_start:\nfcvt.l.s x31, f30\n", &mut config
            ).is_ok(), "the existing two-operand form must remain supported");
        }

        #[test]
        fn data_half_emits_little_endian_16_bit_values() {
            let mut config = CodeGenConfiguration::default();
            let input = ".data\n\
    .align 1\n\
    operands:\n\
    .half 0x3c00\n\
    .half 0\n\
    .half 0xffff\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let data_machine_codes = program
                .get_machine_code_from_data(SectionType::Data)
                .expect("data section should generate machine code");
            let data_bytes = data_machine_codes
                .into_iter()
                .flat_map(|x| x.to_vec())
                .collect::<Vec<_>>();

            assert_eq!(data_bytes, vec![0x00, 0x3c, 0x00, 0x00, 0xff, 0xff]);
        }

        #[test]
        fn data_word_resolves_text_function_label_address() {
            let mut config = CodeGenConfiguration::default();
            let input = ".text\n\
    function_add:\n\
    addi a0, a0, 1\n\
    .data\n\
    .word function_add\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let _segment_headers = program.generate_program_headers(&mut config)
                .expect("segment layout should be generated");

            let labels = program.get_labels()
                                                .expect("labels should be available");
            let function_addr = labels
                .get("function_add")
                .expect("function label should exist")
                .get_offset();

            let data_machine_codes = program
                .get_machine_code_from_data(SectionType::Data)
                .expect("data section should generate machine code");
            let data_bytes = data_machine_codes
                .into_iter()
                .flat_map(|x| x.to_vec())
                .collect::<Vec<_>>();

            assert!(data_bytes.len() >= 4, "data section should contain at least one .word");
            assert_eq!(&data_bytes[0..4], &(function_addr as u32).to_le_bytes());
        }

        #[test]
        fn floating_data_literals_are_not_replaced_by_matching_labels() {
            let mut config = CodeGenConfiguration::default();
            let input = ".text\n_start:\nret\n.data\nNaN:\n.float NaN\n\
                         .double NaN\n.dword NaN\n";
            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("parse both floating and address operands");
            assert_eq!(
                program.get_all_directives().iter().find(|directive| directive.get_name() == &DirectiveName::DWord)
                    .unwrap().get_parameters()[0].trim(),
                "NaN",
                "the integer address stays symbolic until data layout",
            );
            program.second_round(&mut config).expect("second round");
            program.third_round().expect("third round");
            program.generate_program_headers(&mut config).expect("lay out data");
            let address = program.get_labels().unwrap().get("NaN").unwrap().get_offset();
            let bytes = program.get_machine_code_from_data(SectionType::Data).unwrap()
                .into_iter().flat_map(|code| code.to_vec()).collect::<Vec<_>>();
            assert_eq!(bytes.len(), 20);
            assert!(f32::from_le_bytes(bytes[..4].try_into().unwrap()).is_nan());
            assert!(f64::from_le_bytes(bytes[4..12].try_into().unwrap()).is_nan());
            assert_eq!(bytes[12..], address.to_le_bytes());
        }

        #[test]
        fn packing_load_segments_is_opt_in_and_keeps_alignment() {
            use object::{Object, ObjectSegment};

            let input = ".text\n_start:\n ret\n.data\n.balign 256\nwide:\n .dword 7\n.align 4\nnarrow:\n .word 1\n\
                         .bss\nzeroed:\n .zero 16\n.rodata\nconstant:\n .dword 3\n";
            let build = |pack: bool| {
                let mut config = CodeGenConfiguration::default();
                config.set_pack_load_segments(pack);
                let mut program = crate::r5asm::assembler::parse_asm(input, &mut config).unwrap();
                program.second_round(&mut config).unwrap();
                program.third_round().unwrap();
                let bytes = program.generate_binary(&mut config).unwrap();
                let labels = program.get_labels().unwrap();
                let addresses = ["wide", "narrow"].map(|name| labels.get(name).unwrap().get_offset());
                (bytes, addresses)
            };
            let (unpacked, [first, _]) = build(false);
            // Hand-written programs place page tables at the start of `.data`.
            assert_eq!(first % 0x1000, 0);
            let (bytes, [wide, narrow]) = build(true);
            let elf = object::File::parse(bytes.as_slice()).unwrap();
            let mut pages = Vec::new();
            for segment in elf.segments() {
                let (offset, _) = segment.file_range();
                assert_eq!(offset % 0x1000, segment.address() % 0x1000, "loaders require congruent offsets");
                pages.push((segment.address() / 0x1000, (segment.address() + segment.size() - 1) / 0x1000));
            }
            pages.sort_unstable();
            assert_eq!(pages.len(), 4);
            assert!(pages.windows(2).all(|pair| pair[0].1 < pair[1].0), "{pages:?}");
            assert!(bytes.len() < 0x2000 && bytes.len() < unpacked.len(), "data and rodata share file pages");
            assert_eq!(wide % 256, 0);
            assert_eq!(narrow % 16, 0);
        }

        #[test]
        fn data_word_rejects_duplicated_text_label_reference() {
            let mut config = CodeGenConfiguration::default();
            let input = ".text\n\
    function_add:\n\
    addi a0, a0, 1\n\
    function_add:\n\
    addi a0, a0, 2\n\
    .data\n\
    .word function_add\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let _segment_headers = program.generate_program_headers(&mut config)
                .expect("segment layout should be generated");

            let data_result = program.get_machine_code_from_data(SectionType::Data);
            assert!(data_result.is_err(), "data section should reject duplicated text label references");

            match data_result {
                Err(AsmError::GeneralError(_, msg)) => {
                    assert!(msg.contains("defined multiple times in .text"), "unexpected error: {msg}");
                }
                Err(other) => panic!("unexpected error type: {other:?}"),
                Ok(_) => panic!("expected error for duplicated label reference"),
            }
        }

        #[test]
        fn data_word_ignores_duplicated_text_label_when_not_used() {
            let mut config = CodeGenConfiguration::default();
            let input = ".text\n\
    function_add:\n\
    addi a0, a0, 1\n\
    function_add:\n\
    addi a0, a0, 2\n\
    .data\n\
    .word 42\n";

            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)
                .expect("program should parse");
            program.second_round(&mut config).expect("second round should pass");
            program.third_round().expect("third round should pass");

            let _segment_headers = program.generate_program_headers(&mut config)
                .expect("segment layout should be generated");

            let data_machine_codes = program
                .get_machine_code_from_data(SectionType::Data)
                .expect("data section should succeed when duplicated text label is unused");
            let data_bytes = data_machine_codes
                .into_iter()
                .flat_map(|x| x.to_vec())
                .collect::<Vec<_>>();

            assert!(data_bytes.len() >= 4, "data section should contain at least one .word");
            assert_eq!(&data_bytes[0..4], &42u32.to_le_bytes());
        }

        #[test]
        fn parse_asm_rejects_instruction_inside_rodata_section() {
            let mut config = CodeGenConfiguration::default();
            let input = ".rodata\naddi x1, x2, 1\n";

            let result = crate::r5asm::assembler::parse_asm(input, &mut config);
            assert!(result.is_err(), "instruction in .rodata should fail semantic validation");

            match result {
                Err(AsmError::GeneralError(_, msg)) => {
                    assert!(msg.contains("not allowed in .rodata section"), "unexpected error message: {msg}");
                }
                Err(other) => panic!("unexpected error type: {other:?}"),
                Ok(_) => panic!("expected semantic error for instruction in .rodata"),
            }
        }

        #[test]
        fn parse_asm_rejects_instruction_inside_bss_section() {
            let mut config = CodeGenConfiguration::default();
            let input = ".bss\naddi x1, x2, 1\n";

            let result = crate::r5asm::assembler::parse_asm(input, &mut config);
            assert!(result.is_err(), "instruction in .bss should fail semantic validation");

            match result {
                Err(AsmError::GeneralError(_, msg)) => {
                    assert!(msg.contains("not allowed in .bss section"), "unexpected error message: {msg}");
                }
                Err(other) => panic!("unexpected error type: {other:?}"),
                Ok(_) => panic!("expected semantic error for instruction in .bss"),
            }
        }

        fn assemble_words(input: &str) -> Result<Vec<u32>, AsmError> {
            let mut config = CodeGenConfiguration::default();
            config.set_optimize_to_compact_code(false);
            let mut program = crate::r5asm::assembler::parse_asm(input, &mut config)?;
            program.second_round(&mut config)?;
            program.third_round()?;
            let codes: Vec<MachineCode> = program.get_code_bin(*config.get_build_target())?.into();
            Ok(codes
                .into_iter()
                .map(|c| {
                    let b = c.to_vec();
                    assert_eq!(b.len(), 4, "expected 32-bit instruction word");
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                })
                .collect())
        }

        #[test]
        fn fence_and_zifencei_encode_exact_spec_words() {
            let words = assemble_words(
                ".text\n_start:\n\
                 fence\n\
                 fence iorw, iorw\n\
                 fence rw, rw\n\
                 fence rw, w\n\
                 fence r, rw\n\
                 fence i, o\n\
                 fence.tso\n\
                 fence.i\n\
                 pause\n",
            )
            .expect("fence/fence.tso/fence.i/pause should assemble");

            assert_eq!(
                words,
                vec![
                    0x0ff0_000f, // fence -> fence iorw, iorw
                    0x0ff0_000f, // fence iorw, iorw
                    0x0330_000f, // fence rw, rw
                    0x0310_000f, // fence rw, w
                    0x0230_000f, // fence r, rw
                    0x0840_000f, // fence i, o
                    0x8330_000f, // fence.tso
                    0x0000_100f, // fence.i
                    0x0100_000f, // pause
                ]
            );

            assert!(
                assemble_words(".text\n_start:\nfence wr, rw\n").is_err(),
                "non-canonical fence ordering should be rejected"
            );
            assert!(
                assemble_words(".text\n_start:\nfence rr, w\n").is_err(),
                "duplicate fence ordering should be rejected"
            );
            let mut config = CodeGenConfiguration::default();
            let fence_i = Instruction::from_string("fence.i", &mut config)
                .expect("fence.i should parse");
            assert_eq!(
                super::super::meta::instruction_register_meta::InstructionRegisterMeta::get_inc_extension(&fence_i[0]),
                vec!["zifencei".to_string()]
            );
            let fence_tso = Instruction::from_string("fence.tso", &mut config)
                .expect("fence.tso should parse");
            assert_eq!(
                super::super::meta::instruction_register_meta::InstructionRegisterMeta::get_inc_extension(&fence_tso[0]),
                vec!["i".to_string()]
            );
        }

        #[test]
        fn zicsr_instructions_and_pseudos_encode_exact_spec_words() {
            let words = assemble_words(
                ".text\n_start:\n\
                 csrrw a0, fflags, a1\n\
                 csrrs a2, frm, a3\n\
                 csrrc a4, fcsr, a5\n\
                 csrrwi a0, fflags, 0\n\
                 csrrsi a2, frm, 7\n\
                 csrrci a4, fcsr, 31\n\
                 csrrs t0, 0x001, zero\n\
                 csrrw zero, mstatus, t1\n\
                 csrrw zero, mscratch, t2\n\
                 csrrs t3, mhpmcounter10, zero\n\
                 csrrs t4, pmpaddr12, zero\n\
                 csrr a0, fcsr\n\
                 csrw fflags, a1\n\
                 csrs fflags, a2\n\
                 csrc fflags, a3\n\
                 csrwi frm, 2\n\
                 csrsi fflags, 4\n\
                 csrci fflags, 8\n\
                 frrm a0\n\
                 fsrm a1, a2\n\
                 fsrm a3\n\
                 fsrmi a4, 3\n\
                 fsrmi 1\n\
                 fsflagsi a5, 16\n\
                 fsflagsi 5\n\
                 fscsr a6\n",
            )
            .expect("Zicsr base and pseudo instructions should assemble");

            assert_eq!(
                words,
                vec![
                    0x0015_9573, // csrrw a0(x10), fflags(0x001), a1(x11)
                    0x0026_a673, // csrrs a2(x12), frm(0x002), a3(x13)
                    0x0037_b773, // csrrc a4(x14), fcsr(0x003), a5(x15)
                    0x0010_5573, // csrrwi a0(x10), fflags(0x001), 0
                    0x0023_e673, // csrrsi a2(x12), frm(0x002), 7
                    0x003f_f773, // csrrci a4(x14), fcsr(0x003), 31
                    0x0010_22f3, // csrrs t0(x5), 0x001, zero
                    0x3003_1073, // csrrw zero, mstatus(0x300), t1(x6)
                    0x3403_9073, // csrrw zero, mscratch(0x340), t2(x7)
                    0xb0a0_2e73, // csrrs t3(x28), mhpmcounter10(0xb0a), zero
                    0x3bc0_2ef3, // csrrs t4(x29), pmpaddr12(0x3bc), zero
                    0x0030_2573, // csrr a0, fcsr -> csrrs a0, fcsr, x0
                    0x0015_9073, // csrw fflags, a1 -> csrrw x0, fflags, a1
                    0x0016_2073, // csrs fflags, a2 -> csrrs x0, fflags, a2
                    0x0016_b073, // csrc fflags, a3 -> csrrc x0, fflags, a3
                    0x0021_5073, // csrwi frm, 2 -> csrrwi x0, frm, 2
                    0x0012_6073, // csrsi fflags, 4 -> csrrsi x0, fflags, 4
                    0x0014_7073, // csrci fflags, 8 -> csrrci x0, fflags, 8
                    0x0020_2573, // frrm a0 -> csrrs a0, frm, x0
                    0x0026_15f3, // fsrm a1, a2 -> csrrw a1, frm, a2
                    0x0026_9073, // fsrm a3 -> csrrw x0, frm, a3
                    0x0021_d773, // fsrmi a4, 3 -> csrrwi a4, frm, 3
                    0x0020_d073, // fsrmi 1 -> csrrwi x0, frm, 1
                    0x0018_57f3, // fsflagsi a5, 16 -> csrrwi a5, fflags, 16
                    0x0012_d073, // fsflagsi 5 -> csrrwi x0, fflags, 5
                    0x0038_1073, // fscsr a6 -> csrrw x0, fcsr, a6
                ]
            );

            assert!(
                assemble_words(".text\n_start:\ncsrrwi a0, fflags, 32\n").is_err(),
                "uimm > 31 must be rejected"
            );
            assert!(
                assemble_words(".text\n_start:\ncsrrsi a0, fflags, -1\n").is_err(),
                "negative uimm must be rejected"
            );
            assert!(
                assemble_words(".text\n_start:\ncsrrs a0, 0x1000, zero\n").is_err(),
                "CSR address > 0xfff must be rejected"
            );
        }
    }
