use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::elf_file::ElfFile;
use super::linker_layout::packed_address;
use super::elf_section::static_symtab::{attach_linked_symtab, LinkedSymbol};
use super::object_file::{
    NativeObject, NativeRelocation, NativeSection, NativeSectionKind, NativeSymbol,
    NativeSymbolDefinition, NativeSymbolKind,
};
use super::section_edit::{apply_alignment, shrink_calls, use_global_pointer};

pub(crate) fn align(value: u64, alignment: u64) -> Result<u64, String> {
    if !alignment.is_power_of_two() {
        return Err("Object link: alignment must be a nonzero power of two".to_string());
    }
    value.checked_add(alignment - 1).map(|value| value & !(alignment - 1))
        .ok_or_else(|| "Object link: address overflow".to_string())
}

pub(crate) fn grow_zeroed(bytes: &mut Vec<u8>, size: u64) -> Result<(), String> {
    let size = usize::try_from(size).map_err(|_| "Object link: section exceeds the host address space")?;
    if size < bytes.len() { return Err("Object link: section size shrank unexpectedly".to_string()); }
    bytes.try_reserve(size - bytes.len()).map_err(|error| format!("Object link: cannot allocate section: {error}"))?;
    bytes.resize(size, 0);
    Ok(())
}

fn append_section(group: &mut Vec<u8>, section: &NativeSection) -> Result<u64, String> {
    let offset = align(group.len() as u64, section.alignment)?;
    grow_zeroed(group, offset)?;
    let end = offset.checked_add(section.size).ok_or("Object link: section size overflow")?;
    if section.data.len() as u64 > section.size {
        return Err("Object link: data exceeds its section size".to_string());
    }
    group.extend_from_slice(&section.data);
    grow_zeroed(group, end)?;
    Ok(offset)
}

/// Resolve global definitions to the winning `(object index, symbol index)`.
pub fn defined_globals(objects: &[NativeObject]) -> Result<BTreeMap<String, (usize, usize)>, String> {
    let mut globals: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (object_index, object) in objects.iter().enumerate() {
        for (symbol_index, symbol) in object.symbols.iter().enumerate() {
            if symbol.local || symbol.name.is_empty() || symbol.definition == NativeSymbolDefinition::Undefined {
                continue;
            }
            if let Some(&(previous_object, previous_symbol)) = globals.get(&symbol.name) {
                let previous = &objects[previous_object].symbols[previous_symbol];
                if !symbol.weak && !previous.weak {
                    return Err(format!("Object link: multiple definitions of '{}'", symbol.name));
                }
                if !symbol.weak {
                    globals.insert(symbol.name.clone(), (object_index, symbol_index));
                }
            } else {
                globals.insert(symbol.name.clone(), (object_index, symbol_index));
            }
        }
    }
    Ok(globals)
}

pub(crate) fn unresolved_globals(objects: &[NativeObject]) -> Result<HashSet<String>, String> {
    let globals = defined_globals(objects)?;
    let mut unresolved = HashSet::new();
    for object in objects {
        for relocation in &object.relocations {
            let symbol = object.symbols.get(relocation.symbol)
                .ok_or("Object link: relocation has an invalid symbol index")?;
            if !symbol.local && !symbol.weak && symbol.definition == NativeSymbolDefinition::Undefined
                && !globals.contains_key(&symbol.name)
            {
                unresolved.insert(symbol.name.clone());
            }
        }
    }
    Ok(unresolved)
}

pub(crate) const C_ENTRY_CALL_OFFSET: usize = 24;

pub(crate) fn c_entry_stub() -> Vec<u8> {
    // The existing C backend uses caller-owned fp and stack argument homes.
    // Keep Linux's argc/argv above the new frame, and supply both register and stack inputs.
    [0x00013503u32, 0x00810593, 0x00010413, 0xff010113, 0x00a13423, 0x00b13023,
        0x00000097, 0x000080e7, 0x05d00893, 0x00000073]
        .into_iter().flat_map(u32::to_le_bytes).collect()
}

pub(crate) struct ObjectLayout {
    pub groups: [Vec<u8>; 3],
    pub locations: Vec<Vec<(usize, u64)>>,
    pub bases: [u64; 3],
    alignments: [u64; 3],
    zero_fill_size: u64,
    init_array_offsets: Option<(u64, u64)>,
    /// Data group offset of `.sdata`/`.sbss`, around which `__global_pointer$` is placed.
    small_data_offset: u64,
}

