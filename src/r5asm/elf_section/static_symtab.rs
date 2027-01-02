use std::collections::{HashMap, HashSet};

use super::super::{
    asm_error::AsmError,
    asm_program::AsmProgram,
    elf_file::ElfFile,
    elf_section::SectionType,
    object_file::{NativeSymbol, NativeSymbolDefinition, NativeSymbolKind},
};

const SHT_NULL: u32 = 0;
const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_NOBITS: u32 = 8;

const SHF_WRITE: u64 = 0x1;
const SHF_ALLOC: u64 = 0x2;
const SHF_EXECINSTR: u64 = 0x4;

const STB_LOCAL: u8 = 0;
const STB_GLOBAL: u8 = 1;
const STB_WEAK: u8 = 2;

const STT_NOTYPE: u8 = 0;
const STT_OBJECT: u8 = 1;
const STT_FUNC: u8 = 2;
const STT_SECTION: u8 = 3;

const SHN_ABS: u16 = 0xFFF1;

const PT_LOAD: u32 = 1;
const PF_R: u32 = 4;
const PF_R_X: u32 = 5;
const PF_R_W: u32 = 6;

#[derive(Clone)]
struct StaticSectionSpec {
    name: &'static str,
    sh_type: u32,
    sh_flags: u64,
    sh_addr: u64,
    sh_offset: u64,
    sh_size: u64,
    sh_link: u32,
    sh_info: u32,
    sh_addralign: u64,
    sh_entsize: u64,
}

#[derive(Clone)]
struct StaticSymSpec {
    name: String,
    bind: u8,
    sym_type: u8,
    shndx: u16,
    value: u64,
    size: u64,
}

/// A defined symbol of a linked object and its final virtual address.
pub(crate) struct LinkedSymbol<'a> {
    pub symbol: &'a NativeSymbol,
    pub address: u64,
}

#[derive(Default)]
struct LoadableShndx {
    text: Option<u16>,
    data: Option<u16>,
    bss: Option<u16>,
    rodata: Option<u16>,
}

impl LoadableShndx {
    fn get(&self, sec_type: &SectionType) -> Option<u16> {
        match sec_type {
            SectionType::Text => self.text,
            SectionType::Data => self.data,
            SectionType::Bss => self.bss,
            SectionType::Readonlydata => self.rodata,
            _ => None,
        }
    }
}

fn push_string(table: &mut Vec<u8>, offsets: &mut HashMap<String, u32>, s: &str) -> u32 {
    if s.is_empty() {
        return 0;
    }
    if let Some(&existing) = offsets.get(s) {
        return existing;
    }
    let off = table.len() as u32;
    table.extend_from_slice(s.as_bytes());
    table.push(0);
    offsets.insert(s.to_string(), off);
    off
}

fn align_up(value: usize, align: usize) -> usize {
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value + (align - rem)
    }
}

/// Section headers for the loadable segments of a static executable.
struct LoadableSections {
    sections: Vec<StaticSectionSpec>,
    shndx_by_type: LoadableShndx,
    section_syms: Vec<(u16, u64)>,
    segments_end: usize,
}

