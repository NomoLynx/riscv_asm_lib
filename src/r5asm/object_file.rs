use std::collections::{BTreeMap, HashMap, HashSet};

use object::write::{Object as WritableObject, Relocation, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, FileFlags, Object, ObjectSection, ObjectSymbol,
    RelocationFlags, RelocationTarget, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};

use super::asm_program::AsmProgram;
use super::assembler::parse_asm;
use super::code_gen_config::CodeGenConfiguration;
use super::directive::DirectiveName;
use super::elf_section::SectionType;
use super::r5asm_pest::{SectionItem, SectionItem2};
use super::register::Register;
use super::section_edit::nop_padding;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeSectionKind {
    Text,
    ReadOnly,
    Data,
    Bss,
    LinkWarning,
    InitArray,
}

#[derive(Clone, Debug)]
pub struct NativeSection {
    pub name: String,
    pub kind: NativeSectionKind,
    pub alignment: u64,
    pub data: Vec<u8>,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeSymbolKind {
    Function,
    Data,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeSymbolDefinition {
    Undefined,
    Absolute(u64),
    Section(usize, u64),
}

#[derive(Clone, Debug)]
pub struct NativeSymbol {
    pub name: String,
    pub kind: NativeSymbolKind,
    pub local: bool,
    pub weak: bool,
    /// Hidden or internal ELF visibility: usable by other objects, never exported by a dynamic link.
    pub hidden: bool,
    pub size: u64,
    pub definition: NativeSymbolDefinition,
}

#[derive(Clone, Debug)]
pub struct NativeRelocation {
    pub section: usize,
    pub offset: u64,
    pub symbol: usize,
    pub kind: object::elf::RelocationType,
    pub addend: i64,
    /// Followed by `R_RISCV_RELAX`: the linker may shorten the code this relocation patches.
    pub relax: bool,
}

#[derive(Clone, Debug)]
pub struct NativeObject {
    pub sections: Vec<NativeSection>,
    pub symbols: Vec<NativeSymbol>,
    pub relocations: Vec<NativeRelocation>,
    pub flags: u32,
}

const INIT_ARRAY: &str = ".init_array";
pub(crate) const INIT_ARRAY_STRIDE: u64 = 8;

pub fn append_init_array(input: &mut NativeObject, functions: &[usize]) -> Result<(), String> {
    if functions.is_empty() {
        return Ok(());
    }
    if input.sections.iter().any(|section| section.name == INIT_ARRAY) {
        return Err(object_error("object already contains an init array"));
    }
    for &index in functions {
        let symbol = input.symbols.get(index).ok_or_else(|| object_error("invalid init array symbol"))?;
        if !matches!(symbol.definition, NativeSymbolDefinition::Section(section, value)
            if input.sections.get(section).is_some_and(|section| section.kind == NativeSectionKind::Text && value < section.size))
        {
            return Err(object_error(format!("Init array symbol '{}' is not defined in text", symbol.name)));
        }
    }
    let section = input.sections.len();
    let size = (functions.len() as u64).checked_mul(INIT_ARRAY_STRIDE)
        .ok_or_else(|| object_error("init array size overflow"))?;
    input.sections.push(NativeSection {
        name: INIT_ARRAY.to_string(), kind: NativeSectionKind::InitArray, alignment: INIT_ARRAY_STRIDE,
        data: vec![0; usize::try_from(size).map_err(object_error)?], size,
    });
    input.relocations.extend(functions.iter().enumerate().map(|(index, &symbol)| NativeRelocation {
        section, offset: index as u64 * INIT_ARRAY_STRIDE, symbol,
        kind: object::elf::R_RISCV_64, addend: 0, relax: false,
    }));
    Ok(())
}

pub(crate) fn validate_init_array(section: &NativeSection) -> Result<(), String> {
    if section.name != INIT_ARRAY || section.alignment != INIT_ARRAY_STRIDE
        || section.size != section.data.len() as u64 || !section.size.is_multiple_of(INIT_ARRAY_STRIDE)
    {
        return Err(object_error("invalid RV64 init array layout"));
    }
    Ok(())
}

pub struct DataAddressRelocation {
    pub destination: String,
    pub destination_offset: u64,
    pub target: String,
    pub addend: i64,
}

fn object_error(error: impl std::fmt::Debug) -> String {
    format!("RISC-V object: {error:?}")
}

fn numeric_value(value: &str) -> Option<u64> {
    core_utils::number::get_u64_from_str(value).ok()
        .or_else(|| core_utils::number::get_i64_from_str(value).ok().map(|value| value as u64))
}

fn symbolic_value(value: &str) -> Option<(String, i64)> {
    let value = value.trim();
    let end = value.char_indices().find_map(|(index, ch)| {
        (!(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '$'))).then_some(index)
    }).unwrap_or(value.len());
    let name = &value[..end];
    if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let suffix = value[end..].trim();
    let addend = if suffix.is_empty() {
        0
    } else {
        let (negative, raw) = if let Some(raw) = suffix.strip_prefix('-') {
            (true, raw)
        } else {
            (false, suffix.strip_prefix('+')?)
        };
        let amount = i64::try_from(numeric_value(raw.trim())?).ok()?;
        if negative { amount.checked_neg()? } else { amount }
    };
    Some((name.to_string(), addend))
}

fn section_kind(kind: SectionType) -> Option<(NativeSectionKind, &'static str)> {
    match kind {
        SectionType::Text => Some((NativeSectionKind::Text, ".text")),
        SectionType::Readonlydata => Some((NativeSectionKind::ReadOnly, ".rodata")),
        SectionType::Data => Some((NativeSectionKind::Data, ".data")),
        SectionType::Bss => Some((NativeSectionKind::Bss, ".bss")),
        _ => None,
    }
}

/// Assemble actual instruction bytes and retain unresolved addresses as ELF relocations.
pub fn compile_relocatable(
    source: &AsmProgram,
    exported: &HashSet<String>,
    addresses: &[DataAddressRelocation],
    config: &mut CodeGenConfiguration,
) -> Result<Vec<u8>, String> {
    if config.get_linker_config().layout().is_some() {
        return Err(object_error("Markdown layouts require a whole-program static executable, not a relocatable object"));
    }
    if *config.get_build_target() != 8 {
        return Err(object_error("relocatable C objects currently require RV64"));
    }
    let weak_symbols = source.weak_symbols();
    let mut program = parse_asm("", config).map_err(object_error)?;
    program.append_link_unit(&mut source.clone());
    let mut config = config.clone();
    config.set_optimize_to_compact_code(false);
    program.second_round_for_object(&mut config, &weak_symbols).map_err(object_error)?;
    let relaxable = program.linker_relaxable();
    for kind in [SectionType::Text, SectionType::Readonlydata, SectionType::Data, SectionType::Bss] {
        program.update_section(kind, 0);
    }
    let mut result = NativeObject {
        sections: Vec::new(), symbols: Vec::new(), relocations: Vec::new(), flags: 4,
    };
    let mut symbol_indices = BTreeMap::new();
    let mut section_indices = Vec::new();
    let mut high_sites = HashSet::new();
    // Sizes recorded by `.size` directives.
    let label_sizes: HashMap<String, u64> = program.get_sections().iter()
        .flat_map(|section| section.get_label_offset_table().entries())
        .filter(|entry| entry.get_symbol_size() != 0)
        .map(|entry| (entry.get_label().name().to_string(), entry.get_symbol_size() as u64))
        .collect();
    for section in program.get_sections() {
        let kind = section_kind(section.get_section_type());
        let Some((kind, name)) = kind else {
            section_indices.push(None);
            continue;
        };
        let index = result.sections.len();
        section_indices.push(Some(index));
        let mut alignment = 1u64;
        for item in section.get_all_items() {
            if item.get_inc().is_some_and(|inc| inc.get_instruction_name().eq_ignore_ascii_case("auipc")
                && matches!(inc.rel_fun.as_deref(), Some("%pcrel_hi" | "%pcrel_hi_la")))
            {
                high_sites.insert((index, item.get_offset() as u64));
            }
            if let Some(power) = item.get_align() {
                alignment = alignment.max(1u64.checked_shl(power)
                    .ok_or_else(|| object_error("section alignment exceeds 64 bits"))?);
            }
            if let Some(label) = item.get_label() {
                if symbol_indices.contains_key(label) {
                    return Err(object_error(format!("duplicate label '{label}'")));
                }
                symbol_indices.insert(label.clone(), result.symbols.len());
                let weak = weak_symbols.contains(label.as_str());
                result.symbols.push(NativeSymbol {
                    name: label.clone(),
                    kind: if kind == NativeSectionKind::Text { NativeSymbolKind::Function } else { NativeSymbolKind::Data },
                    local: !weak && !exported.contains(label), weak, hidden: false,
                    size: label_sizes.get(label.as_str()).copied().unwrap_or(0),
                    definition: NativeSymbolDefinition::Section(index, item.get_offset() as u64),
                });
            }
            if let Some((name, value)) = item.get_directive().and_then(|directive| directive.get_equ()) {
                let value = numeric_value(value)
                    .ok_or_else(|| object_error(format!("unsupported alias expression '{value}'")))?;
                if symbol_indices.insert(name.clone(), result.symbols.len()).is_some() {
                    return Err(object_error(format!("duplicate alias '{name}'")));
                }
                let weak = weak_symbols.contains(name.as_str());
                result.symbols.push(NativeSymbol {
                    name: name.clone(), kind: NativeSymbolKind::Other, local: !weak, weak, hidden: false,
                    size: 0, definition: NativeSymbolDefinition::Absolute(value),
                });
            }
        }
        result.sections.push(NativeSection {
            name: name.to_string(), kind, alignment, data: Vec::new(), size: 0,
        });
    }
    let labels = program.get_labels().map_err(object_error)?;
    let label_offsets = program.get_labels().map_err(object_error)?.into();
    let registers = Register::new();
    for (input_index, section) in program.get_sections().iter().enumerate() {
        let Some(output_index) = section_indices[input_index] else {
            for item in section.get_all_items() {
                if item.get_item().get_size().map_err(object_error)? != 0 {
                    return Err(object_error("unsupported nonempty source section"));
                }
            }
            continue;
        };
        let mut high_pairs: HashMap<String, (String, u64)> = HashMap::new();
        for item in section.get_all_items() {
            let offset = item.get_offset() as u64;
            match item.get_item() {
                SectionItem::Instruction(instruction) => {
                    let mut instruction = instruction.clone();
                    // Relaxation can move code between a branch and its target, so relocate it.
                    if relaxable && result.sections[output_index].kind == NativeSectionKind::Text
                        && instruction.symbolic_branch_target.is_some()
                    {
                        if let Some(displacement) = instruction.get_imm_value_from_imm_string() {
                            let target = offset.checked_add_signed(i64::from(displacement))
                                .ok_or_else(|| object_error("branch target is outside its section"))?;
                            let anchor = format!(".Lr5asm_br_{output_index}_{target}");
                            let symbol = match symbol_indices.get(&anchor) {
                                Some(&symbol) => symbol,
                                None => {
                                    add_local_symbol(&mut result, &mut symbol_indices, anchor, output_index, target)?;
                                    result.symbols.len() - 1
                                }
                            };
                            result.relocations.push(NativeRelocation {
                                section: output_index, offset, symbol, addend: 0, relax: false,
                                kind: branch_relocation(instruction.get_instruction_name()),
                            });
                            // Like GNU as, keep the tentative offset; the linker rewrites it.
                        }
                    }
                    if let Some(value) = instruction.get_imm().and_then(|immediate| immediate.get_value()) {
                        if instruction.rel_fun.is_none() && registers.is_register_name(&value)
                            && !symbol_indices.contains_key(&value)
                            && !weak_symbols.contains(value.as_str())
                        {
                            let value = registers.get_register_value(Some(&value)).map_err(object_error)?;
                            instruction.set_imm_value(&value.to_string());
                        } else if instruction.get_instruction_name() == "jalr" && !instruction.indirect_low_anchor
                            && matches!(instruction.rel_fun.as_deref(), Some("%pcrel_lo" | "%pcrel_lo_la"))
                        {
                            // Only `call`/`tail` and far jumps generate this low half: like GNU as,
                            // describe the pair with one call relocation on its AUIPC.
                            let high = result.relocations.last_mut()
                                .filter(|r| r.section == output_index && r.offset.checked_add(4) == Some(offset)
                                    && r.kind == object::elf::R_RISCV_PCREL_HI20)
                                .ok_or_else(|| object_error("call has no matching AUIPC relocation"))?;
                            high.kind = object::elf::R_RISCV_CALL_PLT;
                            high.relax = relaxable && instruction.relaxation_enabled;
                            instruction.set_imm_value("0");
                            instruction.rel_fun = None;
                            instruction.set_virtual_address(0);
                        } else if numeric_value(&value).is_none() {
                            let (name, addend) = symbolic_value(&value)
                                .ok_or_else(|| object_error(format!("unsupported instruction expression '{value}'")))?;
                            let relocation = match instruction.rel_fun.as_deref() {
                                Some("%pcrel_hi" | "%pcrel_hi_la") => {
                                    let anchor = format!(".Lr5asm_hi_{output_index}_{offset}");
                                    add_local_symbol(&mut result, &mut symbol_indices, anchor.clone(), output_index, offset)?;
                                    let destination = instruction.get_r0().cloned()
                                        .ok_or_else(|| object_error("PC-relative high relocation has no destination register"))?;
                                    high_pairs.insert(destination, (anchor, offset));
                                    (object::elf::R_RISCV_PCREL_HI20, name, addend)
                                }
                                Some("%pcrel_lo" | "%pcrel_lo_la") => {
                                    let source = instruction.get_r1().cloned()
                                        .ok_or_else(|| object_error("PC-relative low relocation has no base register"))?;
                                    // A generated %pcrel_lo_la operand names the target, not an anchor;
                                    // only source-written indirect operands can name an AUIPC anchor.
                                    let explicit_anchor = instruction.rel_fun.as_deref() == Some("%pcrel_lo")
                                        && symbol_indices.get(&name).is_some_and(|&index| {
                                            matches!(result.symbols[index].definition,
                                                NativeSymbolDefinition::Section(section, position)
                                                    if high_sites.contains(&(section, position)))
                                        });
                                    if instruction.indirect_low_anchor && !explicit_anchor {
                                        return Err(object_error(format!("'%pcrel_lo({name})' requires an AUIPC high relocation anchor")));
                                    }
                                    let anchor = explicit_anchor.then(|| name.clone())
                                        .or_else(|| high_pairs.get(&source)
                                            .filter(|(_, position)| position.checked_add(4) == Some(offset))
                                            .map(|(anchor, _)| anchor.clone()))
                                        .or_else(|| symbol_indices.contains_key(&name).then(|| name.clone()))
                                        .ok_or_else(|| object_error(format!("unpaired PC-relative low relocation for '{name}'")))?;
                                    let kind = if instruction.inc_type == super::r5asm_pest::InstructionTypes::S {
                                        object::elf::R_RISCV_PCREL_LO12_S
                                    } else { object::elf::R_RISCV_PCREL_LO12_I };
                                    (kind, anchor, 0)
                                }
                                Some("%hi") => (object::elf::R_RISCV_HI20, name, addend),
                                Some("%lo") => {
                                    let kind = if instruction.inc_type == super::r5asm_pest::InstructionTypes::S {
                                        object::elf::R_RISCV_LO12_S
                                    } else { object::elf::R_RISCV_LO12_I };
                                    (kind, name, addend)
                                }
                                Some(other) => return Err(object_error(format!("unsupported instruction relocation '{other}'"))),
                                None if instruction.inc_type == super::r5asm_pest::InstructionTypes::B =>
                                    (object::elf::R_RISCV_BRANCH, name, addend),
                                None if instruction.get_instruction_name() == "jal" =>
                                    (object::elf::R_RISCV_JAL, name, addend),
                                None => return Err(object_error(format!("unsupported symbolic instruction operand '{value}'"))),
                            };
                            let relax = relaxable && instruction.relaxation_enabled
                                && matches!(instruction.rel_fun.as_deref(), Some("%pcrel_hi_la" | "%pcrel_lo_la"));
                            let symbol = ensure_symbol(&mut result, &mut symbol_indices, &weak_symbols, &relocation.1);
                            result.relocations.push(NativeRelocation {
                                section: output_index, offset, symbol, kind: relocation.0, addend: relocation.2, relax,
                            });
                            instruction.set_imm_value("0");
                            instruction.rel_fun = None;
                            instruction.set_virtual_address(0);
                        }
                    }
                    let mut encoded = SectionItem2::new(item.get_offset(), SectionItem::Instruction(instruction));
                    if encoded.get_inc().is_some_and(|instruction| instruction.get_imm().is_some()) {
                        let immediate = encoded.get_imm_value(&label_offsets, &registers, &Vec::new())
                            .map_err(object_error)?;
                        if let Some(instruction) = encoded.get_inc_mut() {
                            instruction.set_virtual_address(immediate);
                        }
                    }
                    let bytes: Vec<_> = program.get_machine_code_list_for_target(&encoded, &registers, &labels, 8)
                        .map_err(object_error)?.iter().flat_map(|code| code.to_vec()).collect();
                    if bytes.len() == 2 { result.flags |= 1; }
                    result.sections[output_index].data.extend(bytes);
                }
                SectionItem::Directive(directive) if directive.is_data_definition_directive() => {
                    let mut directive = directive.clone();
                    let width = match directive.get_name() {
                        DirectiveName::DWord | DirectiveName::EightByte | DirectiveName::Quad => Some(8),
                        DirectiveName::Word | DirectiveName::FourByte | DirectiveName::Long => Some(4),
                        _ => None,
                    };
                    if let Some(width) = width {
                        for (index, value) in directive.get_parameters_mut().iter_mut().enumerate() {
                            if numeric_value(value).is_some() { continue; }
                            let (name, addend) = symbolic_value(value)
                                .ok_or_else(|| object_error(format!("unsupported data address '{value}'")))?;
                            let symbol = ensure_symbol(&mut result, &mut symbol_indices, &weak_symbols, &name);
                            result.relocations.push(NativeRelocation {
                                section: output_index, offset: offset + (index * width) as u64,
                                symbol, kind: if width == 8 { object::elf::R_RISCV_64 } else { object::elf::R_RISCV_32 },
                                addend, relax: false,
                            });
                            *value = "0".to_string();
                        }
                    }
                    match directive.get_name() {
                        DirectiveName::Byte | DirectiveName::TwoByte | DirectiveName::FourByte
                        | DirectiveName::EightByte | DirectiveName::Short | DirectiveName::Long
                        | DirectiveName::Quad | DirectiveName::Half | DirectiveName::Word
                        | DirectiveName::DWord | DirectiveName::Space | DirectiveName::Zero => {
                            if directive.get_parameters().iter().any(|value| numeric_value(value).is_none()) {
                                return Err(object_error("object data directive requires a numeric value or supported address relocation"));
                            }
                        }
                        DirectiveName::Float | DirectiveName::Double => {
                            if directive.get_parameters().iter().any(|value| value.parse::<f64>().is_err()) {
                                return Err(object_error("invalid floating-point data value"));
                            }
                        }
                        _ => {}
                    }
                    let machine = directive.get_machine_code()
                        .ok_or_else(|| object_error("unsupported object data directive"))?;
                    result.sections[output_index].data.extend(machine.to_vec());
                }
                SectionItem::Directive(_) if item.reserved_padding().is_some() => {
                    // The linker trims this worst-case padding to what the final address needs.
                    let size = item.reserved_padding().unwrap_or_default();
                    let symbol = push_anchor(&mut result, output_index, offset);
                    result.relocations.push(NativeRelocation {
                        section: output_index, offset, symbol, kind: object::elf::R_RISCV_ALIGN,
                        addend: i64::from(size), relax: false,
                    });
                    result.sections[output_index].data.extend(nop_padding(size as usize));
                }
                SectionItem::Directive(directive) if directive.get_name() == &DirectiveName::Align => {
                    let size = directive.get_directive_size().map_err(object_error)?;
                    let end = result.sections[output_index].data.len().checked_add(size)
                        .ok_or_else(|| object_error("section size overflow"))?;
                    result.sections[output_index].data.resize(end, 0);
                }
                SectionItem::Directive(directive) if directive.get_name() == &DirectiveName::P2Align => {
                    let text = result.sections[output_index].kind == NativeSectionKind::Text;
                    let bytes = directive.p2align_padding(text).map_err(object_error)?;
                    result.sections[output_index].data.extend(bytes);
                }
                _ => {}
            }
        }
        result.sections[output_index].size = result.sections[output_index].data.len() as u64;
    }
    for address in addresses {
        let destination = symbol_indices.get(&address.destination)
            .ok_or_else(|| object_error(format!("missing initializer destination '{}'", address.destination)))?;
        let NativeSymbolDefinition::Section(section, offset) = result.symbols[*destination].definition else {
            return Err(object_error("initializer destination is not section-relative"));
        };
        let offset = offset.checked_add(address.destination_offset)
            .ok_or_else(|| object_error("initializer offset overflow"))?;
        if offset.checked_add(8).is_none_or(|end| end > result.sections[section].size) {
            return Err(object_error("address initializer exceeds its data section"));
        }
        let symbol = ensure_symbol(&mut result, &mut symbol_indices, &weak_symbols, &address.target);
        result.relocations.retain(|relocation| relocation.section != section || relocation.offset != offset);
        result.relocations.push(NativeRelocation {
            section, offset, symbol, kind: object::elf::R_RISCV_64, addend: address.addend, relax: false,
        });
    }
    write_object(&result)
}

fn branch_relocation(instruction: &str) -> object::elf::RelocationType {
    match instruction.to_ascii_lowercase().as_str() {
        "jal" => object::elf::R_RISCV_JAL,
        "c.j" | "c.jal" => object::elf::R_RISCV_RVC_JUMP,
        name if name.starts_with("c.") => object::elf::R_RISCV_RVC_BRANCH,
        _ => object::elf::R_RISCV_BRANCH,
    }
}

fn add_local_symbol(
    object: &mut NativeObject,
    symbols: &mut BTreeMap<String, usize>,
    name: String,
    section: usize,
    offset: u64,
) -> Result<(), String> {
    if symbols.insert(name.clone(), object.symbols.len()).is_some() {
        return Err(object_error(format!("reserved relocation anchor '{name}' is already defined")));
    }
    object.symbols.push(NativeSymbol {
        name, kind: NativeSymbolKind::Other, local: true, weak: false, hidden: false, size: 0,
        definition: NativeSymbolDefinition::Section(section, offset),
    });
    Ok(())
}

fn ensure_symbol(
    object: &mut NativeObject,
    symbols: &mut BTreeMap<String, usize>,
    weak_symbols: &HashSet<&str>,
    name: &str,
) -> usize {
    if let Some(index) = symbols.get(name) { return *index; }
    let index = object.symbols.len();
    symbols.insert(name.to_string(), index);
    object.symbols.push(NativeSymbol {
        name: name.to_string(), kind: NativeSymbolKind::Other, local: false, weak: weak_symbols.contains(name),
        hidden: false, size: 0, definition: NativeSymbolDefinition::Undefined,
    });
    index
}

pub fn write_object(input: &NativeObject) -> Result<Vec<u8>, String> {
    let mut output = WritableObject::new(BinaryFormat::Elf, Architecture::Riscv64, Endianness::Little);
    output.flags = FileFlags::Elf {
        os_abi: object::elf::ELFOSABI_NONE, abi_version: 0,
        e_flags: object::elf::FileFlags(input.flags),
    };
    let mut sections = Vec::new();
    let mut has_init_array = false;
    for section in &input.sections {
        if !section.alignment.is_power_of_two() {
            return Err(object_error("section alignment must be a nonzero power of two"));
        }
        let kind = match section.kind {
            NativeSectionKind::Text => SectionKind::Text,
            NativeSectionKind::ReadOnly => SectionKind::ReadOnlyData,
            NativeSectionKind::Data | NativeSectionKind::InitArray => SectionKind::Data,
            NativeSectionKind::Bss => SectionKind::UninitializedData,
            NativeSectionKind::LinkWarning => SectionKind::Other,
        };
        let index = output.add_section(Vec::new(), section.name.as_bytes().to_vec(), kind);
        if section.kind == NativeSectionKind::InitArray {
            validate_init_array(section)?;
            if has_init_array {
                return Err(object_error("duplicate init array"));
            }
            has_init_array = true;
            output.section_mut(index).flags = object::SectionFlags::Elf {
                sh_type: object::elf::SHT_INIT_ARRAY,
                sh_flags: object::elf::SHF_ALLOC | object::elf::SHF_WRITE,
            };
        }
        if section.kind == NativeSectionKind::Bss {
            output.append_section_bss(index, section.size, section.alignment);
        } else {
            output.append_section_data(index, &section.data, section.alignment);
        }
        sections.push(index);
    }
    let mut symbols = Vec::new();
    for symbol in &input.symbols {
        let (section, value) = match symbol.definition {
            NativeSymbolDefinition::Undefined => (SymbolSection::Undefined, 0),
            NativeSymbolDefinition::Absolute(value) => (SymbolSection::Absolute, value),
            NativeSymbolDefinition::Section(section, value) => (
                SymbolSection::Section(*sections.get(section).ok_or_else(|| object_error("invalid symbol section"))?),
                value,
            ),
        };
        symbols.push(output.add_symbol(Symbol {
            name: symbol.name.as_bytes().to_vec(), value, size: symbol.size,
            kind: match symbol.kind {
                NativeSymbolKind::Function => SymbolKind::Text,
                NativeSymbolKind::Data => SymbolKind::Data,
                NativeSymbolKind::Other => SymbolKind::Label,
            },
            scope: if symbol.local { SymbolScope::Compilation }
                else if symbol.hidden { SymbolScope::Linkage }
                else { SymbolScope::Dynamic },
            weak: symbol.weak, section, flags: SymbolFlags::None,
        }));
    }
    for relocation in &input.relocations {
        output.add_relocation(
            *sections.get(relocation.section).ok_or_else(|| object_error("invalid relocation section"))?,
            Relocation {
                offset: relocation.offset,
                symbol: *symbols.get(relocation.symbol).ok_or_else(|| object_error("invalid relocation symbol"))?,
                addend: relocation.addend,
                flags: RelocationFlags::Elf { r_type: relocation.kind },
            },
        ).map_err(object_error)?;
        if relocation.relax {
            // The marker follows its relocation; linkers ignore its symbol.
            output.add_relocation(sections[relocation.section], Relocation {
                offset: relocation.offset, symbol: symbols[relocation.symbol], addend: 0,
                flags: RelocationFlags::Elf { r_type: object::elf::R_RISCV_RELAX },
            }).map_err(object_error)?;
        }
    }
    let mut bytes = output.write().map_err(object_error)?;
    if has_init_array {
        set_init_array_entry_size(&mut bytes)?;
    }
    Ok(bytes)
}

fn set_init_array_entry_size(bytes: &mut [u8]) -> Result<(), String> {
    use object::read::elf::{ElfFile64, FileHeader};
    use std::mem::{offset_of, size_of};

    // The generic ELF writer does not expose sh_entsize for allocated arrays.
    let start = {
        let elf = ElfFile64::<object::LittleEndian>::parse(&*bytes).map_err(object_error)?;
        let index = elf.section_by_name(INIT_ARRAY).ok_or_else(|| object_error("missing init array section"))?.index().0;
        let header = elf.elf_header();
        let table = usize::try_from(header.e_shoff(elf.endian())).map_err(object_error)?;
        let stride = usize::from(header.e_shentsize(elf.endian()));
        let entry_size_field = offset_of!(object::elf::SectionHeader64<object::LittleEndian>, sh_entsize);
        index.checked_mul(stride).and_then(|offset| offset.checked_add(table))
            .and_then(|offset| offset.checked_add(entry_size_field))
            .ok_or_else(|| object_error("init array section header offset overflow"))?
    };
    let end = start.checked_add(size_of::<u64>()).ok_or_else(|| object_error("init array field offset overflow"))?;
    let field = bytes.get_mut(start..end).ok_or_else(|| object_error("init array section header is out of bounds"))?;
    field.copy_from_slice(&INIT_ARRAY_STRIDE.to_le_bytes());
    Ok(())
}

fn push_anchor(object: &mut NativeObject, section: usize, offset: u64) -> usize {
    object.symbols.push(NativeSymbol {
        name: String::new(), kind: NativeSymbolKind::Other, local: true, weak: false, hidden: false,
        size: 0, definition: NativeSymbolDefinition::Section(section, offset),
    });
    object.symbols.len() - 1
}

pub fn read_object(bytes: &[u8]) -> Result<NativeObject, String> {
    let input = object::File::parse(bytes).map_err(object_error)?;
    if input.format() != BinaryFormat::Elf || input.architecture() != Architecture::Riscv64
        || input.endianness() != Endianness::Little || input.kind() != object::ObjectKind::Relocatable
    {
        return Err(object_error("expected a little-endian RV64 ELF ET_REL object"));
    }
    let flags = match input.flags() {
        FileFlags::Elf { e_flags, .. } if e_flags.0 & 6 == 4 && e_flags.0 & !7 == 0 => e_flags.0,
        _ => return Err(object_error("only the RV64 LP64D object ABI is supported")),
    };
    let mut result = NativeObject { sections: Vec::new(), symbols: Vec::new(), relocations: Vec::new(), flags };
    let mut section_indices = HashMap::new();
    for section in input.sections() {
        let name = section.name().map_err(object_error)?;
        // Nothing here registers unwind frames or emits PT_GNU_EH_FRAME, so call frame data is unused.
        if name == ".eh_frame" {
            continue;
        }
        let kind = if let Some(symbol) = name.strip_prefix(".gnu.warning.") {
            if symbol.is_empty() || matches!(section.flags(), object::SectionFlags::Elf { sh_flags, .. }
                if sh_flags.0 & object::elf::SHF_ALLOC.0 != 0)
            {
                return Err(object_error(format!("invalid non-allocated link warning section '{name}'")));
            }
            NativeSectionKind::LinkWarning
        } else if name == INIT_ARRAY {
            if !matches!(section.flags(), object::SectionFlags::Elf { sh_type, sh_flags }
                if sh_type == object::elf::SHT_INIT_ARRAY && sh_flags == (object::elf::SHF_ALLOC | object::elf::SHF_WRITE))
            {
                return Err(object_error("invalid ELF init array type or flags"));
            }
            NativeSectionKind::InitArray
        } else { match section.kind() {
            SectionKind::Text => NativeSectionKind::Text,
            SectionKind::ReadOnlyData | SectionKind::ReadOnlyString => NativeSectionKind::ReadOnly,
            SectionKind::Data => NativeSectionKind::Data,
            SectionKind::UninitializedData => NativeSectionKind::Bss,
            SectionKind::Tls | SectionKind::UninitializedTls =>
                return Err(object_error("thread-local sections are not supported")),
            _ => {
                if matches!(section.flags(), object::SectionFlags::Elf { sh_flags, .. }
                    if sh_flags.0 & object::elf::SHF_ALLOC.0 != 0)
                {
                    return Err(object_error(format!("unsupported allocated section '{name}'")));
                }
                continue;
            }
        }};
        if !section.align().is_power_of_two() {
            return Err(object_error("invalid input section alignment"));
        }
        section_indices.insert(section.index(), result.sections.len());
        let native = NativeSection {
            name: name.to_string(), kind,
            alignment: section.align(), data: section.data().map_err(object_error)?.to_vec(),
            size: section.size(),
        };
        if kind == NativeSectionKind::InitArray {
            validate_init_array(&native)?;
        }
        result.sections.push(native);
    }
    let mut symbol_indices = HashMap::new();
    for symbol in input.symbols() {
        if symbol.kind() == SymbolKind::File { continue; }
        let mut hidden = false;
        if let SymbolFlags::Elf { st_info, st_other } = symbol.flags() {
            if st_info.0 & 15 == object::elf::STT_GNU_IFUNC.0 {
                return Err(object_error("indirect-function resolver objects are unsupported"));
            }
            if !symbol.is_local() {
                let visibility = st_other.0 & 3;
                hidden = visibility == object::elf::STV_HIDDEN.0 || visibility == object::elf::STV_INTERNAL.0;
                if !hidden && visibility != object::elf::STV_DEFAULT.0 {
                    return Err(object_error(format!("non-default global visibility is unsupported for '{}'", symbol.name().map_err(object_error)?)));
                }
            }
        }
        let definition = match symbol.section() {
            object::SymbolSection::Undefined => NativeSymbolDefinition::Undefined,
            object::SymbolSection::Absolute => NativeSymbolDefinition::Absolute(symbol.address()),
            object::SymbolSection::Section(section) => {
                let Some(index) = section_indices.get(&section) else { continue; };
                NativeSymbolDefinition::Section(*index, symbol.address())
            }
            object::SymbolSection::Common => return Err(object_error("common symbols require -fno-common objects")),
            _ => continue,
        };
        symbol_indices.insert(symbol.index(), result.symbols.len());
        result.symbols.push(NativeSymbol {
            name: symbol.name().map_err(object_error)?.to_string(),
            kind: match symbol.kind() {
                SymbolKind::Text => NativeSymbolKind::Function,
                SymbolKind::Data => NativeSymbolKind::Data,
                _ => NativeSymbolKind::Other,
            },
            local: symbol.is_local(), weak: symbol.is_weak(), hidden, size: symbol.size(), definition,
        });
    }
    for section in input.sections() {
        let Some(section_index) = section_indices.get(&section.index()) else { continue; };
        for (offset, relocation) in section.relocations() {
            let RelocationFlags::Elf { r_type: kind } = relocation.flags() else {
                return Err(object_error("unsupported relocation encoding"));
            };
            if kind == object::elf::R_RISCV_NONE { continue; }
            if kind == object::elf::R_RISCV_RELAX {
                if let Some(previous) = result.relocations.last_mut()
                    .filter(|r| r.section == *section_index && r.offset == offset)
                {
                    previous.relax = true;
                }
                continue;
            }
            if relocation.has_implicit_addend() {
                return Err(object_error("RISC-V input requires explicit RELA addends"));
            }
            let symbol = match relocation.target() {
                RelocationTarget::Symbol(index) => *symbol_indices.get(&index)
                    .ok_or_else(|| object_error("relocation refers to an unsupported symbol section"))?,
                RelocationTarget::Section(index) => {
                    let section = *section_indices.get(&index)
                        .ok_or_else(|| object_error("relocation refers to an unsupported section"))?;
                    push_anchor(&mut result, section, 0)
                }
                // GNU alignment relocations name no symbol; anchor one at the padding.
                RelocationTarget::Absolute if kind == object::elf::R_RISCV_ALIGN => {
                    push_anchor(&mut result, *section_index, offset)
                }
                _ => return Err(object_error("unsupported relocation target")),
            };
            result.relocations.push(NativeRelocation {
                section: *section_index, offset, symbol, kind, addend: relocation.addend(), relax: false,
            });
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnu_object_hidden_symbols_alignment_and_unwind_tables_are_read() {
        let mut file = WritableObject::new(BinaryFormat::Elf, Architecture::Riscv64, Endianness::Little);
        file.flags = FileFlags::Elf {
            os_abi: object::elf::ELFOSABI_NONE, abi_version: 0, e_flags: object::elf::FileFlags(5),
        };
        let text = file.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
        file.append_section_data(text, &[0x13, 0, 0, 0, 0x01, 0, 0x82, 0x80], 8);
        let unwind = file.add_section(Vec::new(), b".eh_frame".to_vec(), SectionKind::ReadOnlyData);
        file.append_section_data(unwind, &[0; 8], 8);
        let helper = file.add_symbol(Symbol {
            name: b"helper".to_vec(), value: 0, size: 8, kind: SymbolKind::Text,
            scope: SymbolScope::Linkage, weak: false, section: SymbolSection::Section(text), flags: SymbolFlags::None,
        });
        for (section, offset, kind) in [
            (text, 0, object::elf::R_RISCV_ALIGN), (unwind, 4, object::elf::R_RISCV_32_PCREL),
        ] {
            file.add_relocation(section, Relocation {
                offset, symbol: helper, addend: 6, flags: RelocationFlags::Elf { r_type: kind },
            }).unwrap();
        }
        let mut bytes = file.write().unwrap();
        // GNU as gives alignment relocations no symbol, which the writer cannot express.
        let (start, size) = object::File::parse(&*bytes).unwrap()
            .section_by_name(".rela.text").unwrap().file_range().unwrap();
        for entry in bytes[start as usize..(start + size) as usize].chunks_exact_mut(24) {
            entry[12..16].fill(0);
        }
        let object = read_object(&bytes).unwrap();
        assert_eq!(object.sections.len(), 1);
        let helper = object.symbols.iter().find(|symbol| symbol.name == "helper").unwrap();
        assert!(helper.hidden && !helper.local);
        let [align] = &object.relocations[..] else { panic!("{:?}", object.relocations) };
        assert_eq!((align.kind, align.offset, align.addend), (object::elf::R_RISCV_ALIGN, 0, 6));
        assert_eq!(object.symbols[align.symbol].definition, NativeSymbolDefinition::Section(0, 0));
        let round_trip = read_object(&write_object(&object).unwrap()).unwrap();
        assert!(round_trip.symbols.iter().any(|symbol| symbol.name == "helper" && symbol.hidden));
        assert_eq!(round_trip.relocations.len(), 1);
    }

    #[test]
    fn object_reader_rejects_visibility_and_resolver_semantics_it_cannot_preserve() {
        for (kind, visibility, diagnostic) in [
            (object::elf::STT_FUNC, object::elf::STV_PROTECTED, "non-default global visibility"),
            (object::elf::STT_GNU_IFUNC, object::elf::STV_DEFAULT, "indirect-function resolver"),
        ] {
            let mut file = WritableObject::new(BinaryFormat::Elf, Architecture::Riscv64, Endianness::Little);
            file.flags = FileFlags::Elf {
                os_abi: object::elf::ELFOSABI_NONE, abi_version: 0, e_flags: object::elf::FileFlags(4),
            };
            let text = file.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
            file.append_section_data(text, &0x00008067u32.to_le_bytes(), 4);
            file.add_symbol(Symbol {
                name: b"unsupported".to_vec(), value: 0, size: 4, kind: SymbolKind::Text,
                scope: SymbolScope::Dynamic, weak: false, section: SymbolSection::Section(text),
                flags: SymbolFlags::Elf { st_info: object::elf::STB_GLOBAL | kind, st_other: visibility.into() },
            });
            let error = read_object(&file.write().unwrap()).unwrap_err();
            assert!(error.contains(diagnostic), "{error}");
        }
    }

    #[test]
    fn object_immediate_register_constants_follow_the_native_operand_resolver() {
        let mut config = CodeGenConfiguration::default();
        let source = parse_asm(".text\n_start:\n addi a0, x0, x0\n li a7, 93\n ecall\n", &mut config).unwrap();
        let bytes = compile_relocatable(
            &source, &HashSet::from(["_start".to_string()]), &[], &mut config,
        ).unwrap();
        let parsed = read_object(&bytes).unwrap();
        assert!(parsed.relocations.is_empty());
        let text = parsed.sections.iter().find(|section| section.kind == NativeSectionKind::Text).unwrap();
        assert_eq!(&text.data[..4], &0x00000513u32.to_le_bytes());
    }

    #[test]
    fn gnu_local_labels_keep_branch_directions_and_explicit_low_anchors() {
        let mut config = CodeGenConfiguration::default();
        let program = parse_asm(
            ".text\nentry:\n1:\n bne a0, a1, 1b\n bne a0, a1, 1f\n\
             1:\n.Lhigh:\n auipc t0, %pcrel_hi(.Lvalue)\n auipc t0, %pcrel_hi(.Lother)\n\
             addi t1, t0, %pcrel_lo(1b)\n bleu a0, a1, .Ldone\n\
             .Ldone:\n la t2, .Lhigh\n ret\n.rodata\n.Lvalue:\n .word 1\n.Lother:\n .word 2\n",
            &mut config,
        ).unwrap();
        let bytes = compile_relocatable(
            &program, &HashSet::from(["entry".into()]), &[], &mut config,
        ).unwrap();
        let object = read_object(&bytes).unwrap();
        let text = &object.sections[0].data;
        let word = |offset: usize| u32::from_le_bytes(text[offset..offset + 4].try_into().unwrap());
        assert_eq!(word(0), 0x00b5_1063); // bne a0, a1, 0
        assert_eq!(word(4), 0x00b5_1263); // bne a0, a1, 4
        assert_eq!(word(20), 0x00a5_f263); // bgeu a1, a0, 4
        let low = object.relocations.iter()
            .find(|r| r.kind == object::elf::R_RISCV_PCREL_LO12_I && r.offset == 16).unwrap();
        let anchor = &object.symbols[low.symbol];
        assert!(anchor.local);
        assert_eq!(anchor.definition, NativeSymbolDefinition::Section(0, 8));
        let generated_low = object.relocations.iter()
            .find(|r| r.kind == object::elf::R_RISCV_PCREL_LO12_I && r.offset == 28).unwrap();
        assert_eq!(object.symbols[generated_low.symbol].definition, NativeSymbolDefinition::Section(0, 24));

        for (source, direction) in [
            (".text\n1:\n j 1f\n", "following"),
            (".text\n j 1b\n1:\n ret\n", "preceding"),
        ] {
            let error = parse_asm(source, &mut config).unwrap_err().to_string();
            assert!(error.contains(&format!("no {direction} definition for numeric label")), "{error}");
        }
    }

    #[test]
    fn gnu_constant_immediates_encode_like_folded_operands() {
        let assemble = |source: &str| {
            let mut config = CodeGenConfiguration::default();
            let program = parse_asm(source, &mut config).map_err(object_error)?;
            compile_relocatable(&program, &HashSet::new(), &[], &mut config)
        };
        let folded = assemble(
            ".text\n sd ra, 0(a0)\n fsd fs1, 120(a0)\n fld fs1, 120(a0)\n\
             andi t0, a2, -8\n slli a2, a0, 3\n",
        ).unwrap();
        let computed = assemble(
            ".text\n sd ra, 0*8(a0)\n fsd fs1, 14*8 + 1*8(a0)\n fld fs1, 14*8 + 1*8(a0)\n\
             andi t0, a2, ~(8 - 1)\n slli a2, a0, 1 + 8 >> 2\n",
        ).unwrap();
        assert_eq!(folded, computed);
        assert!(assemble(".text\n sd ra, 256*8(a0)\n").unwrap_err().contains("out of 12-bit signed range"));
        for invalid in ["8/(3-3)", "2*9223372036854775807", "1<<64"] {
            let error = assemble(&format!(".text\n sd ra, {invalid}(a0)\n")).unwrap_err();
            assert!(error.contains("invalid or overflowing integer expression"), "{error}");
        }
    }

    #[test]
    fn gnu_immediate_aliases_match_gnu_encodings_and_keep_register_forms() {
        let assemble = |source: &str| {
            let mut config = CodeGenConfiguration::default();
            let program = parse_asm(source, &mut config).map_err(object_error)?;
            let bytes = compile_relocatable(&program, &HashSet::new(), &[], &mut config)?;
            Ok::<_, String>(read_object(&bytes)?.sections.remove(0).data)
        };
        let code = assemble(
            ".text\n and a0, t0, 2 * 21\n add a1, a2, 14*8 + 8\n\
             sll t1, a4, 1 + 8 >> 2\n srl a2, a3, 8*8 -16\n AND a0, a1, a2\n",
        ).unwrap();
        let gnu_words = [0x02a2_f513u32, 0x0786_0593, 0x0037_1313, 0x0306_d613, 0x00c5_f533];
        assert_eq!(code, gnu_words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
        assert!(assemble(".text\n and a0, a1, 4095\n").unwrap_err().contains("out of 12-bit signed range"));
        assert!(assemble(".text\n sll a0, a1, 64\n").unwrap_err().contains("shift amount"));
    }

    #[test]
    fn indirect_low_relocations_preserve_link_register_and_nonadjacent_anchor() {
        let mut config = CodeGenConfiguration::default();
        let source = ".text\nentry:\n1: auipc t0, %pcrel_hi(target)\n addi s0, s0, 1\n\
                      jalr t0, %pcrel_lo(1b)\n jr t0, %pcrel_lo(1b)\n\
                      jalr a1, %pcrel_lo(1b)(t0)\n jalr a1, t0, %pcrel_lo(1b)\n\
                      jr t0\n jalr a1, 8(t0)\ntarget:\n ret\n";
        let assemble = |source, config: &mut CodeGenConfiguration| {
            let program = parse_asm(source, config).map_err(object_error)?;
            compile_relocatable(&program, &HashSet::new(), &[], config)
        };
        let bytes = assemble(source, &mut config).unwrap();
        let object = read_object(&bytes).unwrap();
        let text = &object.sections[0].data;
        let words = [0x0002_80e7u32, 0x0002_8067, 0x0002_85e7, 0x0002_85e7, 0x0002_8067, 0x0082_85e7];
        assert_eq!(&text[8..32], words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
        let lows: Vec<_> = object.relocations.iter()
            .filter(|r| r.kind == object::elf::R_RISCV_PCREL_LO12_I).collect();
        assert_eq!(lows.iter().map(|r| r.offset).collect::<Vec<_>>(), [8, 12, 16, 20]);
        assert!(lows.iter().all(|r| object.symbols[r.symbol].definition == NativeSymbolDefinition::Section(0, 0)));
        assert!(assemble(
            ".text\n auipc t0, %pcrel_hi(target)\n jalr t0, %pcrel_lo(target)\ntarget:\n ret\n",
            &mut config,
        ).unwrap_err().contains("requires an AUIPC high relocation anchor"));
    }

    #[test]
    fn p2align_pads_code_with_nops_and_data_with_zeros() {
        let mut config = CodeGenConfiguration::default();
        let program = parse_asm(
            ".text\n addi a0, zero, 42\n .p2align 4\naligned:\n ret\n\
             .data\n .byte 1\n .p2align 3\nvalue:\n .byte 2\n",
            &mut config,
        ).unwrap();
        let object = read_object(
            &compile_relocatable(&program, &HashSet::new(), &[], &mut config).unwrap(),
        ).unwrap();
        assert_eq!(object.sections[0].alignment, 16);
        assert_eq!(&object.sections[0].data[4..16], &[0x13, 0, 0, 0].repeat(3));
        assert_eq!(object.sections[1].alignment, 8);
        assert_eq!(object.sections[1].data, [1, 0, 0, 0, 0, 0, 0, 0, 2]);
        assert_eq!(object.symbols.iter().find(|s| s.name == "aligned").unwrap().definition,
            NativeSymbolDefinition::Section(0, 16));
        assert!(parse_asm(".text\n .p2align 64\n", &mut config).unwrap_err().to_string()
            .contains(".p2align expects a power in"));
    }

    #[test]
    fn object_semicolon_separators_preserve_operands_and_string_bytes() {
        let assemble = |source| {
            let mut config = CodeGenConfiguration::default();
            let program = parse_asm(source, &mut config).unwrap();
            compile_relocatable(&program, &HashSet::from(["entry".into()]), &[], &mut config).unwrap()
        };
        let baseline = ".option norelax\n.text\n.globl entry\nentry:\n addi a0, x0, 42\n ret\n.data\n .string \"a;b\"\n";
        let separated = ".option norelax; .text; .globl entry; entry: addi a0, x0, 42; ret; # .data; ignored\n.data; .string \"a;b\";\n";
        let object = read_object(&assemble(separated)).unwrap();
        assert_eq!(assemble(separated), assemble(baseline));
        assert!(object.sections.iter().any(|section| section.data.starts_with(b"a;b\0")));

        let mut config = CodeGenConfiguration::default();
        assert!(parse_asm(".text; entry: addi a0,; x0, 42\n", &mut config).is_err());
    }

    #[test]
    fn native_object_preserves_infinite_float_directives_and_reports_invalid_operands() {
        let mut config = CodeGenConfiguration::default();
        let source = parse_asm(
            ".rodata\nvalues:\n .double inf\n .float -inf\n .float 1.5 + 2.0\n",
            &mut config,
        ).unwrap();
        let bytes = compile_relocatable(&source, &HashSet::new(), &[], &mut config).unwrap();
        let object = read_object(&bytes).unwrap();
        let data = &object.sections.iter().find(|section| section.kind == NativeSectionKind::ReadOnly)
            .unwrap().data;
        assert_eq!(*data, [f64::INFINITY.to_le_bytes().as_slice(), &f32::NEG_INFINITY.to_le_bytes(),
            &3.5f32.to_le_bytes()].concat());
        let error = parse_asm(".data\n .double not_a_float\n", &mut config).unwrap_err();
        assert!(error.get_error_message().contains("invalid floating operand"), "{error:?}");
    }

    #[test]
    fn gnu_srodata_constants_are_read_only_and_relocatable() {
        let mut config = CodeGenConfiguration::default();
        let program = parse_asm(
            ".text\nentry:\n ld a0, mask\n ret\n\
             .section .srodata.cst8, \"aM\", @progbits, 8\n .align 3\nmask:\n .dword 0x7f7f7f7f7f7f7f7f\n",
            &mut config,
        ).unwrap();
        let object = read_object(
            &compile_relocatable(&program, &HashSet::from(["entry".into()]), &[], &mut config).unwrap(),
        ).unwrap();
        let (section, constants) = object.sections.iter().enumerate()
            .find(|(_, section)| section.kind == NativeSectionKind::ReadOnly).unwrap();
        assert_eq!(constants.alignment, 8);
        assert_eq!(constants.data, [0x7f; 8]);
        let high = object.relocations.iter().find(|r| r.kind == object::elf::R_RISCV_PCREL_HI20).unwrap();
        assert_eq!(object.symbols[high.symbol].definition, NativeSymbolDefinition::Section(section, 0));
        assert!(parse_asm(".section .srodata.cst8,\"aw\",@progbits,8\n .dword 1\n", &mut config).is_err());
    }

    #[test]
    fn object_roundtrip_preserves_native_code_exports_and_address_relocations() {
        let mut config = CodeGenConfiguration::default();
        let source = parse_asm(
            ".text\nhelper:\n la a0, shared\n call imported\n ret\n.data\n .align 3\nshared:\n .dword 12\npointer:\n .dword shared+8\n", &mut config,
        ).unwrap();
        let bytes = compile_relocatable(
            &source, &HashSet::from(["helper".to_string(), "shared".to_string()]), &[], &mut config,
        ).unwrap();
        let parsed = read_object(&bytes).unwrap();
        let standard = object::File::parse(&*bytes).unwrap();
        assert_eq!(standard.symbol_by_name("helper").unwrap().scope(), SymbolScope::Dynamic);
        assert!(parsed.sections.iter().any(|section| section.kind == NativeSectionKind::Text && section.size >= 16));
        assert!(parsed.symbols.iter().any(|symbol| symbol.name == "helper" && !symbol.local));
        assert!(parsed.symbols.iter().any(|symbol| symbol.name == "pointer" && symbol.local));
        assert!(parsed.symbols.iter().any(|symbol| symbol.name == "imported" && symbol.definition == NativeSymbolDefinition::Undefined));
        assert!(parsed.relocations.iter().any(|relocation| {
            relocation.kind == object::elf::R_RISCV_64 && relocation.addend == 8
                && parsed.symbols[relocation.symbol].name == "shared"
        }));
        assert!(parsed.relocations.iter().any(|relocation| relocation.kind == object::elf::R_RISCV_PCREL_HI20));
        let rewritten = write_object(&parsed).unwrap();
        assert_eq!(read_object(&rewritten).unwrap().relocations.len(), parsed.relocations.len());
        assert!(read_object(&bytes[..bytes.len() / 2]).is_err());
    }
}