fn is_small_data(name: &str) -> bool {
    [".sdata", ".sbss"].iter().any(|prefix| name.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
}

enum BssPlacement {
    FileBacked,
    ZeroFillTail,
}

impl ObjectLayout {
    pub fn new(objects: &[NativeObject], prefix: &[u8], text_base: u64) -> Result<Self, String> {
        Self::build(objects, prefix, text_base, BssPlacement::FileBacked)
    }

    fn build(
        objects: &[NativeObject], prefix: &[u8], text_base: u64, bss_placement: BssPlacement,
    ) -> Result<Self, String> {
        let mut layout = Self {
            groups: [prefix.to_vec(), Vec::new(), Vec::new()],
            locations: Vec::new(), bases: [0; 3], alignments: [16, 64, 64],
            zero_fill_size: 0,
            init_array_offsets: None,
            small_data_offset: 0,
        };
        let mut bss_sections = Vec::new();
        let mut init_arrays = Vec::new();
        let mut small_data = Vec::new();
        for (object_index, object) in objects.iter().enumerate() {
            let mut locations = Vec::with_capacity(object.sections.len());
            for (section_index, section) in object.sections.iter().enumerate() {
                let group = match section.kind {
                    NativeSectionKind::Text => 0,
                    NativeSectionKind::ReadOnly => 1,
                    NativeSectionKind::Data | NativeSectionKind::Bss => 2,
                    NativeSectionKind::InitArray => {
                        if !matches!(bss_placement, BssPlacement::ZeroFillTail) {
                            return Err("Object link: init arrays require the static executable layout".to_string());
                        }
                        super::object_file::validate_init_array(section)?;
                        locations.push((2, 0));
                        init_arrays.push((object_index, section_index));
                        continue;
                    }
                    NativeSectionKind::LinkWarning => {
                        if object.relocations.iter().any(|relocation| relocation.section == section_index) {
                            return Err(format!("Object link: link warning '{}' cannot contain relocations", section.name));
                        }
                        locations.push((1, 0));
                        continue;
                    }
                };
                layout.alignments[group] = layout.alignments[group].max(section.alignment);
                if matches!(bss_placement, BssPlacement::ZeroFillTail) && section.kind == NativeSectionKind::Bss {
                    if !section.data.is_empty() {
                        return Err(format!("Object link: zero-fill section '{}' has file data", section.name));
                    }
                    locations.push((group, 0));
                    bss_sections.push((object_index, section_index));
                    continue;
                }
                if matches!(bss_placement, BssPlacement::ZeroFillTail) && section.kind == NativeSectionKind::Data
                    && is_small_data(&section.name)
                {
                    locations.push((group, 0));
                    small_data.push((object_index, section_index));
                    continue;
                }
                let offset = append_section(&mut layout.groups[group], section)?;
                locations.push((group, offset));
            }
            layout.locations.push(locations);
        }
        if !init_arrays.is_empty() {
            let data = &mut layout.groups[2];
            let begin = align(data.len() as u64, super::object_file::INIT_ARRAY_STRIDE)?;
            grow_zeroed(data, begin)?;
            for (object_index, section_index) in init_arrays {
                let section = &objects[object_index].sections[section_index];
                layout.locations[object_index][section_index].1 = data.len() as u64;
                data.try_reserve(section.data.len())
                    .map_err(|error| format!("Object link: cannot allocate init array: {error}"))?;
                data.extend_from_slice(&section.data);
            }
            layout.init_array_offsets = Some((begin, data.len() as u64));
        }
        let mut small_start = None;
        for (object_index, section_index) in small_data {
            let offset = append_section(&mut layout.groups[2], &objects[object_index].sections[section_index])?;
            layout.locations[object_index][section_index].1 = offset;
            small_start.get_or_insert(offset);
        }
        // Small zero-fill follows small initialized data, within reach of `gp`.
        bss_sections.sort_by_key(|&(object, section)| !is_small_data(&objects[object].sections[section].name));
        let data_size = layout.groups[2].len() as u64;
        let mut memory_size = data_size;
        for (object_index, section_index) in bss_sections {
            let section = &objects[object_index].sections[section_index];
            let offset = align(memory_size, section.alignment)?;
            layout.locations[object_index][section_index].1 = offset;
            memory_size = offset.checked_add(section.size).ok_or("Object link: BSS size overflow")?;
            if is_small_data(&section.name) {
                small_start.get_or_insert(offset);
            }
        }
        layout.small_data_offset = small_start.unwrap_or(0);
        layout.zero_fill_size = memory_size - data_size;
        layout.place(text_base)?;
        Ok(layout)
    }

    pub fn place(&mut self, text_base: u64) -> Result<(), String> {
        self.bases[0] = align(text_base, self.alignments[0])?;
        // Later groups start on their own pages while their file bytes stay packed.
        let mut end = self.bases[0].checked_add(self.groups[0].len() as u64)
            .ok_or("Object link: text address overflow")?;
        for group in 1..self.groups.len() {
            self.bases[group] = packed_address(end, end, self.alignments[group])
                .ok_or("Object link: segment address overflow")?;
            if !self.groups[group].is_empty() {
                end = self.bases[group].checked_add(self.groups[group].len() as u64)
                    .ok_or("Object link: segment address overflow")?;
            }
        }
        Ok(())
    }

    pub fn local_address(&self, objects: &[NativeObject], object: usize, symbol: usize) -> Result<u64, String> {
        let symbol = objects.get(object).and_then(|object| object.symbols.get(symbol))
            .ok_or("Object link: invalid symbol identity")?;
        match symbol.definition {
            NativeSymbolDefinition::Absolute(value) => Ok(value),
            NativeSymbolDefinition::Section(section, value) => {
                let &(group, offset) = self.locations[object].get(section)
                    .ok_or("Object link: symbol has an invalid section")?;
                if objects[object].sections[section].kind == NativeSectionKind::LinkWarning {
                    return Err(format!("Object link: no load address for link warning symbol '{}'", symbol.name));
                }
                if value > objects[object].sections[section].size {
                    return Err(format!("Object link: symbol '{}' exceeds its section", symbol.name));
                }
                self.bases[group].checked_add(offset).and_then(|base| base.checked_add(value))
                    .ok_or_else(|| "Object link: symbol address overflow".to_string())
            }
            NativeSymbolDefinition::Undefined if symbol.weak => Ok(0),
            NativeSymbolDefinition::Undefined => Err(format!("Object link: unresolved symbol '{}'", symbol.name)),
        }
    }
}

/// The text definition a call resolves to. Only code keeps its distance to a call as code shrinks.
pub(crate) fn code_definition(
    objects: &[NativeObject], globals: &BTreeMap<String, (usize, usize)>, object: usize, symbol: usize,
) -> Option<(usize, usize)> {
    let item = objects.get(object)?.symbols.get(symbol)?;
    let (object, symbol) = if item.local { (object, symbol) } else { *globals.get(&item.name)? };
    let NativeSymbolDefinition::Section(section, _) = objects[object].symbols[symbol].definition else { return None; };
    (objects[object].sections.get(section)?.kind == NativeSectionKind::Text).then_some((object, symbol))
}

/// Shrink `call`/`tail` pairs marked `R_RISCV_RELAX` that reach their target with one `jal`,
/// repeating until no more fit. `place` lays out the objects and `target` gives the farthest
/// address a call may be patched to, or `None` to keep its pair.
pub(crate) fn relax_calls<'a>(
    objects: &'a [NativeObject],
    place: impl Fn(&[NativeObject]) -> Result<ObjectLayout, String>,
    target: impl Fn(&ObjectLayout, &[NativeObject], usize, &NativeRelocation) -> Result<Option<u64>, String>,
) -> Result<Cow<'a, [NativeObject]>, String> {
    let is_site = |relocation: &NativeRelocation| relocation.relax
        && matches!(relocation.kind, object::elf::R_RISCV_CALL | object::elf::R_RISCV_CALL_PLT);
    let mut objects = Cow::Borrowed(objects);
    while objects.iter().any(|object| object.relocations.iter().any(is_site)) {
        let layout = place(&objects)?;
        // Deleting bytes never moves a target away, except through an aligned section's padding.
        let margin = i128::from(layout.alignments[0]);
        let mut sites = vec![Vec::new(); objects.len()];
        for (object_index, object) in objects.iter().enumerate() {
            for (index, relocation) in object.relocations.iter().enumerate().filter(|(_, r)| is_site(r)) {
                let Some(target) = target(&layout, &objects, object_index, relocation)? else { continue; };
                let &(group, offset) = layout.locations[object_index].get(relocation.section)
                    .ok_or("Object link: relocation has an invalid section")?;
                let address = i128::from(layout.bases[group]) + i128::from(offset) + i128::from(relocation.offset);
                let distance = i128::from(target) - address;
                if distance & 1 == 0 && (-(1 << 20) + margin..(1 << 20) - margin).contains(&distance) {
                    sites[object_index].push(index);
                }
            }
        }
        if sites.iter().all(Vec::is_empty) {
            break;
        }
        for (object, sites) in objects.to_mut().iter_mut().zip(&sites) {
            shrink_calls(object, sites)?;
        }
    }
    Ok(objects)
}

const GLOBAL_POINTER: &str = "__global_pointer$";
/// `auipc gp, 0; addi gp, gp, 0`, patched to load `__global_pointer$` in the entry stub.
const GP_SETUP: [u8; 8] = [0x97, 0x01, 0, 0, 0x93, 0x81, 0x01, 0];

/// Whether startup code computes `__global_pointer$` into `gp`.
fn loads_global_pointer(object: &NativeObject) -> bool {
    object.relocations.iter().any(|relocation| {
        matches!(relocation.kind, object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_HI20)
            && object.symbols.get(relocation.symbol).is_some_and(|symbol| !symbol.local && symbol.name == GLOBAL_POINTER)
            && usize::try_from(relocation.offset).ok()
                .and_then(|at| object.sections.get(relocation.section)?.data.get(at..at.checked_add(4)?))
                .is_some_and(|word| (u32::from_le_bytes([word[0], word[1], word[2], word[3]]) >> 7) & 31 == 3)
    })
}

/// Replace `R_RISCV_RELAX` PC-relative groups whose data lies within 2 KiB of `__global_pointer$`
/// with `gp`-relative low halves. Only a `_start` that loads `gp`, or the entry stub, allows this.
fn relax_gp<'a>(
    objects: &'a [NativeObject], globals: &BTreeMap<String, (usize, usize)>, has_start: bool,
) -> Result<Cow<'a, [NativeObject]>, String> {
    let is_group = |r: &NativeRelocation| r.relax && r.kind == object::elf::R_RISCV_PCREL_HI20;
    if globals.contains_key(GLOBAL_POINTER) || (has_start && !objects.iter().any(loads_global_pointer))
        || !objects.iter().any(|object| object.relocations.iter().any(is_group))
    {
        return Ok(Cow::Borrowed(objects));
    }
    // Data placement does not depend on the code, so one layout decides every group.
    let layout = ObjectLayout::build(objects, &[], 0x11000, BssPlacement::ZeroFillTail)?;
    let global_pointer = i128::from(layout.small_data_offset) + 0x800;
    let reachable = |object: usize, relocation: &NativeRelocation| {
        let Some(item) = objects[object].symbols.get(relocation.symbol) else { return false; };
        let Some((object, symbol)) = (if item.local { Some((object, relocation.symbol)) }
            else { globals.get(&item.name).copied() }) else { return false; };
        let NativeSymbolDefinition::Section(section, value) = objects[object].symbols[symbol].definition else { return false; };
        if !matches!(objects[object].sections[section].kind, NativeSectionKind::Data | NativeSectionKind::Bss) {
            return false;
        }
        let offset = i128::from(layout.locations[object][section].1) + i128::from(value) + i128::from(relocation.addend);
        (-2048..=2047).contains(&(offset - global_pointer))
    };
    let mut result = Cow::Borrowed(objects);
    let mut relaxed = 0;
    for (object_index, object) in objects.iter().enumerate() {
        let highs = object.relocations.iter().enumerate()
            .filter(|(_, r)| is_group(r) && reachable(object_index, r))
            .map(|(index, _)| index).collect::<Vec<_>>();
        if !highs.is_empty() {
            relaxed += use_global_pointer(&mut result.to_mut()[object_index], &highs)?;
        }
    }
    // Each rewritten group saves one instruction; the entry stub spends `GP_SETUP` to load `gp`.
    if relaxed == 0 || (!has_start && relaxed * 4 <= GP_SETUP.len()) {
        return Ok(Cow::Borrowed(objects));
    }
    Ok(result)
}