impl LoadableSections {
    fn from_elf(elf_file: &ElfFile, is_elf32: bool) -> Result<Self, AsmError> {
        let program_headers = elf_file.layout_program_headers();
        let segments_end = elf_file
            .serialized_segments_end(&program_headers, is_elf32)
            .map_err(|msg| AsmError::GeneralError((file!(), line!()).into(), msg))?;

        let mut sections: Vec<StaticSectionSpec> = Vec::new();
        sections.push(StaticSectionSpec {
            name: "",
            sh_type: SHT_NULL,
            sh_flags: 0,
            sh_addr: 0,
            sh_offset: 0,
            sh_size: 0,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: 0,
            sh_entsize: 0,
        });

        let mut shndx_by_type = LoadableShndx::default();
        let mut section_syms: Vec<(u16, u64)> = Vec::new();

        for phdr in &program_headers {
            if phdr.get_segment_type() != PT_LOAD {
                continue;
            }
            let flags = phdr.get_segment_flags();
            let vaddr = phdr.get_virtual_address();
            let foff = phdr.get_file_offset();
            let filesz = phdr.get_file_size();
            let memsz = phdr.get_memory_size();

            let spec = if flags == PF_R_X && memsz > 0 {
                let idx = sections.len() as u16;
                shndx_by_type.text.get_or_insert(idx);
                section_syms.push((idx, vaddr));
                Some(StaticSectionSpec {
                    name: ".text",
                    sh_type: SHT_PROGBITS,
                    sh_flags: SHF_ALLOC | SHF_EXECINSTR,
                    sh_addr: vaddr,
                    sh_offset: foff,
                    sh_size: filesz,
                    sh_link: 0,
                    sh_info: 0,
                    sh_addralign: 4,
                    sh_entsize: 0,
                })
            } else if flags == PF_R_W && filesz > 0 {
                let idx = sections.len() as u16;
                shndx_by_type.data.get_or_insert(idx);
                section_syms.push((idx, vaddr));
                Some(StaticSectionSpec {
                    name: ".data",
                    sh_type: SHT_PROGBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: vaddr,
                    sh_offset: foff,
                    sh_size: filesz,
                    sh_link: 0,
                    sh_info: 0,
                    sh_addralign: 64,
                    sh_entsize: 0,
                })
            } else if flags == PF_R_W && filesz == 0 && memsz > 0 {
                let idx = sections.len() as u16;
                shndx_by_type.bss.get_or_insert(idx);
                section_syms.push((idx, vaddr));
                Some(StaticSectionSpec {
                    name: ".bss",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: vaddr,
                    sh_offset: foff,
                    sh_size: memsz,
                    sh_link: 0,
                    sh_info: 0,
                    sh_addralign: 8,
                    sh_entsize: 0,
                })
            } else if flags == PF_R && memsz > 0 {
                let idx = sections.len() as u16;
                shndx_by_type.rodata.get_or_insert(idx);
                section_syms.push((idx, vaddr));
                Some(StaticSectionSpec {
                    name: ".rodata",
                    sh_type: SHT_PROGBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: vaddr,
                    sh_offset: foff,
                    sh_size: filesz,
                    sh_link: 0,
                    sh_info: 0,
                    sh_addralign: 8,
                    sh_entsize: 0,
                })
            } else {
                None
            };

            if let Some(s) = spec {
                sections.push(s);
            }

            // Zero-fill appended to a writable segment is its own `.bss`.
            if flags == PF_R_W && filesz > 0 && memsz > filesz {
                let idx = sections.len() as u16;
                shndx_by_type.bss.get_or_insert(idx);
                section_syms.push((idx, vaddr + filesz));
                sections.push(StaticSectionSpec {
                    name: ".bss",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: vaddr + filesz,
                    sh_offset: foff + filesz,
                    sh_size: memsz - filesz,
                    sh_link: 0,
                    sh_info: 0,
                    sh_addralign: 8,
                    sh_entsize: 0,
                });
            }
        }

        Ok(Self { sections, shndx_by_type, section_syms, segments_end })
    }

    /// The allocated section holding `address` (or ending there), else `SHN_ABS`.
    fn section_containing(&self, address: u64) -> u16 {
        let allocated = || self.sections.iter().enumerate().filter(|(_, s)| s.sh_flags & SHF_ALLOC != 0);
        allocated()
            .find(|(_, s)| address >= s.sh_addr && address - s.sh_addr < s.sh_size)
            .or_else(|| allocated().find(|(_, s)| s.sh_addr + s.sh_size == address))
            .map_or(SHN_ABS, |(index, _)| index as u16)
    }

    /// `STN_UNDEF` followed by one `STT_SECTION` symbol per loadable section.
    fn local_symbols(&self) -> Vec<StaticSymSpec> {
        let mut symbols = vec![StaticSymSpec {
            name: String::new(),
            bind: STB_LOCAL,
            sym_type: STT_NOTYPE,
            shndx: 0,
            value: 0,
            size: 0,
        }];
        symbols.extend(self.section_syms.iter().map(|&(shndx, value)| StaticSymSpec {
            name: String::new(),
            bind: STB_LOCAL,
            sym_type: STT_SECTION,
            shndx,
            value,
            size: 0,
        }));
        symbols
    }
}

