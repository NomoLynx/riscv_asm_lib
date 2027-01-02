use std::collections::{BTreeMap, HashMap, HashSet};

use object::{Object, ObjectSection, ObjectSymbol};

use super::elf_file::ElfFile;
use super::elf_section::program_header::ProgramHeader;
use super::object_file::{
    NativeObject, NativeRelocation, NativeSymbol, NativeSymbolDefinition, NativeSymbolKind,
};
use super::object_linker::{align, c_entry_stub, code_definition, defined_globals, grow_zeroed, object_label,
    patch_relocation, relax_calls, relax_got_load, relocation_width, ObjectLayout, C_ENTRY_CALL_OFFSET};
use super::section_edit::apply_alignment;

const INTERPRETER: &[u8] = b"/lib/ld-linux-riscv64-lp64d.so.1\0";

pub struct SharedLibrary {
    pub soname: String,
    pub exports: HashSet<String>,
}

pub fn read_shared_library(bytes: &[u8], fallback_name: &str) -> Result<SharedLibrary, String> {
    let file = object::File::parse(bytes).map_err(|error| format!("Shared library: {error}"))?;
    if file.format() != object::BinaryFormat::Elf || file.architecture() != object::Architecture::Riscv64
        || file.endianness() != object::Endianness::Little || file.kind() != object::ObjectKind::Dynamic
    {
        return Err("Shared library: expected a little-endian RV64 ELF ET_DYN library".to_string());
    }
    if !matches!(file.flags(), object::FileFlags::Elf { e_flags, .. } if e_flags.0 & 6 == 4) {
        return Err("Shared library: the RV64 LP64D ABI is required".to_string());
    }
    let mut soname = fallback_name.to_string();
    if let (Some(dynamic), Some(strings)) = (file.section_by_name(".dynamic"), file.section_by_name(".dynstr")) {
        let dynamic = dynamic.data().map_err(|error| format!("Shared library dynamic section: {error}"))?;
        let strings = strings.data().map_err(|error| format!("Shared library string table: {error}"))?;
        for entry in dynamic.chunks_exact(16) {
            let tag = u64::from_le_bytes(entry[..8].try_into().map_err(|_| "Invalid dynamic tag")?);
            if tag == 14 {
                let offset = usize::try_from(u64::from_le_bytes(entry[8..].try_into().map_err(|_| "Invalid SONAME offset")?))
                    .map_err(|_| "Shared library: SONAME exceeds host range")?;
                let value = strings.get(offset..).ok_or("Shared library: SONAME is outside its string table")?;
                let end = value.iter().position(|byte| *byte == 0).ok_or("Shared library: unterminated SONAME")?;
                soname = std::str::from_utf8(&value[..end]).map_err(|_| "Shared library: SONAME is not UTF-8")?.to_string();
            }
        }
    }
    if soname.is_empty() || soname.as_bytes().contains(&0) || soname.contains(['/', '\\']) {
        return Err("Shared library: SONAME must be a nonempty library filename".to_string());
    }
    let exports = file.dynamic_symbols().filter(|symbol| !symbol.is_undefined()
        && symbol.scope() == object::SymbolScope::Dynamic)
        .map(|symbol| symbol.name().map(str::to_string).map_err(|error| format!("Shared library symbol: {error}")))
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(SharedLibrary { soname, exports })
}

fn append_aligned(group: &mut Vec<u8>, bytes: &[u8], alignment: u64) -> Result<u64, String> {
    let offset = align(group.len() as u64, alignment)?;
    grow_zeroed(group, offset)?;
    group.extend_from_slice(bytes);
    Ok(offset)
}

fn reserve(group: &mut Vec<u8>, size: u64, alignment: u64) -> Result<u64, String> {
    let offset = align(group.len() as u64, alignment)?;
    grow_zeroed(group, offset.checked_add(size).ok_or("Dynamic link: metadata size overflow")?)?;
    Ok(offset)
}

fn put(group: &mut [u8], offset: u64, bytes: &[u8]) -> Result<(), String> {
    let offset = usize::try_from(offset).map_err(|_| "Dynamic link: metadata offset exceeds host range")?;
    let end = offset.checked_add(bytes.len()).ok_or("Dynamic link: metadata offset overflow")?;
    group.get_mut(offset..end).ok_or("Dynamic link: metadata exceeds its reserved region")?
        .copy_from_slice(bytes);
    Ok(())
}

fn dynamic_relocation(output: &mut Vec<u8>, address: u64, symbol: u32, kind: object::elf::RelocationType, addend: i64) {
    output.extend_from_slice(&address.to_le_bytes());
    output.extend_from_slice(&((u64::from(symbol) << 32) | u64::from(kind.0)).to_le_bytes());
    output.extend_from_slice(&addend.to_le_bytes());
}

