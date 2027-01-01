use std::borrow::Cow;

use super::object_file::{NativeObject, NativeSectionKind, NativeSymbolDefinition};
use super::object_linker::align;

const NOP: [u8; 4] = 0x0000_0013u32.to_le_bytes();
const C_NOP: [u8; 2] = 0x0001u16.to_le_bytes();

/// Delete `(offset, length)` byte ranges from one section, moving the symbols, relocations and
/// addends that refer to later bytes. Ranges must be sorted, disjoint and inside the section.
pub(crate) fn delete_bytes(object: &mut NativeObject, section: usize, ranges: &[(u64, u64)]) -> Result<(), String> {
    if ranges.is_empty() {
        return Ok(());
    }
    let input = object.sections.get(section).ok_or("Object link: invalid section to shrink")?;
    // `removed[i]` is the number of bytes deleted before range `i`.
    let mut removed = Vec::with_capacity(ranges.len());
    let (mut end, mut total) = (0, 0);
    for &(offset, length) in ranges {
        if offset < end || offset.checked_add(length).is_none_or(|next| next > input.size) {
            return Err(format!("Object link: invalid byte deletion in section '{}'", input.name));
        }
        removed.push(total);
        end = offset + length;
        total += length;
    }
    if input.data.len() as u64 != input.size {
        return Err(format!("Object link: cannot shrink zero-fill section '{}'", input.name));
    }
    let moved = |value: i128| -> i128 {
        match ranges.partition_point(|&(offset, _)| i128::from(offset) < value).checked_sub(1) {
            None => value,
            Some(index) => {
                let (offset, length) = ranges[index];
                value - i128::from(removed[index]) - i128::from(length).min(value - i128::from(offset))
            }
        }
    };
    let position = |value: u64| moved(i128::from(value)) as u64;
    // Addends first, while the symbol values they are relative to are unchanged.
    for relocation in &mut object.relocations {
        // An alignment addend is a padding length, not a position.
        if relocation.kind == object::elf::R_RISCV_ALIGN {
            continue;
        }
        if let Some(NativeSymbolDefinition::Section(defined, value)) =
            object.symbols.get(relocation.symbol).map(|symbol| symbol.definition)
        {
            if defined == section {
                let target = i128::from(value) + i128::from(relocation.addend);
                relocation.addend = i64::try_from(moved(target) - moved(i128::from(value)))
                    .map_err(|_| "Object link: relocation addend overflow")?;
            }
        }
    }
    for relocation in object.relocations.iter_mut().filter(|relocation| relocation.section == section) {
        relocation.offset = position(relocation.offset);
    }
    for symbol in &mut object.symbols {
        if let NativeSymbolDefinition::Section(defined, value) = &mut symbol.definition {
            if *defined == section {
                let end = value.checked_add(symbol.size).ok_or("Object link: symbol size overflow")?;
                symbol.size = position(end) - position(*value);
                *value = position(*value);
            }
        }
    }
    let input = &mut object.sections[section];
    let mut data = Vec::with_capacity(input.data.len());
    let mut copied = 0;
    for &(offset, length) in ranges {
        data.extend_from_slice(&input.data[copied..offset as usize]);
        copied = (offset + length) as usize;
    }
    data.extend_from_slice(&input.data[copied..]);
    input.data = data;
    input.size -= total;
    Ok(())
}

/// Apply `R_RISCV_ALIGN`: keep only the padding each site needs at its final address.
pub(crate) fn apply_alignment(objects: &[NativeObject]) -> Result<Cow<'_, [NativeObject]>, String> {
    if !objects.iter().any(|object| object.relocations.iter().any(|r| r.kind == object::elf::R_RISCV_ALIGN)) {
        return Ok(Cow::Borrowed(objects));
    }
    let mut objects = objects.to_vec();
    for object in &mut objects {
        for section in 0..object.sections.len() {
            align_section(object, section)?;
        }
    }
    Ok(Cow::Owned(objects))
}