/// Build and attach static ELF section headers (`.text`, `.data`, optional `.bss`/`.rodata`,
/// `.shstrtab`, `.strtab`, `.symtab`) and symbol table entries onto `elf_file` for ELF64 or ELF32.
pub(crate) fn attach_static_symtab(
    elf_file: &mut ElfFile,
    program: &AsmProgram,
    is_elf32: bool,
) -> Result<(), AsmError> {
    let tables = LoadableSections::from_elf(elf_file, is_elf32)?;

    // Count normal labels across all sections so only unambiguous local labels are emitted.
    let mut label_counts: HashMap<String, usize> = HashMap::new();
    for section in program.get_sections() {
        for entry in section.get_label_offset_table().entries() {
            if entry.get_label().is_normal() {
                *label_counts
                    .entry(entry.get_label().name().to_string())
                    .or_insert(0) += 1;
            }
        }
    }

    let mut local_syms = tables.local_symbols();
    let mut global_syms: Vec<StaticSymSpec> = Vec::new();
    let mut seen_globals: HashSet<String> = HashSet::new();

    for section in program.get_sections() {
        let sec_type = section.get_section_type();
        let shndx = tables.shndx_by_type.get(&sec_type).unwrap_or(SHN_ABS);

        for entry in section.get_label_offset_table().entries() {
            if !entry.get_label().is_normal() {
                continue;
            }
            let name = entry.get_label().name().to_string();
            let is_htif = name == "tohost" || name == "fromhost";
            let is_entry = (name == "_start" || name == "main")
                && sec_type == SectionType::Text
                && label_counts.get(&name) == Some(&1);
            let is_global = is_htif || entry.is_global() || is_entry;

            if is_global {
                if !seen_globals.insert(name.clone()) {
                    continue;
                }
                let sym_type = if is_htif {
                    STT_OBJECT
                } else if sec_type == SectionType::Text || entry.is_function() {
                    STT_FUNC
                } else {
                    STT_OBJECT
                };
                let raw_size = entry.get_symbol_size() as u64;
                let size = if is_htif && raw_size == 0 { 8 } else { raw_size };
                global_syms.push(StaticSymSpec {
                    name,
                    bind: STB_GLOBAL,
                    sym_type,
                    shndx,
                    value: entry.get_offset() as u64,
                    size,
                });
            }
        }
    }

    for section in program.get_sections() {
        let sec_type = section.get_section_type();
        let shndx = tables.shndx_by_type.get(&sec_type).unwrap_or(SHN_ABS);

        for entry in section.get_label_offset_table().entries() {
            if !entry.get_label().is_normal() {
                continue;
            }
            let name = entry.get_label().name().to_string();
            if seen_globals.contains(&name) || label_counts.get(&name) != Some(&1) {
                continue;
            }
            let sym_type = if sec_type == SectionType::Text {
                if entry.is_function() {
                    STT_FUNC
                } else {
                    STT_NOTYPE
                }
            } else {
                STT_OBJECT
            };
            local_syms.push(StaticSymSpec {
                name,
                bind: STB_LOCAL,
                sym_type,
                shndx,
                value: entry.get_offset() as u64,
                size: entry.get_symbol_size() as u64,
            });
        }
    }

    write_static_sections(elf_file, tables, local_syms, global_syms, is_elf32)
}