fn symbol_identity(
    objects: &[NativeObject],
    globals: &BTreeMap<String, (usize, usize)>,
    object: usize,
    symbol: usize,
) -> Result<(usize, usize), String> {
    let item = objects.get(object).and_then(|object| object.symbols.get(symbol))
        .ok_or("Dynamic link: invalid relocation symbol")?;
    Ok(if item.local { (object, symbol) } else { globals.get(&item.name).copied().unwrap_or((object, symbol)) })
}

fn location(layout: &ObjectLayout, object: usize, relocation: &NativeRelocation) -> Result<(usize, u64, u64), String> {
    let &(group, section_offset) = layout.locations.get(object).and_then(|sections| sections.get(relocation.section))
        .ok_or("Dynamic link: invalid relocation section")?;
    let offset = section_offset.checked_add(relocation.offset).ok_or("Dynamic link: relocation offset overflow")?;
    let address = layout.bases[group].checked_add(offset).ok_or("Dynamic link: relocation address overflow")?;
    Ok((group, offset, address))
}

fn call_high(layout: &ObjectLayout, object: usize, relocation: &NativeRelocation) -> Result<bool, String> {
    let (group, offset, _) = location(layout, object, relocation)?;
    if group != 0 { return Ok(false); }
    let next = usize::try_from(offset.checked_add(4).ok_or("Dynamic link: call offset overflow")?)
        .map_err(|_| "Dynamic link: call offset exceeds host range")?;
    let Some(bytes) = layout.groups[0].get(next..next + 4) else { return Ok(false); };
    Ok(u32::from_le_bytes(bytes.try_into().map_err(|_| "Dynamic link: truncated call")?) & 0x7f == 0x67)
}