/// Link standard RV64 LP64D relocatable objects using the project's native ELF writer.
/// The executable carries section headers and `.symtab`, as GNU `ld` output does.
pub fn link_objects(objects: &[NativeObject]) -> Result<Vec<u8>, String> {
    link_static(objects, false)
}

/// `link_objects` without section headers or a symbol table.
pub fn link_objects_stripped(objects: &[NativeObject]) -> Result<Vec<u8>, String> {
    link_static(objects, true)
}

/// Defined symbols at their linked addresses: non-`.L` locals plus the winning globals.
fn linked_symbols<'a>(
    objects: &'a [NativeObject], layout: &ObjectLayout, globals: &BTreeMap<String, (usize, usize)>,
) -> Vec<LinkedSymbol<'a>> {
    let locals = objects.iter().enumerate().flat_map(|(object_index, object)| {
        object.symbols.iter().enumerate()
            .filter(|(_, symbol)| symbol.local && !symbol.name.is_empty() && !symbol.name.starts_with(".L"))
            .map(move |(symbol_index, _)| (object_index, symbol_index))
    });
    locals.chain(globals.values().copied())
        .filter_map(|(object_index, symbol_index)| {
            // Symbols without a load address, such as link warnings, are omitted.
            let address = layout.local_address(objects, object_index, symbol_index).ok()?;
            Some(LinkedSymbol { symbol: &objects[object_index].symbols[symbol_index], address })
        })
        .collect()
}

fn link_static(objects: &[NativeObject], strip_symbols: bool) -> Result<Vec<u8>, String> {
    if objects.is_empty() { return Err("Object link: no input objects".to_string()); }
    let globals = defined_globals(objects)?;
    let has_start = globals.contains_key("_start");
    let main = globals.get("main").copied();
    if !has_start && main.is_none() {
        return Err("Object link: executable requires '_start' or 'main'".to_string());
    }
    let gp_relaxed = relax_gp(objects, &globals, has_start)?;
    let set_gp = !has_start && matches!(gp_relaxed, Cow::Owned(_));
    let (prefix, call_offset) = match (has_start, set_gp) {
        (true, _) => (Vec::new(), 0),
        (false, false) => (c_entry_stub(), C_ENTRY_CALL_OFFSET),
        (false, true) => ([GP_SETUP.as_slice(), &c_entry_stub()].concat(), GP_SETUP.len() + C_ENTRY_CALL_OFFSET),
    };
    // Shorten relaxable calls while alignment still has its worst-case padding, then trim it.
    let relaxed = relax_calls(&gp_relaxed,
        |objects| ObjectLayout::build(objects, &prefix, 0x11000, BssPlacement::ZeroFillTail),
        |layout, objects, object, relocation| match code_definition(objects, &globals, object, relocation.symbol) {
            Some((object, symbol)) => Ok(layout.local_address(objects, object, symbol)?.checked_add_signed(relocation.addend)),
            None => Ok(None),
        })?;
    let aligned = apply_alignment(&relaxed)?;
    let objects: &[NativeObject] = &aligned;
    if objects.iter().any(|object| object.sections.iter().any(|section| section.kind == NativeSectionKind::LinkWarning)) {
        for (symbol, provider) in super::static_archive::referenced_global_providers(objects)? {
            let section_name = format!(".gnu.warning.{symbol}");
            for section in &objects[provider].sections {
                if section.kind == NativeSectionKind::LinkWarning && section.name == section_name {
                    let text = section.data.strip_suffix(&[0]).and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .filter(|text| !text.is_empty() && !text.contains('\0'))
                        .ok_or_else(|| format!("Object link: invalid warning text for '{symbol}'"))?;
                    core_utils::debug::warn_string(format!("Object link: {symbol}: {text}"));
                }
            }
        }
    }
    let mut layout = ObjectLayout::build(objects, &prefix, 0x11000, BssPlacement::ZeroFillTail)?;
    let data_base = layout.bases[2];
    let init_array = if let Some((start, end)) = layout.init_array_offsets {
        if !has_start {
            return Err("Object link: init arrays require an explicit '_start' that invokes the constructors".to_string());
        }
        if globals.contains_key("__init_array_start") || globals.contains_key("__init_array_end") {
            return Err("Object link: init arrays conflict with explicitly defined bounds".to_string());
        }
        Some((
            data_base.checked_add(start).ok_or("Object link: init array start address overflow")?,
            data_base.checked_add(end).ok_or("Object link: init array end address overflow")?,
        ))
    } else {
        None
    };
    let bss_start = data_base.checked_add(layout.groups[2].len() as u64)
        .ok_or("Object link: writable data address overflow")?;
    let memory_end = bss_start.checked_add(layout.zero_fill_size)
        .ok_or("Object link: BSS address overflow")?;
    let global_pointer = data_base.checked_add(layout.small_data_offset).and_then(|base| base.checked_add(0x800))
        .ok_or("Object link: global pointer address overflow")?;
    let symbol_address = |layout: &ObjectLayout, object_index: usize, symbol_index: usize| -> Result<u64, String> {
        let symbol = objects[object_index].symbols.get(symbol_index)
            .ok_or("Object link: relocation has an invalid symbol index")?;
        if !symbol.local {
            if let Some(&(definition_object, definition_symbol)) = globals.get(&symbol.name) {
                return layout.local_address(objects, definition_object, definition_symbol);
            }
            if symbol.definition == NativeSymbolDefinition::Undefined {
                // As GNU linker scripts do, give constructor tables the inputs lack empty bounds.
                let (init_start, init_end) = init_array.unwrap_or((bss_start, bss_start));
                match symbol.name.as_str() {
                    "__preinit_array_start" | "__preinit_array_end"
                    | "__fini_array_start" | "__fini_array_end" => return Ok(bss_start),
                    "__init_array_start" => return Ok(init_start),
                    "__init_array_end" => return Ok(init_end),
                    "__bss_start" => return Ok(bss_start),
                    "_end" => return Ok(memory_end),
                    "__global_pointer$" => return Ok(global_pointer),
                    _ => {}
                }
            }
        }
        layout.local_address(objects, object_index, symbol_index)
    };
    for (object_index, object) in objects.iter().enumerate() {
        let mut high_pairs = HashMap::new();
        let mut got_sites = HashSet::new();
        for relocation in &object.relocations {
            if matches!(relocation.kind, object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_GOT_HI20) {
                let &(group, offset) = layout.locations[object_index].get(relocation.section)
                    .ok_or("Object link: relocation has an invalid section")?;
                let place = layout.bases[group].checked_add(offset).and_then(|value| value.checked_add(relocation.offset))
                    .ok_or("Object link: relocation address overflow")?;
                let target = i128::from(symbol_address(&layout, object_index, relocation.symbol)?) + i128::from(relocation.addend);
                high_pairs.insert(place, target - i128::from(place));
                if relocation.kind == object::elf::R_RISCV_GOT_HI20 {
                    if relocation.addend != 0 {
                        return Err("Object link: GOT relocations cannot carry an addend".to_string());
                    }
                    got_sites.insert(place);
                }
            }
        }
        for relocation in &object.relocations {
            let &(group, offset) = layout.locations[object_index].get(relocation.section)
                .ok_or("Object link: relocation has an invalid section")?;
            let section = object.sections.get(relocation.section).ok_or("Object link: invalid input section")?;
            if section.kind == NativeSectionKind::Bss {
                return Err(format!("Object link: relocation writes zero-fill section '{}'", section.name));
            }
            let width = relocation_width(relocation.kind)
                .map_err(|error| format!("{error} in {}", object_label(objects, object_index)))?;
            if relocation.offset.checked_add(width as u64).is_none_or(|end| end > section.size) {
                return Err("Object link: relocation extends beyond its input section".to_string());
            }
            let at = offset.checked_add(relocation.offset).ok_or("Object link: relocation offset overflow")?;
            let place = layout.bases[group].checked_add(at).ok_or("Object link: relocation address overflow")?;
            let symbol = symbol_address(&layout, object_index, relocation.symbol)?;
            let absolute = i128::from(symbol) + i128::from(relocation.addend);
            let value = match relocation.kind {
                object::elf::R_RISCV_PCREL_LO12_I | object::elf::R_RISCV_PCREL_LO12_S => {
                    let anchor = u64::try_from(absolute).map_err(|_| "Object link: invalid PC-relative anchor")?;
                    if got_sites.contains(&anchor) {
                        let at = usize::try_from(at).map_err(|_| "Object link: offset exceeds host range")?;
                        relax_got_load(&mut layout.groups[group], at, relocation.kind)?;
                    }
                    *high_pairs.get(&anchor).ok_or("Object link: low PC-relative relocation has no matching high relocation")?
                }
                object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_GOT_HI20 | object::elf::R_RISCV_CALL
                | object::elf::R_RISCV_CALL_PLT | object::elf::R_RISCV_JAL | object::elf::R_RISCV_BRANCH
                | object::elf::R_RISCV_RVC_BRANCH | object::elf::R_RISCV_RVC_JUMP
                | object::elf::R_RISCV_32_PCREL => absolute - i128::from(place),
                object::elf::R_RISCV_GPREL_I | object::elf::R_RISCV_GPREL_S => absolute - i128::from(global_pointer),
                _ => absolute,
            };
            patch_relocation(&mut layout.groups[group], usize::try_from(at).map_err(|_| "Object link: offset exceeds host range")?, relocation, value)?;
        }
    }
    let entry = if has_start {
        let &(object, symbol) = globals.get("_start").ok_or("Object link: entry disappeared")?;
        layout.local_address(objects, object, symbol)?
    } else {
        let (object, symbol) = main.ok_or("Object link: main disappeared")?;
        let main_address = layout.local_address(objects, object, symbol)?;
        let text_base = layout.bases[0];
        if set_gp {
            let value = i128::from(global_pointer) - i128::from(text_base);
            for (offset, kind) in [(0, object::elf::R_RISCV_PCREL_HI20), (4, object::elf::R_RISCV_PCREL_LO12_I)] {
                let load = NativeRelocation { section: 0, offset: offset as u64, symbol: 0, kind, addend: 0, relax: false };
                patch_relocation(&mut layout.groups[0], offset, &load, value)?;
            }
        }
        let call = NativeRelocation { section: 0, offset: call_offset as u64, symbol: 0, kind: object::elf::R_RISCV_CALL, addend: 0, relax: false };
        patch_relocation(&mut layout.groups[0], call_offset, &call,
            i128::from(main_address) - i128::from(text_base + call_offset as u64))?;
        text_base
    };
    let mut output = ElfFile::new();
    output.header.set_e_flags(objects.iter().fold(4, |flags, object| flags | object.flags));
    output.set_entry_point(entry);
    output.add_code_section(std::mem::take(&mut layout.groups[0]).into(), layout.bases[0]);
    if !layout.groups[1].is_empty() {
        output.add_read_only_section(std::mem::take(&mut layout.groups[1]).into(), layout.bases[1]);
    }
    if memory_end != data_base {
        output.add_data_section_with_memory_size(
            std::mem::take(&mut layout.groups[2]).into(), data_base, memory_end - data_base,
        );
    }
    if !strip_symbols {
        // The synthesized C entry stub gets its own `_start` symbol.
        let stub = (!has_start).then(|| NativeSymbol {
            name: "_start".to_string(), kind: NativeSymbolKind::Function, local: false, weak: false,
            hidden: false, size: prefix.len() as u64, definition: NativeSymbolDefinition::Section(0, 0),
        });
        let mut symbols = linked_symbols(objects, &layout, &globals);
        symbols.extend(stub.as_ref().map(|symbol| LinkedSymbol { symbol, address: layout.bases[0] }));
        attach_linked_symtab(&mut output, &symbols, false)
            .map_err(|error| format!("Object link: cannot write the symbol table: {error:?}"))?;
    }
    output.try_to_bytes()
}