/// Attach static section headers and `.symtab` entries for an executable
/// linked from relocatable objects.
pub(crate) fn attach_linked_symtab(
    elf_file: &mut ElfFile,
    symbols: &[LinkedSymbol<'_>],
    is_elf32: bool,
) -> Result<(), AsmError> {
    let tables = LoadableSections::from_elf(elf_file, is_elf32)?;
    let mut local_syms = tables.local_symbols();
    let mut global_syms: Vec<StaticSymSpec> = Vec::new();
    for linked in symbols {
        let symbol = linked.symbol;
        let shndx = match symbol.definition {
            NativeSymbolDefinition::Undefined => continue,
            NativeSymbolDefinition::Absolute(_) => SHN_ABS,
            NativeSymbolDefinition::Section(..) => tables.section_containing(linked.address),
        };
        let (bind, into) = if symbol.local {
            (STB_LOCAL, &mut local_syms)
        } else if symbol.weak {
            (STB_WEAK, &mut global_syms)
        } else {
            (STB_GLOBAL, &mut global_syms)
        };
        into.push(StaticSymSpec {
            name: symbol.name.clone(),
            bind,
            sym_type: match symbol.kind {
                // Objects type every text label as a function; only sized locals are functions.
                NativeSymbolKind::Function if symbol.local && symbol.size == 0 => STT_NOTYPE,
                NativeSymbolKind::Function => STT_FUNC,
                NativeSymbolKind::Data => STT_OBJECT,
                NativeSymbolKind::Other => STT_NOTYPE,
            },
            shndx,
            value: linked.address,
            size: symbol.size,
        });
    }
    // HashMap-driven callers have no stable order, so sort for reproducible bytes.
    global_syms.sort_by(|left, right| left.name.cmp(&right.name));

    write_static_sections(elf_file, tables, local_syms, global_syms, is_elf32)
}

fn write_static_sections(
    elf_file: &mut ElfFile,
    tables: LoadableSections,
    local_syms: Vec<StaticSymSpec>,
    global_syms: Vec<StaticSymSpec>,
    is_elf32: bool,
) -> Result<(), AsmError> {
    let LoadableSections { mut sections, segments_end, .. } = tables;
    let first_global_idx = local_syms.len() as u32;
    let mut all_syms = local_syms;
    all_syms.extend(global_syms);

    // Build .strtab and serialize symbol entries
    let mut strtab: Vec<u8> = vec![0];
    let mut strtab_offsets: HashMap<String, u32> = HashMap::new();
    let mut symtab_bytes: Vec<u8> = Vec::with_capacity(all_syms.len() * if is_elf32 { 16 } else { 24 });

    for sym in &all_syms {
        let st_name = push_string(&mut strtab, &mut strtab_offsets, &sym.name);
        let st_info = (sym.bind << 4) | (sym.sym_type & 0x0f);
        if is_elf32 {
            let val32 = u32::try_from(sym.value).map_err(|_| {
                AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("ELF32 symbol '{}' value exceeds 32 bits: {:#x}", sym.name, sym.value),
                )
            })?;
            let sz32 = u32::try_from(sym.size).map_err(|_| {
                AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("ELF32 symbol '{}' size exceeds 32 bits: {:#x}", sym.name, sym.size),
                )
            })?;
            symtab_bytes.extend_from_slice(&st_name.to_le_bytes());
            symtab_bytes.extend_from_slice(&val32.to_le_bytes());
            symtab_bytes.extend_from_slice(&sz32.to_le_bytes());
            symtab_bytes.push(st_info);
            symtab_bytes.push(0);
            symtab_bytes.extend_from_slice(&sym.shndx.to_le_bytes());
        } else {
            symtab_bytes.extend_from_slice(&st_name.to_le_bytes());
            symtab_bytes.push(st_info);
            symtab_bytes.push(0);
            symtab_bytes.extend_from_slice(&sym.shndx.to_le_bytes());
            symtab_bytes.extend_from_slice(&sym.value.to_le_bytes());
            symtab_bytes.extend_from_slice(&sym.size.to_le_bytes());
        }
    }

    let shstrtab_idx = sections.len() as u16;
    let strtab_idx = shstrtab_idx + 1;

    sections.push(StaticSectionSpec {
        name: ".shstrtab",
        sh_type: SHT_STRTAB,
        sh_flags: 0,
        sh_addr: 0,
        sh_offset: 0,
        sh_size: 0,
        sh_link: 0,
        sh_info: 0,
        sh_addralign: 1,
        sh_entsize: 0,
    });
    sections.push(StaticSectionSpec {
        name: ".strtab",
        sh_type: SHT_STRTAB,
        sh_flags: 0,
        sh_addr: 0,
        sh_offset: 0,
        sh_size: strtab.len() as u64,
        sh_link: 0,
        sh_info: 0,
        sh_addralign: 1,
        sh_entsize: 0,
    });
    sections.push(StaticSectionSpec {
        name: ".symtab",
        sh_type: SHT_SYMTAB,
        sh_flags: 0,
        sh_addr: 0,
        sh_offset: 0,
        sh_size: symtab_bytes.len() as u64,
        sh_link: strtab_idx as u32,
        sh_info: first_global_idx,
        sh_addralign: if is_elf32 { 4 } else { 8 },
        sh_entsize: if is_elf32 { 16 } else { 24 },
    });

    // Build .shstrtab
    let mut shstrtab: Vec<u8> = vec![0];
    let mut shstr_offsets: HashMap<String, u32> = HashMap::new();
    let mut section_name_offsets: Vec<u32> = Vec::with_capacity(sections.len());
    for sec in &sections {
        section_name_offsets.push(push_string(&mut shstrtab, &mut shstr_offsets, sec.name));
    }

    // Pack disk-only blob (.shstrtab, .strtab, .symtab) with proper alignment
    let table_align = if is_elf32 { 4usize } else { 8usize };
    let mut section_blob: Vec<u8> = Vec::new();
    let mut cursor = segments_end;

    let pad_to = |blob: &mut Vec<u8>, cur: &mut usize, align: usize| {
        let target = align_up(*cur, align);
        if target > *cur {
            blob.resize(blob.len() + (target - *cur), 0);
            *cur = target;
        }
    };

    pad_to(&mut section_blob, &mut cursor, table_align);
    let off_shstr = cursor as u64;
    section_blob.extend_from_slice(&shstrtab);
    cursor += shstrtab.len();

    let off_str = cursor as u64;
    section_blob.extend_from_slice(&strtab);
    cursor += strtab.len();

    pad_to(&mut section_blob, &mut cursor, table_align);
    let off_sym = cursor as u64;
    section_blob.extend_from_slice(&symtab_bytes);
    cursor += symtab_bytes.len();

    pad_to(&mut section_blob, &mut cursor, table_align);
    let shoff = cursor as u64;

    sections[shstrtab_idx as usize].sh_offset = off_shstr;
    sections[shstrtab_idx as usize].sh_size = shstrtab.len() as u64;
    sections[strtab_idx as usize].sh_offset = off_str;
    let symtab_idx = (strtab_idx + 1) as usize;
    sections[symtab_idx].sh_offset = off_sym;

    // Serialize section header table
    let mut shdr_bytes: Vec<u8> = Vec::with_capacity(sections.len() * if is_elf32 { 40 } else { 64 });
    for (sec, &name_off) in sections.iter().zip(&section_name_offsets) {
        if is_elf32 {
            let narrow = |v: u64, field: &str| -> Result<u32, AsmError> {
                u32::try_from(v).map_err(|_| {
                    AsmError::GeneralError(
                        (file!(), line!()).into(),
                        format!("ELF32 section '{}' {} exceeds 32 bits: {:#x}", sec.name, field, v),
                    )
                })
            };
            shdr_bytes.extend_from_slice(&name_off.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_type.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_flags, "sh_flags")?.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_addr, "sh_addr")?.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_offset, "sh_offset")?.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_size, "sh_size")?.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_link.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_info.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_addralign, "sh_addralign")?.to_le_bytes());
            shdr_bytes.extend_from_slice(&narrow(sec.sh_entsize, "sh_entsize")?.to_le_bytes());
        } else {
            shdr_bytes.extend_from_slice(&name_off.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_type.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_flags.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_addr.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_offset.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_size.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_link.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_info.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_addralign.to_le_bytes());
            shdr_bytes.extend_from_slice(&sec.sh_entsize.to_le_bytes());
        }
    }

    let shnum = u16::try_from(sections.len()).map_err(|_| {
        AsmError::GeneralError((file!(), line!()).into(), "Too many static ELF sections".to_string())
    })?;
    let shentsize: u16 = if is_elf32 { 40 } else { 64 };
    elf_file.set_static_sections(section_blob, shdr_bytes, shoff, shentsize, shnum, shstrtab_idx);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r5asm::{
        asm_solution::ASMSolution,
        assembler::parse_asm,
        code_gen_config::CodeGenConfiguration,
    };
    use std::collections::HashMap;

    #[derive(Debug, Clone)]
    struct ParsedSym {
        value: u64,
        size: u64,
        info: u8,
        shndx: u16,
    }

    fn build_with_htif(src: &str, target: u8, enable_htif: bool) -> Result<Vec<u8>, AsmError> {
        let mut cfg = CodeGenConfiguration::default();
        cfg.set_build_target(target);
        cfg.get_linker_config_mut().set_xlen(target * 8);
        cfg.get_linker_config_mut().set_enable_htif(enable_htif);
        let mut prog = parse_asm(src, &mut cfg)?;
        prog.second_round(&mut cfg)?;
        prog.third_round()?;
        prog.generate_binary(&mut cfg)
    }

    fn read_cstr(buf: &[u8], off: usize) -> String {
        let end = buf[off..].iter().position(|&b| b == 0).unwrap() + off;
        std::str::from_utf8(&buf[off..end]).unwrap().to_string()
    }

    fn parse_symtab_and_loaded_bytes(elf: &[u8], is_elf32: bool) -> (HashMap<String, ParsedSym>, u16) {
        let e_type = u16::from_le_bytes(elf[16..18].try_into().unwrap());
        let (shoff, shentsize, shnum, shstrndx) = if is_elf32 {
            (
                u32::from_le_bytes(elf[32..36].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[46..48].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[48..50].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[50..52].try_into().unwrap()) as usize,
            )
        } else {
            (
                u64::from_le_bytes(elf[40..48].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[58..60].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[60..62].try_into().unwrap()) as usize,
                u16::from_le_bytes(elf[62..64].try_into().unwrap()) as usize,
            )
        };
        assert!(shnum >= 6);
        assert_eq!(shentsize, if is_elf32 { 40 } else { 64 });

        let shdr = |idx: usize| -> (u32, u32, u64, u64, u64, u64, u32, u32, u64) {
            let base = shoff + idx * shentsize;
            if is_elf32 {
                (
                    u32::from_le_bytes(elf[base..base + 4].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 4..base + 8].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 8..base + 12].try_into().unwrap()) as u64,
                    u32::from_le_bytes(elf[base + 12..base + 16].try_into().unwrap()) as u64,
                    u32::from_le_bytes(elf[base + 16..base + 20].try_into().unwrap()) as u64,
                    u32::from_le_bytes(elf[base + 20..base + 24].try_into().unwrap()) as u64,
                    u32::from_le_bytes(elf[base + 24..base + 28].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 28..base + 32].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 36..base + 40].try_into().unwrap()) as u64,
                )
            } else {
                (
                    u32::from_le_bytes(elf[base..base + 4].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 4..base + 8].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 8..base + 16].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 16..base + 24].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 24..base + 32].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 32..base + 40].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 40..base + 44].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 44..base + 48].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 56..base + 64].try_into().unwrap()),
                )
            }
        };

        let (_, shstr_ty, _, _, shstr_off, shstr_sz, _, _, _) = shdr(shstrndx);
        assert_eq!(shstr_ty, SHT_STRTAB);
        let shstr = &elf[shstr_off as usize..(shstr_off + shstr_sz) as usize];

        let mut symtab_sec = None;
        let mut data_sec_idx = None;
        for i in 0..shnum {
            let s = shdr(i);
            let name = read_cstr(shstr, s.0 as usize);
            if name == ".symtab" {
                symtab_sec = Some(s);
            } else if name == ".data" {
                data_sec_idx = Some((i as u16, s));
            }
        }
        let (_, sym_ty, _, _, sym_off, sym_sz, sym_link, sym_info, sym_entsz) =
            symtab_sec.expect("missing .symtab");
        assert_eq!(sym_ty, SHT_SYMTAB);
        let (_, str_ty, _, _, str_off, str_sz, _, _, _) = shdr(sym_link as usize);
        assert_eq!(str_ty, SHT_STRTAB);
        let strtab = &elf[str_off as usize..(str_off + str_sz) as usize];

        let count = (sym_sz / sym_entsz) as usize;
        let mut syms = HashMap::new();
        for idx in 0..count {
            let base = sym_off as usize + idx * (sym_entsz as usize);
            let (st_name, value, size, info, shndx) = if is_elf32 {
                (
                    u32::from_le_bytes(elf[base..base + 4].try_into().unwrap()),
                    u32::from_le_bytes(elf[base + 4..base + 8].try_into().unwrap()) as u64,
                    u32::from_le_bytes(elf[base + 8..base + 12].try_into().unwrap()) as u64,
                    elf[base + 12],
                    u16::from_le_bytes(elf[base + 14..base + 16].try_into().unwrap()),
                )
            } else {
                (
                    u32::from_le_bytes(elf[base..base + 4].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 8..base + 16].try_into().unwrap()),
                    u64::from_le_bytes(elf[base + 16..base + 24].try_into().unwrap()),
                    elf[base + 4],
                    u16::from_le_bytes(elf[base + 6..base + 8].try_into().unwrap()),
                )
            };
            // Verify ELF local-before-global partition invariant
            if (idx as u32) < sym_info {
                assert_eq!(info >> 4, STB_LOCAL, "symbol #{idx} before sh_info must be STB_LOCAL");
            } else {
                assert_eq!(info >> 4, STB_GLOBAL, "symbol #{idx} at/after sh_info must be STB_GLOBAL");
            }
            if st_name != 0 {
                let name = read_cstr(strtab, st_name as usize);
                syms.insert(name, ParsedSym { value, size, info, shndx });
            }
        }

        if let Some((data_idx, (_, _, data_flags, data_va, data_off, data_sz, _, _, _))) = data_sec_idx {
            assert_eq!(data_flags, SHF_ALLOC | SHF_WRITE);
            for key in ["tohost", "fromhost"] {
                let sym = syms.get(key).unwrap_or_else(|| panic!("missing symbol {key}"));
                assert_eq!(sym.shndx, data_idx);
                assert_eq!(sym.size, 8);
                assert_eq!(sym.info, (STB_GLOBAL << 4) | STT_OBJECT);
                assert_eq!(sym.value % 64, 0, "{key} VA {:#x} must be 64-byte aligned", sym.value);
                assert!(sym.value >= data_va && sym.value + 8 <= data_va + data_sz);
                let byte_off = (data_off + (sym.value - data_va)) as usize;
                assert_eq!(&elf[byte_off..byte_off + 8], &[0u8; 8], "{key} must be zero-initialized");
            }
        } else {
            panic!("expected .data section header");
        }

        (syms, e_type)
    }

    #[test]
    fn htif_synthesizes_aligned_data_and_static_symtab_for_rv64_and_rv32() {
        // Includes `.globl _start` and `la` references without any `.data` section in source.
        let src_rv64 = "\
.text
.globl _start
_start:
    addi a0, zero, 42
    slli t1, a0, 1
    ori t1, t1, 1
    la t0, tohost
    fence rw, w
    sd t1, 0(t0)
    la t2, fromhost
spin:
    j spin
";
        let elf64 = build_with_htif(src_rv64, 8, true).unwrap();
        let (syms64, etype64) = parse_symtab_and_loaded_bytes(&elf64, false);
        assert_eq!(etype64, 2, ".globl _start must remain static ET_EXEC under enable_htif");
        assert_eq!(syms64["fromhost"].value - syms64["tohost"].value, 64);
        assert_eq!(syms64["_start"].value, 0x8100_1000);

        // Verify `la t0, tohost` (auipc + addi at _start + 12 and _start + 16) resolves to exact `tohost` VA
        let text_off = 0x1000usize;
        let auipc_pc = 0x8100_1000u64 + 12;
        let auipc = u32::from_le_bytes(elf64[text_off + 12..text_off + 16].try_into().unwrap());
        let addi = u32::from_le_bytes(elf64[text_off + 16..text_off + 20].try_into().unwrap());
        let hi20 = ((auipc & 0xffff_f000) as i32) as i64;
        let lo12 = ((addi as i32) >> 20) as i64;
        let resolved_tohost = (auipc_pc as i64 + hi20 + lo12) as u64;
        assert_eq!(resolved_tohost, syms64["tohost"].value);

        let src_rv32 = "\
.text
.globl _start
_start:
    addi a0, zero, 42
    slli t1, a0, 1
    ori t1, t1, 1
    la t0, tohost
    sw zero, 4(t0)
    fence rw, w
    sw t1, 0(t0)
spin:
    j spin
.data
prefix_byte:
    .byte 0x5a
";
        let elf32 = build_with_htif(src_rv32, 4, true).unwrap();
        let (syms32, etype32) = parse_symtab_and_loaded_bytes(&elf32, true);
        assert_eq!(etype32, 2);
        assert_eq!(syms32["prefix_byte"].value, 0x8100_2000);
        assert_eq!(syms32["tohost"].value, 0x8100_2040);
        assert_eq!(syms32["fromhost"].value, 0x8100_2080);
    }

    #[test]
    fn htif_preserves_existing_data_symbols_and_rejects_invalid_configs() {
        let partial_src = "\
.text
_start:
    la t0, tohost
    la t1, fromhost
    ebreak
.data
    .align 6
tohost:
    .dword 0
";
        let elf = build_with_htif(partial_src, 8, true).unwrap();
        let (syms, _) = parse_symtab_and_loaded_bytes(&elf, false);
        assert_eq!(syms["tohost"].value, 0x8100_2000);
        assert_eq!(syms["fromhost"].value, 0x8100_2040);

        // Wrong-section definitions must fail
        for bad_src in [
            ".text\ntoHost_ok:\n_start:\ntohost:\necall\n",
            ".text\n_start:\necall\n.rodata\nfromhost:\n.dword 0\n",
            ".text\n_start:\necall\n.bss\ntohost:\n.zero 8\n",
            ".text\n_start:\necall\n.data\n.extern printf\n",
        ] {
            assert!(
                build_with_htif(bad_src, 8, true).is_err(),
                "expected error for invalid HTIF source:\n{bad_src}"
            );
        }

        // Shared library + HTIF must fail
        let mut lib_cfg = CodeGenConfiguration::default();
        lib_cfg.get_linker_config_mut().set_is_build_lib(true);
        lib_cfg.get_linker_config_mut().set_enable_htif(true);
        let mut prog = parse_asm(".text\n_start:\necall\n", &mut lib_cfg).unwrap();
        assert!(prog.second_round(&mut lib_cfg).is_err());

        // needed_libs + HTIF must fail
        let mut dyn_cfg = CodeGenConfiguration::default();
        dyn_cfg.get_linker_config_mut().add_needed_lib("lib0.so");
        dyn_cfg.get_linker_config_mut().set_enable_htif(true);
        let mut prog2 = parse_asm(".text\n_start:\necall\n", &mut dyn_cfg).unwrap();
        assert!(prog2.second_round(&mut dyn_cfg).is_err());
    }

    #[test]
    fn htif_exit_macros_need_htif_and_write_the_upper_word_last() {
        let src = ".text\n_start:\n    htif_exit a0\n    htif_exit 0\n";
        // sw t1, 0(t0); sw x0, 4(t0); jal x0, 0. HTIF devices act on the upper-word store.
        let tail = [0x0062_a023u32, 0x0002_a223, 0x0000_006f];
        for target in [4, 8] {
            let elf = build_with_htif(src, target, true).unwrap();
            let words: Vec<u32> = elf[0x1000..0x1000 + 17 * 4]
                .chunks_exact(4)
                .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                .collect();
            assert_eq!(words[5..8], tail, "register form, target {target}");
            assert_eq!(words[14..17], tail, "immediate form, target {target}");
            let error = format!("{:?}", build_with_htif(src, target, false).unwrap_err());
            assert!(error.contains("`tohost` is not defined") && error.contains("enable_htif"), "{error}");
        }
    }

    #[test]
    fn static_executables_carry_symbols_unless_stripped() {
        use object::{Object, ObjectSymbol};
        let src = ".text\n_start:\n    li a7, 93\n    ecall\n";
        for target in [4u8, 8] {
            let elf = build_with_htif(src, target, false).unwrap();
            let file = object::File::parse(elf.as_slice()).unwrap();
            let start = file.symbols().find(|symbol| symbol.name() == Ok("_start")).unwrap();
            assert!(start.is_global(), "target {target}");
            assert_eq!(start.address(), file.entry(), "target {target}");

            let mut cfg = CodeGenConfiguration::default();
            cfg.set_build_target(target);
            cfg.get_linker_config_mut().set_xlen(target * 8);
            cfg.get_linker_config_mut().set_strip_symbols(true);
            let mut program = parse_asm(src, &mut cfg).unwrap();
            program.second_round(&mut cfg).unwrap();
            program.third_round().unwrap();
            let stripped = program.generate_binary(&mut cfg).unwrap();
            let shnum = if target == 4 { &stripped[48..50] } else { &stripped[60..62] };
            assert_eq!(shnum, [0, 0], "target {target}");
        }
    }

    #[test]
    fn rvsln_parses_enable_htif_and_htif_alias() {
        let dir = std::env::temp_dir().join(format!("r5asm_htif_ini_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let main_path = dir.join("main.s");
        let ini1 = dir.join("proj1.rvsln");
        let ini2 = dir.join("proj2.rvsln");
        std::fs::write(&main_path, ".text\n_start:\necall\n").unwrap();
        std::fs::write(
            &ini1,
            "[asm]\nmain = main.s\n[linker]\nenable_htif = true\nvirtual_address_start = 0x80000000\n",
        )
        .unwrap();
        std::fs::write(&ini2, "[asm]\nmain = main.s\n[linker]\nhtif = true\n[codegen]\nbuild_target = 4\n")
            .unwrap();

        let (_, cfg1) = ASMSolution::form_init_file(ini1.to_str().unwrap()).unwrap();
        assert!(cfg1.get_linker_config().get_enable_htif());
        assert_eq!(cfg1.get_linker_config().get_virutual_address_start(), 0x8000_0000);

        let (_, cfg2) = ASMSolution::form_init_file(ini2.to_str().unwrap()).unwrap();
        assert!(cfg2.get_linker_config().get_enable_htif());
        assert_eq!(*cfg2.get_build_target(), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