/// Emit a PIC shared library or a dynamic executable with eager, standard ELF relocations.
pub fn link_dynamic(
    objects: &[NativeObject],
    libraries: &[SharedLibrary],
    soname: Option<&str>,
) -> Result<Vec<u8>, String> {
    if objects.is_empty() { return Err("Dynamic link: no input objects".to_string()); }
    let shared = soname.is_some();
    if soname.is_some_and(|name| name.is_empty() || name.contains(['/', '\\', '\0'])) {
        return Err("Dynamic link: SONAME must be a nonempty library filename".to_string());
    }
    let globals = defined_globals(objects)?;
    // Hidden definitions bind inside this module: they are never exported, imported or interposed.
    let hidden: HashSet<&str> = objects.iter().flat_map(|object| &object.symbols)
        .filter(|symbol| symbol.hidden && !symbol.local).map(|symbol| symbol.name.as_str()).collect();
    let direct = |symbol: &NativeSymbol| symbol.local
        || (hidden.contains(symbol.name.as_str()) && globals.contains_key(&symbol.name));
    if !shared && !globals.contains_key("main") {
        return Err("Dynamic link: an executable requires main".to_string());
    }
    if globals.contains_key("_start") {
        return Err("Dynamic link: custom _start is not supported by the C dynamic output mode".to_string());
    }
    let prefix = if shared { Vec::new() } else { c_entry_stub() };
    let text_base = if shared { 0x1000 } else { 0x11000 };
    // Calls to preemptible symbols go through PLT stubs, which follow all of the text.
    let stub_bytes = 12 * objects.iter().flat_map(|object| object.relocations.iter().filter_map(|relocation| {
        object.symbols.get(relocation.symbol).filter(|symbol| !direct(symbol))
            .map(|symbol| (symbol.name.as_str(), relocation.addend))
    })).collect::<HashSet<_>>().len() as u64;
    let relaxed = relax_calls(objects,
        |objects| ObjectLayout::new(objects, &prefix, text_base),
        |layout, objects, object, relocation| {
            let symbol = objects[object].symbols.get(relocation.symbol).ok_or("Dynamic link: invalid symbol index")?;
            if !direct(symbol) {
                return Ok(layout.bases[0].checked_add(layout.groups[0].len() as u64 + stub_bytes));
            }
            match code_definition(objects, &globals, object, relocation.symbol) {
                Some((object, symbol)) => Ok(layout.local_address(objects, object, symbol)?.checked_add_signed(relocation.addend)),
                None => Ok(None),
            }
        })?;
    let aligned = apply_alignment(&relaxed)?;
    let objects: &[NativeObject] = &aligned;
    let mut layout = ObjectLayout::new(objects, &prefix, text_base)?;
    let mut dynamic_names: BTreeMap<String, (NativeSymbolKind, bool)> = globals.iter()
        .filter(|(name, _)| !hidden.contains(name.as_str()))
        .map(|(name, &(object, symbol))| {
            let symbol = &objects[object].symbols[symbol];
            (name.clone(), (symbol.kind, symbol.weak))
        }).collect();
    let mut got_names = BTreeMap::new();
    let mut plt_names = BTreeMap::new();
    let mut address_relocations = 0u64;
    for (object_index, object) in objects.iter().enumerate() {
        for relocation in &object.relocations {
            let width = relocation_width(relocation.kind)
                .map_err(|error| format!("{error} in {}", object_label(objects, object_index)))?;
            let section = object.sections.get(relocation.section).ok_or("Dynamic link: invalid input section")?;
            if relocation.offset.checked_add(width as u64).is_none_or(|end| end > section.size) {
                return Err("Dynamic link: relocation extends beyond its input section".to_string());
            }
            let symbol = object.symbols.get(relocation.symbol).ok_or("Dynamic link: invalid symbol index")?;
            if !direct(symbol) {
                // Only a definition in this module can satisfy a hidden reference.
                if !symbol.weak && hidden.contains(symbol.name.as_str()) {
                    return Err(format!("Dynamic link: unresolved hidden symbol '{}'", symbol.name));
                }
                if symbol.definition == NativeSymbolDefinition::Undefined && !globals.contains_key(&symbol.name)
                    && !shared && !symbol.weak && !libraries.iter().any(|library| library.exports.contains(&symbol.name))
                {
                    return Err(format!("Dynamic link: unresolved symbol '{}'", symbol.name));
                }
                dynamic_names.entry(symbol.name.clone()).or_insert((symbol.kind, symbol.weak));
            }
            match relocation.kind {
                object::elf::R_RISCV_64 => {
                    let (definition_object, definition) = symbol_identity(objects, &globals, object_index, relocation.symbol)?;
                    let absolute = direct(symbol) && matches!(objects[definition_object].symbols[definition].definition,
                        NativeSymbolDefinition::Absolute(_));
                    if !absolute && (shared || (!symbol.local && !globals.contains_key(&symbol.name))) {
                        if section.kind == super::object_file::NativeSectionKind::Text
                            || section.kind == super::object_file::NativeSectionKind::ReadOnly
                        {
                            return Err("Dynamic link: runtime address relocations must be in writable data".to_string());
                        }
                        address_relocations = address_relocations.checked_add(1).ok_or("Dynamic link: too many relocations")?;
                    }
                }
                object::elf::R_RISCV_HI20 | object::elf::R_RISCV_LO12_I | object::elf::R_RISCV_LO12_S
                | object::elf::R_RISCV_32 if shared =>
                    return Err("Dynamic link: shared libraries require PIC addresses; absolute instruction/32-bit address relocations are unsupported".to_string()),
                object::elf::R_RISCV_PCREL_HI20 if !direct(symbol) => {
                    got_names.entry((symbol.name.clone(), relocation.addend)).or_insert(0u64);
                    if call_high(&layout, object_index, relocation)? {
                        plt_names.entry((symbol.name.clone(), relocation.addend)).or_insert(0u64);
                    }
                }
                object::elf::R_RISCV_GOT_HI20 => {
                    if relocation.addend != 0 {
                        return Err("Dynamic link: GOT relocations cannot carry an addend".to_string());
                    }
                    if !direct(symbol) {
                        got_names.entry((symbol.name.clone(), 0)).or_insert(0u64);
                    }
                }
                object::elf::R_RISCV_CALL | object::elf::R_RISCV_CALL_PLT | object::elf::R_RISCV_JAL if !direct(symbol) => {
                    got_names.entry((symbol.name.clone(), relocation.addend)).or_insert(0u64);
                    plt_names.entry((symbol.name.clone(), relocation.addend)).or_insert(0u64);
                }
                _ => {}
            }
        }
    }
    for offset in plt_names.values_mut() {
        *offset = layout.groups[0].len() as u64;
        for word in [0x00000e17u32, 0x000e3e03, 0x000e0067] {
            layout.groups[0].extend_from_slice(&word.to_le_bytes());
        }
    }
    for offset in got_names.values_mut() {
        *offset = reserve(&mut layout.groups[2], 8, 8)?;
    }
    let mut strings = vec![0u8];
    let mut string_offset = |value: &str| -> Result<u32, String> {
        if value.as_bytes().contains(&0) { return Err("Dynamic link: symbol contains a NUL byte".to_string()); }
        let offset = u32::try_from(strings.len()).map_err(|_| "Dynamic link: string table exceeds 32 bits")?;
        strings.extend_from_slice(value.as_bytes());
        strings.push(0);
        Ok(offset)
    };
    let mut dynamic_symbols = BTreeMap::new();
    for (index, name) in dynamic_names.keys().enumerate() {
        dynamic_symbols.insert(name.clone(), (
            u32::try_from(index + 1).map_err(|_| "Dynamic link: too many symbols")?,
            string_offset(name)?,
        ));
    }
    let mut needed = Vec::new();
    let mut seen_libraries = HashSet::new();
    for library in libraries {
        if seen_libraries.insert(&library.soname) { needed.push(string_offset(&library.soname)?); }
    }
    let soname_offset = soname.map(&mut string_offset).transpose()?;
    let string_table = append_aligned(&mut layout.groups[1], &strings, 1)?;
    let symbol_count = u64::try_from(dynamic_names.len()).map_err(|_| "Dynamic link: symbol count overflow")? + 1;
    let symbol_table = reserve(&mut layout.groups[1], symbol_count.checked_mul(24).ok_or("Dynamic link: symbol table overflow")?, 8)?;
    let mut hash = Vec::new();
    for word in [1u32, u32::try_from(symbol_count).map_err(|_| "Dynamic link: hash symbol count overflow")?,
        if symbol_count > 1 { 1 } else { 0 }]
    {
        hash.extend_from_slice(&word.to_le_bytes());
    }
    for index in 0..symbol_count {
        let next = if index > 0 && index + 1 < symbol_count { index + 1 } else { 0 };
        hash.extend_from_slice(&u32::try_from(next).map_err(|_| "Dynamic link: hash chain overflow")?.to_le_bytes());
    }
    let hash_table = append_aligned(&mut layout.groups[1], &hash, 4)?;
    let relocation_count = address_relocations.checked_add(got_names.len() as u64).ok_or("Dynamic link: relocation count overflow")?;
    let relocation_table = reserve(&mut layout.groups[1], relocation_count.checked_mul(24).ok_or("Dynamic link: relocation table overflow")?, 8)?;
    let interpreter = if shared { None } else {
        Some(append_aligned(&mut layout.groups[1], INTERPRETER, 1)?)
    };
    let dynamic_size = (needed.len() as u64 + 10).checked_mul(16).ok_or("Dynamic link: dynamic table overflow")?;
    let dynamic_table = reserve(&mut layout.groups[2], dynamic_size, 8)?;
    layout.place(text_base)?;
    let mut symbol_bytes = vec![0u8; 24];
    for (name, &(kind, weak)) in &dynamic_names {
        let (_, name_offset) = dynamic_symbols[name];
        let definition = globals.get(name);
        let (value, size, section) = if let Some(&(object, symbol)) = definition {
            let symbol_value = &objects[object].symbols[symbol];
            let section = match symbol_value.definition {
                NativeSymbolDefinition::Absolute(_) => 0xfff1,
                NativeSymbolDefinition::Section(section, _) => layout.locations[object][section].0 as u16 + 1,
                NativeSymbolDefinition::Undefined => 0,
            };
            (layout.local_address(objects, object, symbol)?, symbol_value.size, section)
        } else { (0, 0, 0) };
        symbol_bytes.extend_from_slice(&name_offset.to_le_bytes());
        let symbol_type = match kind { NativeSymbolKind::Function => 2, NativeSymbolKind::Data => 1, NativeSymbolKind::Other => 0 };
        symbol_bytes.push(((if weak { 2 } else { 1 }) << 4) | symbol_type);
        symbol_bytes.push(0);
        symbol_bytes.extend_from_slice(&section.to_le_bytes());
        symbol_bytes.extend_from_slice(&value.to_le_bytes());
        symbol_bytes.extend_from_slice(&size.to_le_bytes());
    }
    put(&mut layout.groups[1], symbol_table, &symbol_bytes)?;
    let mut dynamic_relocations = Vec::new();
    for ((name, addend), &offset) in &got_names {
        dynamic_relocation(&mut dynamic_relocations, layout.bases[2] + offset,
            dynamic_symbols[name].0, object::elf::R_RISCV_64, *addend);
    }
    for (key, &offset) in &plt_names {
        let displacement = i128::from(layout.bases[2] + got_names[key]) - i128::from(layout.bases[0] + offset);
        let relocation = NativeRelocation { section: 0, offset, symbol: 0, kind: object::elf::R_RISCV_CALL, addend: 0, relax: false };
        // The same high/low immediate fields are used by AUIPC/LD and AUIPC/JALR.
        patch_relocation(&mut layout.groups[0], offset as usize, &relocation, displacement)?;
    }
    for (object_index, object) in objects.iter().enumerate() {
        let mut high_pairs = HashMap::new();
        let mut got_sites = HashSet::new();
        for relocation in &object.relocations {
            if !matches!(relocation.kind, object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_GOT_HI20) { continue; }
            let symbol = &object.symbols[relocation.symbol];
            let (_, _, place) = location(&layout, object_index, relocation)?;
            let key = (symbol.name.clone(), relocation.addend);
            if relocation.kind == object::elf::R_RISCV_GOT_HI20 {
                let target = if direct(symbol) {
                    got_sites.insert(place);
                    let (object, symbol) = symbol_identity(objects, &globals, object_index, relocation.symbol)?;
                    layout.local_address(objects, object, symbol)?
                } else {
                    layout.bases[2] + got_names[&key]
                };
                high_pairs.insert(place, i128::from(target) - i128::from(place));
                continue;
            }
            let target = if !direct(symbol) {
                if call_high(&layout, object_index, relocation)? {
                    layout.bases[0] + plt_names[&key]
                } else {
                    let (group, offset, _) = location(&layout, object_index, relocation)?;
                    let at = usize::try_from(offset + 4).map_err(|_| "Dynamic link: instruction offset exceeds host range")?;
                    let next = layout.groups[group].get(at..at + 4).ok_or("Dynamic link: truncated PIC address pair")?;
                    let word = u32::from_le_bytes(next.try_into().map_err(|_| "Dynamic link: invalid PIC address instruction")?);
                    if word & 0x707f != 0x13 {
                        return Err("Dynamic link: a public data address requires an AUIPC/ADDI address pair".to_string());
                    }
                    put(&mut layout.groups[group], offset + 4, &((word & !0x707f) | 0x3003).to_le_bytes())?;
                    layout.bases[2] + got_names[&key]
                }
            } else {
                let (object, symbol) = symbol_identity(objects, &globals, object_index, relocation.symbol)?;
                layout.local_address(objects, object, symbol)?
            };
            let addend = if direct(symbol) { relocation.addend } else { 0 };
            high_pairs.insert(place, i128::from(target) + i128::from(addend) - i128::from(place));
        }
        for relocation in &object.relocations {
            let (group, offset, place) = location(&layout, object_index, relocation)?;
            let symbol = &object.symbols[relocation.symbol];
            let identity = symbol_identity(objects, &globals, object_index, relocation.symbol)?;
            let absolute = direct(symbol) && matches!(objects[identity.0].symbols[identity.1].definition,
                NativeSymbolDefinition::Absolute(_));
            if relocation.kind == object::elf::R_RISCV_64 && !absolute
                && (shared || (!symbol.local && !globals.contains_key(&symbol.name)))
            {
                if direct(symbol) {
                    let target = i128::from(layout.local_address(objects, identity.0, identity.1)?)
                        + i128::from(relocation.addend);
                    dynamic_relocation(&mut dynamic_relocations, place, 0, object::elf::R_RISCV_RELATIVE,
                        i64::try_from(target).map_err(|_| "Dynamic link: relative initializer exceeds 64 bits")?);
                } else {
                    dynamic_relocation(&mut dynamic_relocations, place, dynamic_symbols[&symbol.name].0,
                        object::elf::R_RISCV_64, relocation.addend);
                }
                continue;
            }
            let value = match relocation.kind {
                object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_GOT_HI20 =>
                    *high_pairs.get(&place).ok_or("Dynamic link: missing high relocation")?,
                object::elf::R_RISCV_PCREL_LO12_I | object::elf::R_RISCV_PCREL_LO12_S => {
                    let anchor = layout.local_address(objects, identity.0, identity.1)?
                        .checked_add_signed(relocation.addend).ok_or("Dynamic link: low anchor overflow")?;
                    if got_sites.contains(&anchor) {
                        relax_got_load(&mut layout.groups[group], offset as usize, relocation.kind)?;
                    }
                    *high_pairs.get(&anchor).ok_or("Dynamic link: missing PC-relative high/low pair")?
                }
                object::elf::R_RISCV_CALL | object::elf::R_RISCV_CALL_PLT | object::elf::R_RISCV_JAL => {
                    let target = if direct(symbol) { layout.local_address(objects, identity.0, identity.1)? }
                        else { layout.bases[0] + plt_names[&(symbol.name.clone(), relocation.addend)] };
                    i128::from(target) + i128::from(if direct(symbol) { relocation.addend } else { 0 }) - i128::from(place)
                }
                object::elf::R_RISCV_BRANCH | object::elf::R_RISCV_RVC_BRANCH | object::elf::R_RISCV_RVC_JUMP
                | object::elf::R_RISCV_32_PCREL => i128::from(layout.local_address(objects, identity.0, identity.1)?)
                    + i128::from(relocation.addend) - i128::from(place),
                _ => i128::from(layout.local_address(objects, identity.0, identity.1)?) + i128::from(relocation.addend),
            };
            patch_relocation(&mut layout.groups[group], offset as usize, relocation, value)?;
        }
    }
    if dynamic_relocations.len() as u64 != relocation_count * 24 {
        return Err("Dynamic link: relocation count differs from the reserved table".to_string());
    }
    put(&mut layout.groups[1], relocation_table, &dynamic_relocations)?;
    let mut dynamic = Vec::new();
    let mut entry = |tag: u64, value: u64| {
        dynamic.extend_from_slice(&tag.to_le_bytes());
        dynamic.extend_from_slice(&value.to_le_bytes());
    };
    for offset in needed { entry(1, u64::from(offset)); }
    if let Some(offset) = soname_offset { entry(14, u64::from(offset)); } else { entry(21, 0); }
    for (tag, value) in [
        (4, layout.bases[1] + hash_table), (5, layout.bases[1] + string_table),
        (10, strings.len() as u64), (6, layout.bases[1] + symbol_table), (11, 24),
        (7, layout.bases[1] + relocation_table), (8, dynamic_relocations.len() as u64),
        (9, 24), (0, 0),
    ] { entry(tag, value); }
    if dynamic.len() as u64 != dynamic_size { return Err("Dynamic link: dynamic table size mismatch".to_string()); }
    put(&mut layout.groups[2], dynamic_table, &dynamic)?;
    let executable_entry = if shared { 0 } else {
        let &(object, symbol) = globals.get("main").ok_or("Dynamic link: main disappeared")?;
        let address = layout.local_address(objects, object, symbol)?;
        let call = NativeRelocation { section: 0, offset: C_ENTRY_CALL_OFFSET as u64, symbol: 0, kind: object::elf::R_RISCV_CALL, addend: 0, relax: false };
        let value = i128::from(address) - i128::from(layout.bases[0] + C_ENTRY_CALL_OFFSET as u64);
        patch_relocation(&mut layout.groups[0], C_ENTRY_CALL_OFFSET, &call, value)?;
        layout.bases[0]
    };
    let metadata = DynamicMetadata {
        strings: (string_table, strings.len() as u64),
        symbols: (symbol_table, symbol_count * 24),
        hash: (hash_table, hash.len() as u64),
        relocations: (relocation_table, dynamic_relocations.len() as u64),
        dynamic: (dynamic_table, dynamic_size),
        got: got_names.values().next().copied().map(|offset| (offset, got_names.len() as u64 * 8)),
        interpreter,
    };
    emit_dynamic_elf(layout, metadata, shared, executable_entry, objects.iter().fold(4, |flags, object| flags | object.flags))
}