/// Rewrite a GOT `ld` to `addi`: in a fixed image the entry's value is the symbol address.
pub(crate) fn relax_got_load(bytes: &mut [u8], at: usize, kind: object::elf::RelocationType) -> Result<(), String> {
    let data = at.checked_add(4).and_then(|end| bytes.get_mut(at..end))
        .ok_or("Object link: GOT access exceeds its section")?;
    let word = u32::from_le_bytes(data.try_into().map_err(|_| "Object link: truncated GOT access")?);
    if kind != object::elf::R_RISCV_PCREL_LO12_I || word & 0x707f != 0x3003 {
        return Err("Object link: a GOT entry must be read with a PC-relative 'ld'".to_string());
    }
    data.copy_from_slice(&((word & !0x707f) | 0x13).to_le_bytes());
    Ok(())
}

/// Identify an input object in errors by a global it defines, which users recognize.
pub(crate) fn object_label(objects: &[NativeObject], index: usize) -> String {
    objects.get(index).and_then(|object| object.symbols.iter().find(|symbol| !symbol.local
        && !symbol.name.is_empty() && symbol.definition != NativeSymbolDefinition::Undefined))
        .map_or_else(|| format!("input object {index}"), |symbol| format!("the object defining '{}'", symbol.name))
}

pub(crate) fn relocation_name(kind: object::elf::RelocationType) -> String {
    object::elf::NAMES_R_RISCV.name(kind).map_or_else(|| format!("type {}", kind.0), str::to_string)
}

pub(crate) fn relocation_width(kind: object::elf::RelocationType) -> Result<usize, String> {
    match kind {
        object::elf::R_RISCV_64 | object::elf::R_RISCV_CALL | object::elf::R_RISCV_CALL_PLT
        | object::elf::R_RISCV_ADD64 | object::elf::R_RISCV_SUB64 => Ok(8),
        object::elf::R_RISCV_32 | object::elf::R_RISCV_BRANCH | object::elf::R_RISCV_JAL
        | object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_PCREL_LO12_I
        | object::elf::R_RISCV_PCREL_LO12_S | object::elf::R_RISCV_HI20
        | object::elf::R_RISCV_LO12_I | object::elf::R_RISCV_LO12_S | object::elf::R_RISCV_GOT_HI20
        | object::elf::R_RISCV_GPREL_I | object::elf::R_RISCV_GPREL_S
        | object::elf::R_RISCV_32_PCREL | object::elf::R_RISCV_ADD32 | object::elf::R_RISCV_SUB32 => Ok(4),
        object::elf::R_RISCV_RVC_BRANCH | object::elf::R_RISCV_RVC_JUMP
        | object::elf::R_RISCV_ADD16 | object::elf::R_RISCV_SUB16 => Ok(2),
        object::elf::R_RISCV_ADD8 | object::elf::R_RISCV_SUB8 => Ok(1),
        _ => Err(format!("Object link: unsupported RISC-V relocation {}", relocation_name(kind))),
    }
}