fn align_section(object: &mut NativeObject, section: usize) -> Result<(), String> {
    let mut sites = object.relocations.iter()
        .filter(|r| r.section == section && r.kind == object::elf::R_RISCV_ALIGN)
        .map(|r| (r.offset, r.addend))
        .collect::<Vec<_>>();
    if sites.is_empty() {
        return Ok(());
    }
    sites.sort_unstable();
    let input = &mut object.sections[section];
    if input.kind != NativeSectionKind::Text || input.data.len() as u64 != input.size {
        return Err(format!("Object link: alignment relocation outside code in '{}'", input.name));
    }
    let mut ranges = Vec::new();
    let (mut previous_end, mut removed) = (0, 0);
    for (offset, addend) in sites {
        let (padding, end) = u64::try_from(addend).ok()
            .and_then(|padding| Some((padding, offset.checked_add(padding)?)))
            .filter(|&(padding, end)| padding % 2 == 0 && offset % 2 == 0 && offset >= previous_end && end <= input.size)
            .ok_or_else(|| format!("Object link: invalid alignment padding in '{}'", input.name))?;
        // The assembler reserved at most `alignment - 2` bytes, which fixes the boundary.
        let alignment = (padding + 1).next_power_of_two();
        input.alignment = input.alignment.max(alignment);
        // The section starts on this boundary, so the offset decides the padding.
        let address = offset - removed;
        let needed = align(address, alignment)? - address;
        if needed > padding {
            return Err(format!("Object link: {padding} padding bytes cannot reach {alignment}-byte alignment in '{}'", input.name));
        }
        for chunk in input.data[offset as usize..(offset + needed) as usize].chunks_mut(4) {
            if chunk.len() == 4 {
                chunk.copy_from_slice(&NOP);
            } else {
                chunk.copy_from_slice(&C_NOP);
            }
        }
        if needed < padding {
            ranges.push((offset + needed, padding - needed));
            removed += padding - needed;
        }
        previous_end = end;
    }
    object.relocations.retain(|r| r.section != section || r.kind != object::elf::R_RISCV_ALIGN);
    delete_bytes(object, section, &ranges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r5asm::object_file::{NativeRelocation, NativeSection, NativeSymbol, NativeSymbolKind};

    #[test]
    fn alignment_deletes_excess_padding_and_moves_later_references() {
        // c.nop x3, six bytes of padding for `.balign 8`, then `after: c.jr ra`.
        let mut text = [0x0001u16.to_le_bytes(); 6].concat();
        text.extend_from_slice(&0x8082u16.to_le_bytes());
        let symbol = |name: &str, offset: u64, size: u64| NativeSymbol {
            name: name.to_string(), kind: NativeSymbolKind::Function, local: true, weak: false, hidden: false,
            size, definition: NativeSymbolDefinition::Section(0, offset),
        };
        let relocation = |section, offset, symbol, kind, addend| NativeRelocation { section, offset, symbol, kind, addend };
        let object = NativeObject {
            sections: vec![
                NativeSection { name: ".text".into(), kind: NativeSectionKind::Text, alignment: 2, size: 14, data: text },
                NativeSection { name: ".data".into(), kind: NativeSectionKind::Data, alignment: 8, size: 8, data: vec![0; 8] },
            ],
            symbols: vec![symbol("f", 0, 14), symbol("after", 12, 2), symbol("", 6, 0)],
            relocations: vec![
                relocation(0, 6, 2, object::elf::R_RISCV_ALIGN, 6),
                relocation(0, 0, 1, object::elf::R_RISCV_RVC_JUMP, 0),
                relocation(1, 0, 0, object::elf::R_RISCV_64, 12),
            ],
            flags: 5,
        };
        let aligned = apply_alignment(std::slice::from_ref(&object)).unwrap();
        let output = &aligned[0];
        assert_eq!(output.sections[0].size, 10);
        assert_eq!(output.sections[0].alignment, 8);
        assert_eq!(output.sections[0].data, [1, 0, 1, 0, 1, 0, 1, 0, 0x82, 0x80]);
        let values = output.symbols.iter().map(|symbol| (symbol.definition, symbol.size)).take(2).collect::<Vec<_>>();
        assert_eq!(values, [(NativeSymbolDefinition::Section(0, 0), 10), (NativeSymbolDefinition::Section(0, 8), 2)]);
        let kept = output.relocations.iter().map(|r| (r.section, r.offset, r.addend)).collect::<Vec<_>>();
        assert_eq!(kept, [(0, 0, 0), (1, 0, 8)]);

        let mut short = object;
        short.relocations[0] = relocation(0, 2, 2, object::elf::R_RISCV_ALIGN, 4);
        assert!(apply_alignment(&[short]).unwrap_err().contains("cannot reach 8-byte alignment"));
    }
}