struct DynamicMetadata {
    strings: (u64, u64),
    symbols: (u64, u64),
    hash: (u64, u64),
    relocations: (u64, u64),
    dynamic: (u64, u64),
    got: Option<(u64, u64)>,
    interpreter: Option<u64>,
}

fn section_header(output: &mut Vec<u8>, name: u32, kind: u32, flags: u64, address: u64, offset: u64,
    size: u64, link: u32, info: u32, alignment: u64, entry_size: u64)
{
    output.extend_from_slice(&name.to_le_bytes());
    output.extend_from_slice(&kind.to_le_bytes());
    for value in [flags, address, offset, size] { output.extend_from_slice(&value.to_le_bytes()); }
    output.extend_from_slice(&link.to_le_bytes());
    output.extend_from_slice(&info.to_le_bytes());
    output.extend_from_slice(&alignment.to_le_bytes());
    output.extend_from_slice(&entry_size.to_le_bytes());
}

fn emit_dynamic_elf(mut layout: ObjectLayout, metadata: DynamicMetadata, shared: bool, entry: u64, flags: u32) -> Result<Vec<u8>, String> {
    let base = if shared { 0 } else { 0x10000 };
    let count = if shared { 6 } else { 7 };
    let mut output = ElfFile::new();
    if shared { output.set_to_dynamic(); }
    output.header.set_e_flags(flags);
    output.set_entry_point(entry);
    output.add_phdr_section(&ProgramHeader::new_phdr(count * 56, base));
    output.add_segment_for_phdr(&ProgramHeader::new_rodata_for_phdr(64 + count * 56, base));
    let interpreter_index = metadata.interpreter.map(|offset| {
        let index = output.segment_entries.len();
        output.add_interpreter_section(&ProgramHeader::new_interp(
            0, layout.bases[1] + offset, INTERPRETER.len() as u64, INTERPRETER.len() as u64,
        ));
        index
    });
    let text_index = output.segment_entries.len();
    let text_size = layout.groups[0].len() as u64;
    let ro_size = layout.groups[1].len() as u64;
    let data_size = layout.groups[2].len() as u64;
    output.add_code_section(std::mem::take(&mut layout.groups[0]).into(), layout.bases[0]);
    output.add_read_only_section(std::mem::take(&mut layout.groups[1]).into(), layout.bases[1]);
    output.add_data_section(std::mem::take(&mut layout.groups[2]).into(), layout.bases[2]);
    let dynamic_index = output.segment_entries.len();
    output.add_dynamic_section(&ProgramHeader::new_dynamic(0, layout.bases[2] + metadata.dynamic.0, metadata.dynamic.1, 8));
    let headers = output.layout_program_headers();
    let text_offset = headers[text_index].get_file_offset();
    let ro_offset = headers[text_index + 1].get_file_offset();
    let data_offset = headers[text_index + 2].get_file_offset();
    output.segment_entries[dynamic_index].placement = super::elf_file::elf_file::SegmentPlacement::Fixed(data_offset + metadata.dynamic.0);
    if let Some(index) = interpreter_index {
        let offset = metadata.interpreter.ok_or("Dynamic link: interpreter disappeared")?;
        output.segment_entries[index].placement = super::elf_file::elf_file::SegmentPlacement::Fixed(ro_offset + offset);
    }
    let headers = output.layout_program_headers();
    let segment_end = output.serialized_segments_end(&headers, false)? as u64;
    let mut names = vec![0u8];
    let mut name_offsets = Vec::new();
    for name in [".text", ".rodata", ".data", ".dynstr", ".dynsym", ".hash", ".rela.dyn", ".dynamic", ".got", ".shstrtab"] {
        name_offsets.push(u32::try_from(names.len()).map_err(|_| "Dynamic link: section names exceed 32 bits")?);
        names.extend_from_slice(name.as_bytes()); names.push(0);
    }
    let shoff = align(segment_end + names.len() as u64, 8)?;
    let mut blob = names.clone();
    grow_zeroed(&mut blob, shoff - segment_end)?;
    let mut sections = vec![0u8; 64];
    section_header(&mut sections, name_offsets[0], 1, 6, layout.bases[0], text_offset, text_size, 0, 0, 16, 0);
    section_header(&mut sections, name_offsets[1], 1, 2, layout.bases[1], ro_offset, ro_size, 0, 0, 8, 0);
    section_header(&mut sections, name_offsets[2], 1, 3, layout.bases[2], data_offset, data_size, 0, 0, 8, 0);
    for (name, kind, value, link, info, alignment, entry_size) in [
        (3, 3, metadata.strings, 0, 0, 1, 0),
        (4, 11, metadata.symbols, 4, 1, 8, 24),
        (5, 5, metadata.hash, 5, 0, 4, 4),
        (6, 4, metadata.relocations, 5, 0, 8, 24),
    ] {
        section_header(&mut sections, name_offsets[name], kind, 2, layout.bases[1] + value.0,
            ro_offset + value.0, value.1, link, info, alignment, entry_size);
    }
    section_header(&mut sections, name_offsets[7], 6, 3, layout.bases[2] + metadata.dynamic.0,
        data_offset + metadata.dynamic.0, metadata.dynamic.1, 4, 0, 8, 16);
    let got = metadata.got.unwrap_or((metadata.dynamic.0, 0));
    section_header(&mut sections, name_offsets[8], 1, 3, layout.bases[2] + got.0, data_offset + got.0, got.1, 0, 0, 8, 8);
    section_header(&mut sections, name_offsets[9], 3, 0, 0, segment_end, names.len() as u64, 0, 0, 1, 0);
    output.set_static_sections(blob, sections, shoff, 64, 11, 10);
    Ok(output.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r5asm::{assembler::parse_asm, code_gen_config::CodeGenConfiguration};
    use crate::r5asm::object_file::{compile_relocatable, read_object};

    fn assemble(source: &str, exports: &[&str]) -> NativeObject {
        let mut config = CodeGenConfiguration::default();
        let program = parse_asm(source, &mut config).unwrap();
        let exports = exports.iter().map(|name| name.to_string()).collect();
        read_object(&compile_relocatable(&program, &exports, &[], &mut config).unwrap()).unwrap()
    }

    #[test]
    fn hidden_definitions_bind_locally_while_public_got_entries_stay_dynamic() {
        let mut library = assemble(
            ".text\nanswer:\n1: auipc t0, %pcrel_hi(counter)\n ld t0, %pcrel_lo(1b)(t0)\n\
             2: auipc t1, %pcrel_hi(secret)\n ld t1, %pcrel_lo(2b)(t1)\n call helper\n ret\n\
             helper:\n ret\n.data\n.align 3\ncounter:\n .dword 1\nsecret:\n .dword 2\n",
            &["answer", "counter", "secret", "helper"],
        );
        for symbol in &mut library.symbols {
            symbol.hidden = symbol.name == "secret" || symbol.name == "helper";
        }
        let got = library.relocations.iter().filter(|r| r.kind == object::elf::R_RISCV_PCREL_HI20
            && matches!(library.symbols[r.symbol].name.as_str(), "counter" | "secret"))
            .map(|r| r.offset).collect::<Vec<_>>();
        for relocation in &mut library.relocations {
            if got.contains(&relocation.offset) && relocation.kind == object::elf::R_RISCV_PCREL_HI20 {
                relocation.kind = object::elf::R_RISCV_GOT_HI20;
            }
        }
        let bytes = link_dynamic(&[library], &[], Some("libhidden.so")).unwrap();
        let exports = read_shared_library(&bytes, "ignored.so").unwrap().exports;
        assert!(exports.contains("answer") && exports.contains("counter"));
        assert!(!exports.contains("secret") && !exports.contains("helper"));
        let file = object::File::parse(&*bytes).unwrap();
        assert_eq!(file.dynamic_relocations().unwrap().count(), 1);
        let text = file.section_by_name(".text").unwrap().data().unwrap();
        let word = |index: usize| u32::from_le_bytes(text[4 * index..4 * index + 4].try_into().unwrap());
        assert_eq!(word(1) & 0x707f, 0x3003, "a preemptible symbol is loaded from its GOT slot");
        assert_eq!(word(3) & 0x707f, 0x13, "a hidden symbol's address is computed directly");
    }

    #[test]
    fn dynamic_link_shortens_preemptible_calls_to_their_plt_stubs() {
        let caller = assemble(".text\nanswer:\n call helper\n ret\n", &["answer"]);
        let helper = assemble(".text\nhelper:\n ret\n", &["helper"]);
        let bytes = link_dynamic(&[caller, helper], &[], Some("librelax.so")).unwrap();
        let file = object::File::parse(&*bytes).unwrap();
        let section = file.section_by_name(".text").unwrap();
        let (base, text) = (section.address(), section.data().unwrap());
        let word = |address: u64| {
            let at = usize::try_from(address - base).unwrap();
            u32::from_le_bytes(text[at..at + 4].try_into().unwrap())
        };
        let call = word(base);
        assert_eq!(call & 0xfff, 0x0ef, "the call becomes jal ra");
        let immediate = ((call >> 31) << 20) | (((call >> 12) & 0xff) << 12) | (((call >> 20) & 1) << 11)
            | (((call >> 21) & 0x3ff) << 1);
        let stub = base.wrapping_add_signed(i64::from((immediate as i32) << 11 >> 11));
        assert_eq!(word(stub) & 0xfff, 0xe17, "the target is the PLT stub's auipc t3");
    }

    #[test]
    fn shared_library_exports_public_symbols_and_builds_a_separate_dynamic_client() {
        let library = assemble(
            ".text\nanswer:\n la t0, shared\n lw a0, 0(t0)\n ret\nprivate_helper:\n ret\n.data\n .align 3\nshared:\n .word 42\n .word 0\nprivate_pointer:\n .dword shared\n",
            &["answer", "shared"],
        );
        let library_bytes = link_dynamic(&[library], &[], Some("libanswer.so")).unwrap();
        let parsed = read_shared_library(&library_bytes, "ignored.so").unwrap();
        assert_eq!(parsed.soname, "libanswer.so");
        assert!(parsed.exports.contains("answer") && parsed.exports.contains("shared"));
        assert!(!parsed.exports.contains("private_helper") && !parsed.exports.contains("private_pointer"));
        let client = assemble(".text\nmain:\n call answer\n ret\n", &["main"]);
        assert!(link_dynamic(&[client.clone()], &[], None).unwrap_err().contains("unresolved symbol 'answer'"));
        let client_bytes = link_dynamic(&[client], &[parsed], None).unwrap();
        let file = object::File::parse(&*client_bytes).unwrap();
        assert_eq!(file.kind(), object::ObjectKind::Executable);
        assert!(file.section_by_name(".dynamic").is_some());
        assert!(file.section_by_name(".rela.dyn").is_some());
    }
}