pub(crate) fn patch_relocation(bytes: &mut [u8], at: usize, relocation: &NativeRelocation, value: i128) -> Result<(), String> {
    let width = relocation_width(relocation.kind)?;
    let data = bytes.get_mut(at..at.checked_add(width).ok_or("Object link: patch offset overflow")?)
        .ok_or("Object link: patch exceeds output section")?;
    if relocation.kind == object::elf::R_RISCV_64 {
        let value = u64::try_from(value).map_err(|_| "Object link: 64-bit address overflow")?;
        data.copy_from_slice(&value.to_le_bytes());
        return Ok(());
    }
    if relocation.kind == object::elf::R_RISCV_32 {
        let value = u32::try_from(value).map_err(|_| "Object link: 32-bit address overflow")?;
        data.copy_from_slice(&value.to_le_bytes());
        return Ok(());
    }
    if relocation.kind == object::elf::R_RISCV_32_PCREL {
        let value = i32::try_from(value).map_err(|_| "Object link: 32-bit PC-relative overflow")?;
        data.copy_from_slice(&value.to_le_bytes());
        return Ok(());
    }
    let subtract = matches!(relocation.kind, object::elf::R_RISCV_SUB8 | object::elf::R_RISCV_SUB16
        | object::elf::R_RISCV_SUB32 | object::elf::R_RISCV_SUB64);
    if subtract || matches!(relocation.kind, object::elf::R_RISCV_ADD8 | object::elf::R_RISCV_ADD16
        | object::elf::R_RISCV_ADD32 | object::elf::R_RISCV_ADD64)
    {
        // Paired label differences wrap modulo the field width.
        let mut field = [0u8; 8];
        field[..width].copy_from_slice(data);
        let (old, value) = (u64::from_le_bytes(field), value as u64);
        let new = if subtract { old.wrapping_sub(value) } else { old.wrapping_add(value) };
        data.copy_from_slice(&new.to_le_bytes()[..width]);
        return Ok(());
    }
    if width == 2 {
        return patch_compressed(data, relocation.kind, value);
    }
    if matches!(relocation.kind, object::elf::R_RISCV_GPREL_I | object::elf::R_RISCV_GPREL_S)
        && !(-2048..=2047).contains(&value)
    {
        return Err("Object link: gp-relative target is out of range".to_string());
    }
    let mut word = u32::from_le_bytes(data[..4].try_into().map_err(|_| "Object link: missing instruction")?);
    let low = (value & 0xfff) as u32;
    match relocation.kind {
        object::elf::R_RISCV_HI20 | object::elf::R_RISCV_PCREL_HI20 | object::elf::R_RISCV_GOT_HI20
        | object::elf::R_RISCV_CALL | object::elf::R_RISCV_CALL_PLT => {
            let high = (value + 0x800) >> 12;
            if !(-(1i128 << 19)..(1i128 << 19)).contains(&high) {
                return Err("Object link: high relocation exceeds the signed 32-bit code model".to_string());
            }
            word = (word & 0xfff) | ((high as u32 & 0xfffff) << 12);
            if width == 8 {
                let second = u32::from_le_bytes(data[4..8].try_into().map_err(|_| "Object link: truncated call")?);
                data[4..8].copy_from_slice(&((second & 0x000fffff) | (low << 20)).to_le_bytes());
            }
        }
        object::elf::R_RISCV_LO12_I | object::elf::R_RISCV_PCREL_LO12_I | object::elf::R_RISCV_GPREL_I => {
            word = (word & 0x000fffff) | (low << 20);
        }
        object::elf::R_RISCV_LO12_S | object::elf::R_RISCV_PCREL_LO12_S | object::elf::R_RISCV_GPREL_S => {
            word = (word & !0xfe000f80) | ((low >> 5) << 25) | ((low & 31) << 7);
        }
        object::elf::R_RISCV_JAL => {
            if !(-(1i128 << 20)..(1i128 << 20)).contains(&value) || value & 1 != 0 {
                return Err("Object link: JAL target is out of aligned range".to_string());
            }
            let displacement = value as u32;
            word = (word & 0xfff) | (((displacement >> 20) & 1) << 31)
                | (((displacement >> 1) & 0x3ff) << 21)
                | (((displacement >> 11) & 1) << 20) | (displacement & 0xff000);
        }
        object::elf::R_RISCV_BRANCH => {
            if !(-4096..=4094).contains(&value) || value & 1 != 0 {
                return Err("Object link: branch target is out of aligned range".to_string());
            }
            let displacement = value as u32;
            word = (word & !0xfe000f80) | (((displacement >> 12) & 1) << 31)
                | (((displacement >> 5) & 0x3f) << 25)
                | (((displacement >> 1) & 0xf) << 8) | (((displacement >> 11) & 1) << 7);
        }
        _ => return Err(format!("Object link: unsupported RISC-V relocation {}", relocation_name(relocation.kind))),
    }
    data[..4].copy_from_slice(&word.to_le_bytes());
    Ok(())
}

/// Encode the CJ (`c.j`) and CB (`c.beqz`/`c.bnez`) immediates.
fn patch_compressed(data: &mut [u8], kind: object::elf::RelocationType, value: i128) -> Result<(), String> {
    let jump = kind == object::elf::R_RISCV_RVC_JUMP;
    let limit: i128 = if jump { 1 << 11 } else { 1 << 8 };
    if !(-limit..limit).contains(&value) || value & 1 != 0 {
        return Err(format!("Object link: {} target is out of aligned range", relocation_name(kind)));
    }
    let value = value as u16;
    let bits = |from: u16, count: u16, to: u16| ((value >> from) & ((1 << count) - 1)) << to;
    let (mask, immediate) = if jump {
        (0xe003, bits(11, 1, 12) | bits(4, 1, 11) | bits(8, 2, 9) | bits(10, 1, 8)
            | bits(6, 1, 7) | bits(7, 1, 6) | bits(1, 3, 3) | bits(5, 1, 2))
    } else {
        (0xe383, bits(8, 1, 12) | bits(3, 2, 10) | bits(6, 2, 5) | bits(1, 2, 3) | bits(5, 1, 2))
    };
    let half = u16::from_le_bytes([data[0], data[1]]);
    data.copy_from_slice(&((half & mask) | immediate).to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{Object, ObjectSegment, SegmentFlags};
    use crate::r5asm::assembler::parse_asm;
    use crate::r5asm::code_gen_config::CodeGenConfiguration;
    use crate::r5asm::object_file::{compile_relocatable, read_object};

    fn assemble(source: &str, exports: &[&str]) -> NativeObject {
        let mut config = CodeGenConfiguration::default();
        let source = parse_asm(source, &mut config).unwrap();
        let exports = exports.iter().map(|name| name.to_string()).collect();
        read_object(&compile_relocatable(&source, &exports, &[], &mut config).unwrap()).unwrap()
    }

    #[test]
    fn object_link_resolves_cross_module_code_and_data_and_reports_failures() {
        let entry = assemble(".text\n_start:\n call answer\n li a7, 93\n ecall\n", &["_start"]);
        let helper = assemble(".text\nanswer:\n la t0, value\n lw a0, 0(t0)\n ret\n.data\n .align 2\nvalue:\n .word 42\n", &["answer"]);
        let output = link_objects(&[entry.clone(), helper.clone()]).unwrap();
        assert_eq!(&output[..4], b"\x7fELF");
        assert!(link_objects(&[entry]).unwrap_err().contains("unresolved symbol 'answer'"));
        assert!(link_objects(&[helper.clone(), helper]).unwrap_err().contains("multiple definitions of 'answer'"));
    }

    #[test]
    fn object_norelax_calls_stay_pairs_while_extern_calls_shorten_at_link_time() {
        // `helper` starts with an AUIPC, so its label must not be mistaken for a %pcrel_lo anchor.
        let entry = assemble(
            ".data\n.extern ext\nvalue:\n .word 42\n.text\n_start:\n .option norelax\n call helper\n\
             .option relax\n call ext\nhelper:\n la a0, value\n ret\n",
            &["_start"],
        );
        let ext = assemble(".text\next:\n ret\n", &["ext"]);
        let output = link_objects(&[entry, ext]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let text = elf.segments().find(|segment| {
            matches!(segment.flags(), SegmentFlags::Elf { p_flags, .. } if p_flags.contains(object::elf::PF_X))
        }).unwrap();
        let words = instruction_words(text.data().unwrap());
        assert_eq!(words[0] & 0x7f, 0x17, "norelax keeps auipc");
        assert_eq!(words[1] & 0x7f, 0x67, "norelax keeps jalr");
        let pair_target = (text.address()).wrapping_add((words[0] & 0xffff_f000) as i32 as u64)
            .wrapping_add((words[1] as i32 >> 20) as u64);
        assert_eq!(pair_target, text.address() + 12);
        assert_eq!(words[2] & 0xfff, 0x0ef, "the extern call becomes jal ra");
        assert_eq!(jal_target(text.address() + 8, words[2]), text.address() + 24);
    }

    fn instruction_words(bytes: &[u8]) -> Vec<u32> {
        bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
    }

    fn jal_target(address: u64, word: u32) -> u64 {
        let immediate = ((word >> 31) << 20) | (((word >> 12) & 0xff) << 12) | (((word >> 20) & 1) << 11)
            | (((word >> 21) & 0x3ff) << 1);
        address.wrapping_add_signed(i64::from((immediate as i32) << 11 >> 11))
    }

    #[test]
    fn gp_relaxation_needs_startup_to_load_gp() {
        let body = "la t0, value\n lw a1, value\n sw a1, other, t1\n ret\n\
                    .data\n .align 3\nvalue:\n .dword 7\nother:\n .word 0\n";
        let link = |prologue: &str| {
            let entry = assemble(&format!(".text\n_start:\n {prologue}{body}"), &["_start"]);
            let output = link_objects(&[entry]).unwrap();
            let elf = object::File::parse(output.as_slice()).unwrap();
            let (text_base, text) = segment_bytes(&elf, object::elf::PF_X);
            let (data_base, _) = segment_bytes(&elf, object::elf::PF_W);
            (text_base, instruction_words(&text), data_base)
        };
        let (_, words, _) = link("");
        assert_eq!(words.len(), 7, "without a gp load every pair keeps its auipc");

        let (text_base, words, data_base) = link(".option push\n .option norelax\n la gp, __global_pointer$\n .option pop\n ");
        let global_pointer = text_base.wrapping_add((words[0] & 0xffff_f000) as i32 as u64)
            .wrapping_add((words[1] as i32 >> 20) as u64);
        assert_eq!(global_pointer, data_base + 0x800);
        // addi t0, gp, -2048; lw a1, -2048(gp); sw a1, -2040(gp); ret
        assert_eq!(words[2..], [0x8001_8293, 0x8001_a583, 0x80b1_a423, 0x0000_8067]);
    }

    #[test]
    fn entry_stub_loads_gp_only_when_relaxation_saves_more_than_its_setup() {
        let link = |accesses: &str| {
            let program = assemble(
                &format!(".text\nmain:\n {accesses} ret\n.data\nvalue:\n .word 42\nother:\n .word 1\nthird:\n .word 2\n"),
                &["main"],
            );
            let output = link_objects(&[program]).unwrap();
            let elf = object::File::parse(output.as_slice()).unwrap();
            let (text_base, text) = segment_bytes(&elf, object::elf::PF_X);
            let (data_base, _) = segment_bytes(&elf, object::elf::PF_W);
            (text_base, instruction_words(&text), data_base)
        };
        let (_, words, _) = link("la t0, value\n lw a0, 0(t0)\n");
        assert_eq!(words[0], 0x0001_3503, "one access would not repay loading gp");

        let (text_base, words, data_base) = link("la t0, value\n lw a0, 0(t0)\n lw a1, other\n lw a2, third\n");
        let global_pointer = text_base.wrapping_add((words[0] & 0xffff_f000) as i32 as u64)
            .wrapping_add((words[1] as i32 >> 20) as u64);
        assert_eq!((words[0] & 0xfff, global_pointer), (0x197, data_base + 0x800));
        let main = jal_or_call_target(text_base + 32, words[8], words[9]);
        let at = usize::try_from((main - text_base) / 4).unwrap();
        assert_eq!(words[at], 0x8001_8293, "la becomes addi t0, gp, -2048");
    }

    fn jal_or_call_target(address: u64, high: u32, low: u32) -> u64 {
        address.wrapping_add((high & 0xffff_f000) as i32 as u64).wrapping_add((low as i32 >> 20) as u64)
    }

    #[test]
    fn compressed_objects_relax_and_align_to_gnu_bytes() {
        let mut config = CodeGenConfiguration::default();
        config.set_optimize_to_compact_code(true);
        let program = parse_asm(
            ".text\n_start:\n li a0, 1\n beqz a0, _start\n call ext\n .option norvc\n li a0, 2\n \
             .option rvc\n .align 3\nafter:\n j _start\n",
            &mut config,
        ).unwrap();
        let bytes = compile_relocatable(&program, &HashSet::from(["_start".into()]), &[], &mut config).unwrap();
        let entry = read_object(&bytes).unwrap();
        assert_eq!(entry.flags & 1, 1);
        let kinds = entry.relocations.iter().map(|r| r.kind).collect::<Vec<_>>();
        assert_eq!(kinds, [
            object::elf::R_RISCV_RVC_BRANCH, object::elf::R_RISCV_CALL_PLT,
            object::elf::R_RISCV_ALIGN, object::elf::R_RISCV_RVC_JUMP,
        ]);
        let ext = assemble(".text\next:\n ret\n", &["ext"]);
        let output = link_objects(&[entry, ext]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        // The text GNU as and GNU ld produce for these sources.
        assert_eq!(segment_bytes(&elf, object::elf::PF_X).1, [
            0x05, 0x45, 0x7d, 0xdd, 0xef, 0x00, 0xe0, 0x00, 0x13, 0x05, 0x20, 0x00,
            0x13, 0x00, 0x00, 0x00, 0xc5, 0xbf, 0x67, 0x80, 0x00, 0x00,
        ]);
    }

    #[test]
    fn link_relaxation_keeps_branches_and_alignment_correct() {
        let entry = assemble(
            ".text\n_start:\n beq x0, x0, after\n call ext\n .align 3\nafter:\n call ext\n j _start\n",
            &["_start"],
        );
        assert!(entry.relocations.iter().any(|r| r.kind == object::elf::R_RISCV_ALIGN && r.addend == 4));
        assert_eq!(entry.relocations.iter().filter(|r| r.kind == object::elf::R_RISCV_CALL_PLT && r.relax).count(), 2);
        let ext = assemble(".text\next:\n ret\n", &["ext"]);
        let output = link_objects(&[entry, ext]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let (base, text) = segment_bytes(&elf, object::elf::PF_X);
        let words = instruction_words(&text);
        // beq +8, jal ext, jal ext (aligned at base + 8), j _start, ext: ret
        assert_eq!(words.len(), 5);
        assert_eq!(words[0], 0x0000_0463);
        assert_eq!((words[1] & 0xfff, jal_target(base + 4, words[1])), (0x0ef, base + 16));
        assert_eq!((words[2] & 0xfff, jal_target(base + 8, words[2])), (0x0ef, base + 16));
        assert_eq!((words[3] & 0xfff, jal_target(base + 12, words[3])), (0x06f, base));
    }

    #[test]
    fn link_relaxation_keeps_pairs_that_literal_offsets_cross() {
        let entry = assemble(
            ".text\n_start:\n beq x0, x0, 12\n call ext\n call ext\n ret\n", &["_start"],
        );
        assert_eq!(entry.relocations.iter().filter(|r| r.relax).count(), 1);
        let ext = assemble(".text\next:\n ret\n", &["ext"]);
        let output = link_objects(&[entry, ext]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let (_, text) = segment_bytes(&elf, object::elf::PF_X);
        let words = instruction_words(&text);
        assert_eq!(words[1] & 0x7f, 0x17, "the crossed pair is kept");
        assert_eq!(words[3] & 0xfff, 0x0ef, "the other call is shortened");
    }

    #[test]
    fn static_object_link_merges_constructor_tables_after_regular_data() {
        use crate::r5asm::object_file::{append_init_array, write_object};

        let entry = assemble(
            ".text\n_start:\n ret\n.data\n .dword __init_array_start, __init_array_end, first, second\n",
            &["_start"],
        );
        let constructor = |name: &str| {
            let mut object = assemble(&format!(".text\n{name}:\n ret\n"), &[name]);
            let index = object.symbols.iter().position(|symbol| symbol.name == name).unwrap();
            append_init_array(&mut object, &[index]).unwrap();
            read_object(&write_object(&object).unwrap()).unwrap()
        };
        let output = link_objects(&[entry, constructor("first"), constructor("second")]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let data = elf.segments().find(|segment| {
            matches!(segment.flags(), SegmentFlags::Elf { p_type, p_flags }
                if p_type == object::elf::PT_LOAD && p_flags.contains(object::elf::PF_W))
        }).unwrap();
        let bytes = data.data().unwrap();
        let words = bytes.chunks_exact(8).map(|word| u64::from_le_bytes(word.try_into().unwrap())).collect::<Vec<_>>();
        assert_eq!(words.len(), 6);
        assert_eq!(&words[..2], &[data.address() + 32, data.address() + 48]);
        assert_eq!(&words[4..], &words[2..4]);
        assert_ne!(words[4], words[5]);
    }

    #[test]
    fn static_object_link_puts_initialized_data_before_aligned_zero_fill() {
        let first = assemble(
            ".text\n_start:\n ret\n.bss\n.align 6\nfirst_bss:\n .space 17\n",
            &["_start", "first_bss"],
        );
        let second = assemble(
            ".data\n.align 3\n .dword 0x0123456789abcdef\n .dword first_bss\n .dword second_bss\n\
             .bss\n.align 4\nsecond_bss:\n .space 4097\n",
            &[],
        );
        let output = link_objects(&[first.clone(), second]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let mut writable = elf.segments().filter(|segment| {
            matches!(segment.flags(), SegmentFlags::Elf { p_type, p_flags }
                if p_type == object::elf::PT_LOAD && p_flags.contains(object::elf::PF_W))
        });
        let data = writable.next().unwrap();
        assert!(writable.next().is_none());
        assert_eq!(data.file_range().1, 24);
        assert_eq!(data.size(), 96 + 4097);
        assert_eq!(data.address() % 64, 0);
        let words = [0x0123456789abcdef, data.address() + 64, data.address() + 96];
        assert_eq!(data.data().unwrap(), words.map(u64::to_le_bytes).concat());

        let output = link_objects(&[first]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let bss = elf.segments().last().unwrap();
        assert_eq!(bss.file_range().1, 0);
        assert_eq!(bss.size(), 17);
    }

    #[test]
    fn static_object_link_packs_read_only_and_data_file_bytes() {
        let object = assemble(
            ".text\n_start:\n la a0, constant\n ld a0, 0(a0)\n ret\n.rodata\n.align 3\nconstant:\n .dword 1\n\
             .data\n.align 3\n .dword 2\n",
            &["_start"],
        );
        let output = link_objects(&[object]).unwrap();
        assert!(output.len() < 0x2000, "later segments share file pages: {} bytes", output.len());
        let elf = object::File::parse(output.as_slice()).unwrap();
        let mut end_page = 0;
        for segment in elf.segments() {
            assert_eq!(segment.file_range().0 % 0x1000, segment.address() % 0x1000);
            assert!(segment.address() / 0x1000 > end_page, "segments must not share a page");
            end_page = (segment.address() + segment.size() - 1) / 0x1000;
        }
    }

    #[test]
    fn static_object_link_provides_crt_symbols_unless_defined_by_an_input() {
        let entry = assemble(
            ".text\n_start:\n la gp, __global_pointer$\n ret\n.data\n.align 3\n \
             .dword __bss_start\n .dword _end\n .word 1\n.bss\n.align 4\n .space 20\n",
            &["_start"],
        );
        let read_boundaries = |inputs: &[NativeObject]| {
            let output = link_objects(inputs).unwrap();
            let elf = object::File::parse(output.as_slice()).unwrap();
            let code = elf.segments().next().unwrap();
            let instructions = code.data().unwrap();
            let high = i32::from_le_bytes(instructions[..4].try_into().unwrap()) & !0xfff;
            let low = i32::from_le_bytes(instructions[4..8].try_into().unwrap()) >> 20;
            let gp = code.address().checked_add_signed(i64::from(high) + i64::from(low)).unwrap();
            let data = elf.segments().last().unwrap();
            let bytes = data.data().unwrap();
            let bss_start = u64::from_le_bytes(bytes[..8].try_into().unwrap());
            let end = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
            (data.address(), [bss_start, end, gp])
        };
        let (base, values) = read_boundaries(std::slice::from_ref(&entry));
        assert_eq!(values, [base + 20, base + 52, base + 0x800]);

        let defined = assemble(
            ".data\n.align 3\n__bss_start:\n .dword 1\n_end:\n .dword 2\n__global_pointer$:\n .dword 3\n",
            &["__bss_start", "_end", "__global_pointer$"],
        );
        let (base, values) = read_boundaries(&[entry, defined]);
        assert_eq!(values, [base + 24, base + 32, base + 40]);
    }

    #[test]
    fn weak_undefined_symbols_keep_their_binding_and_link_without_a_provider() {
        let source = ".text\n_start:\n la t0, missing\n ret\n.data\n .dword missing\n";
        let optional = assemble(&format!(".weak missing, unused\n{source}"), &["_start"]);
        let (index, symbol) = optional.symbols.iter().enumerate()
            .find(|(_, symbol)| symbol.name == "missing").unwrap();
        assert!(symbol.weak && !symbol.local);
        assert_eq!(symbol.definition, NativeSymbolDefinition::Undefined);
        assert!(!optional.symbols.iter().any(|symbol| symbol.name == "unused"));
        for kind in [object::elf::R_RISCV_PCREL_HI20, object::elf::R_RISCV_64] {
            assert!(optional.relocations.iter().any(|r| r.kind == kind && r.symbol == index));
        }
        assert!(unresolved_globals(std::slice::from_ref(&optional)).unwrap().is_empty());
        assert!(link_objects(&[optional]).is_ok());
        let required = assemble(source, &["_start"]);
        assert!(link_objects(&[required]).unwrap_err().contains("unresolved symbol 'missing'"));

        let mut config = CodeGenConfiguration::default();
        let mut program = parse_asm(&format!(".weak missing\n{source}"), &mut config).unwrap();
        let error = program.second_round(&mut config).unwrap_err();
        assert!(format!("{error:?}").contains(".weak requires relocatable object output"));
        assert!(parse_asm(".weak\n.text\n", &mut config).is_err());
    }

    #[test]
    fn same_object_weak_calls_and_branches_remain_interposable() {
        let entry = assemble(
            ".text\n.weak hook\n.globl hook\n_start:\n call hook\n tail hook\n\
             jal ra, hook\n beq a0, a1, hook\nhook:\n la t0, _start\n ret\n",
            &["_start", "hook"],
        );
        let (index, symbol) = entry.symbols.iter().enumerate()
            .find(|(_, symbol)| symbol.name == "hook").unwrap();
        assert!(symbol.weak && !symbol.local);
        assert_eq!(symbol.definition, NativeSymbolDefinition::Section(0, 24));
        let relocations: Vec<_> = entry.relocations.iter().filter(|r| r.symbol == index)
            .map(|r| r.kind).collect();
        assert_eq!(relocations, [
            object::elf::R_RISCV_CALL_PLT, object::elf::R_RISCV_CALL_PLT,
            object::elf::R_RISCV_JAL, object::elf::R_RISCV_BRANCH,
        ]);

        // The first `call` relaxes to `jal`, so the weak target still resolves at link time.
        let first_call = |objects: &[NativeObject]| {
            let bytes = link_objects(objects).unwrap();
            let elf = object::File::parse(bytes.as_slice()).unwrap();
            let word = elf.segments().find_map(|segment|
                segment.data_range(elf.entry(), 4).unwrap()
            ).unwrap();
            u32::from_le_bytes(word.try_into().unwrap())
        };
        let strong = assemble(".text\nhook:\n li a0, 42\n ret\n", &["hook"]);
        assert_eq!(first_call(std::slice::from_ref(&entry)), 0x0100_00ef); // hook at entry + 16
        assert_eq!(first_call(&[entry.clone(), strong.clone()]), 0x01c0_00ef); // hook at entry + 28
        assert_eq!(first_call(&[strong, entry]), 0xff9f_f0ef); // hook at entry - 8
    }

    #[test]
    fn static_object_link_writes_sections_and_symbols_unless_stripped() {
        use object::{ObjectSection, ObjectSymbol, SymbolKind};
        let entry = assemble(
            ".text\n_start:\n call answer\n li a7, 93\n ecall\n .size _start, .-_start\n",
            &["_start"],
        );
        let helper = assemble(
            ".text\n.weak answer\nanswer:\n la t0, value\n lw a0, 0(t0)\n j finish\nfinish:\n ret\n .size answer, .-answer\n\
             .data\n .align 2\nvalue:\n .word 42\n",
            &["answer"],
        );
        let output = link_objects(&[entry.clone(), helper.clone()]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let data = elf.section_by_name(".data").unwrap();
        let symbol = |name: &str| elf.symbols().find(|symbol| symbol.name() == Ok(name)).unwrap();

        let start = symbol("_start");
        assert_eq!((start.address(), start.size()), (elf.entry(), 12)); // `call` relaxed to `jal`
        let answer = symbol("answer");
        assert!(answer.is_weak() && answer.kind() == SymbolKind::Text);
        assert_eq!((answer.size(), answer.section_index()), (20, elf.section_by_name(".text").map(|text| text.index())));
        let finish = symbol("finish");
        assert!(finish.is_local() && finish.kind() != SymbolKind::Text);
        assert_eq!(finish.address(), answer.address() + 16);
        assert_eq!((symbol("value").address(), symbol("value").kind()), (data.address(), SymbolKind::Data));

        let stripped = link_objects_stripped(&[entry, helper]).unwrap();
        assert_eq!(object::File::parse(stripped.as_slice()).unwrap().sections().count(), 0);

        let main_only = link_objects(&[assemble(".text\nmain:\n li a0, 42\n ret\n", &["main"])]).unwrap();
        let elf = object::File::parse(main_only.as_slice()).unwrap();
        let stub = elf.symbols().find(|symbol| symbol.name() == Ok("_start")).unwrap();
        assert_eq!((stub.address(), stub.size()), (elf.entry(), c_entry_stub().len() as u64));
    }

    #[test]
    fn object_relocation_checks_bounds_and_signed_immediate_edges() {
        let relocation = NativeRelocation { section: 0, offset: 0, symbol: 0, kind: object::elf::R_RISCV_JAL, addend: 0, relax: false };
        let mut bytes = vec![0x6f, 0, 0, 0];
        patch_relocation(&mut bytes, 0, &relocation, 1048574).unwrap();
        assert!(patch_relocation(&mut bytes, 0, &relocation, 1048576).is_err());
        assert!(patch_relocation(&mut bytes, 0, &relocation, 3).is_err());
        assert!(patch_relocation(&mut bytes, 1, &relocation, 0).is_err());
    }

    #[test]
    fn compressed_branch_relocations_match_gnu_as_encodings() {
        let jump = object::elf::R_RISCV_RVC_JUMP;
        let branch = object::elf::R_RISCV_RVC_BRANCH;
        // (relocation, unpatched instruction, displacement, GNU as encoding)
        for (kind, base, value, expected) in [
            (jump, 0xa001u16, 8, 0xa021u16), (jump, 0xa001, -2048, 0xb001), (jump, 0xa001, 2046, 0xaffd),
            (jump, 0xa001, 0x2aa, 0xa46d), (branch, 0xc101, 254, 0xcd7d), (branch, 0xe181, -256, 0xf181),
            (branch, 0xc081, 0xaa, 0xc4cd),
        ] {
            let relocation = NativeRelocation { section: 0, offset: 0, symbol: 0, kind, addend: 0, relax: false };
            let mut bytes = base.to_le_bytes();
            patch_relocation(&mut bytes, 0, &relocation, value).unwrap();
            assert_eq!(u16::from_le_bytes(bytes), expected, "{value}");
        }
        for (kind, value) in [(jump, 2048), (jump, -2050), (branch, 256), (branch, -258), (branch, 3)] {
            let relocation = NativeRelocation { section: 0, offset: 0, symbol: 0, kind, addend: 0, relax: false };
            assert!(patch_relocation(&mut [0x01, 0xa0], 0, &relocation, value).is_err(), "{value}");
        }
    }

    fn segment_bytes(elf: &object::File, flag: object::elf::ProgramFlags) -> (u64, Vec<u8>) {
        let segment = elf.segments().find(|segment| {
            matches!(segment.flags(), SegmentFlags::Elf { p_type, p_flags }
                if p_type == object::elf::PT_LOAD && p_flags.contains(flag))
        }).unwrap();
        (segment.address(), segment.data().unwrap().to_vec())
    }

    #[test]
    fn static_link_loads_got_addresses_directly_and_applies_label_differences() {
        let mut object = assemble(
            ".weak missing\n.text\n_start:\n1: auipc a0, %pcrel_hi(value)\n ld a0, %pcrel_lo(1b)(a0)\n\
             2: auipc a1, %pcrel_hi(missing)\n ld a1, %pcrel_lo(2b)(a1)\nfirst:\n nop\nsecond:\n ret\n\
             .data\n.align 3\nvalue:\n .dword 7\n .word 100\n",
            &["_start"],
        );
        for relocation in &mut object.relocations {
            if relocation.kind == object::elf::R_RISCV_PCREL_HI20 {
                relocation.kind = object::elf::R_RISCV_GOT_HI20;
            }
        }
        let data = object.sections.iter().position(|section| section.name == ".data").unwrap();
        let label = |name: &str| object.symbols.iter().position(|symbol| symbol.name == name).unwrap();
        let (first, second) = (label("first"), label("second"));
        for (symbol, kind) in [(second, object::elf::R_RISCV_ADD32), (first, object::elf::R_RISCV_SUB32)] {
            object.relocations.push(NativeRelocation { section: data, offset: 8, symbol, kind, addend: 0, relax: false });
        }
        let output = link_objects(&[object.clone()]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let (text_base, text) = segment_bytes(&elf, object::elf::PF_X);
        let (data_base, bytes) = segment_bytes(&elf, object::elf::PF_W);
        let word = |index: usize| u32::from_le_bytes(text[4 * index..4 * index + 4].try_into().unwrap());
        let address = |index: usize| text_base.wrapping_add(4 * index as u64)
            .wrapping_add((word(index) & 0xffff_f000) as i32 as u64)
            .wrapping_add((word(index + 1) as i32 >> 20) as u64);
        assert_eq!(word(1) & 0x707f, 0x13, "the GOT load becomes addi");
        assert_eq!(address(0), data_base);
        assert_eq!(address(2), 0, "an unresolved weak symbol stays null");
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 104);

        let low = object.relocations.iter().position(|r| r.kind == object::elf::R_RISCV_PCREL_LO12_I).unwrap();
        object.relocations[low].kind = object::elf::R_RISCV_PCREL_LO12_S;
        assert!(link_objects(&[object]).unwrap_err().contains("PC-relative 'ld'"));
    }

    #[test]
    fn static_link_provides_empty_constructor_bounds_and_names_unsupported_relocations() {
        let mut object = assemble(
            ".text\n_start:\n ret\n.data\n.align 3\n .dword __preinit_array_start, __preinit_array_end\n \
             .dword __init_array_start, __init_array_end, __fini_array_start, __fini_array_end\n",
            &["_start"],
        );
        let output = link_objects(&[object.clone()]).unwrap();
        let elf = object::File::parse(output.as_slice()).unwrap();
        let (_, bytes) = segment_bytes(&elf, object::elf::PF_W);
        assert!(bytes.chunks_exact(8).all(|word| word == &bytes[..8]));

        object.relocations[0].kind = object::elf::R_RISCV_TLS_GD_HI20;
        let error = link_objects(&[object]).unwrap_err();
        assert!(error.contains("R_RISCV_TLS_GD_HI20") && error.contains("the object defining '_start'"), "{error}");
    }
}
