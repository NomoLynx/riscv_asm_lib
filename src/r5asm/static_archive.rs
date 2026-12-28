use std::collections::HashSet;

use super::object_file::{read_object, NativeObject, NativeSymbolDefinition};
use super::object_linker::unresolved_globals;

fn append_member(output: &mut Vec<u8>, name: &str, data: &[u8]) -> Result<(), String> {
    let header = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, "100644", data.len());
    if header.len() != 60 {
        return Err("Static archive: member header exceeds the standard field widths".to_string());
    }
    output.extend_from_slice(header.as_bytes());
    output.extend_from_slice(data);
    if data.len() & 1 != 0 { output.push(b'\n'); }
    Ok(())
}

/// Write a standard deterministic ar archive with a big-endian GNU/SysV symbol index.
pub fn write_archive(members: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if members.is_empty() {
        return Err("Static archive: at least one relocatable object is required".to_string());
    }
    let mut exported = Vec::new();
    for (member_index, (_, bytes)) in members.iter().enumerate() {
        let object = read_object(bytes)?;
        for symbol in object.symbols {
            if !symbol.local && !symbol.name.is_empty() && symbol.definition != NativeSymbolDefinition::Undefined {
                exported.push((member_index, symbol.name));
            }
        }
    }
    let count = u32::try_from(exported.len()).map_err(|_| "Static archive: too many exported symbols")?;
    let mut index_size = 4usize.checked_add(exported.len().checked_mul(4)
        .ok_or("Static archive: symbol index size overflow")?).ok_or("Static archive: symbol index size overflow")?;
    for (_, name) in &exported {
        index_size = index_size.checked_add(name.len()).and_then(|size| size.checked_add(1))
            .ok_or("Static archive: symbol index size overflow")?;
    }
    let mut offsets = Vec::new();
    let mut offset = 8usize.checked_add(60).and_then(|value| value.checked_add(index_size))
        .and_then(|value| value.checked_add(index_size & 1)).ok_or("Static archive: index offset overflow")?;
    for (_, bytes) in members {
        offsets.push(u32::try_from(offset).map_err(|_| "Static archive: 32-bit archive index exceeded")?);
        offset = offset.checked_add(60).and_then(|value| value.checked_add(bytes.len()))
            .and_then(|value| value.checked_add(bytes.len() & 1)).ok_or("Static archive: member offset overflow")?;
    }
    let mut index = Vec::new();
    index.extend_from_slice(&count.to_be_bytes());
    for (member, _) in &exported {
        index.extend_from_slice(&offsets[*member].to_be_bytes());
    }
    for (_, name) in &exported {
        index.extend_from_slice(name.as_bytes());
        index.push(0);
    }
    let mut output = b"!<arch>\n".to_vec();
    append_member(&mut output, "/", &index)?;
    for (member_index, (name, bytes)) in members.iter().enumerate() {
        let basename = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let name = if basename.is_ascii() && basename.len() <= 15
            && !basename.is_empty() && !basename.chars().any(|ch| ch.is_whitespace())
        {
            format!("{basename}/")
        } else {
            format!("m{member_index:010}.o/")
        };
        append_member(&mut output, &name, bytes)?;
    }
    Ok(output)
}

pub fn read_archive(bytes: &[u8]) -> Result<Vec<(String, NativeObject)>, String> {
    if !bytes.starts_with(b"!<arch>\n") {
        return Err("Static archive: expected a self-contained ar archive, not a thin archive".to_string());
    }
    let archive = object::read::archive::ArchiveFile::parse(bytes)
        .map_err(|error| format!("Static archive: {error}"))?;
    let mut members = Vec::new();
    for member in archive.members() {
        let member = member.map_err(|error| format!("Static archive member: {error}"))?;
        let name = std::str::from_utf8(member.name())
            .map_err(|_| "Static archive: member name is not UTF-8")?.to_string();
        let data = member.data(bytes).map_err(|error| format!("Static archive member '{name}': {error}"))?;
        members.push((name.clone(), read_object(data).map_err(|error| format!("{name}: {error}"))?));
    }
    Ok(members)
}

/// Extract only members needed by the objects already present at this link position.
pub fn extract_archive(objects: &mut Vec<NativeObject>, bytes: &[u8]) -> Result<usize, String> {
    Ok(extract_archive_group(objects, &[bytes])?.len())
}

/// Rescan archives in input order until no more members are needed.
/// Returns `(archive index, member name)` for each newly appended object, in link order.
pub fn extract_archive_group(
    objects: &mut Vec<NativeObject>,
    archives: &[&[u8]],
) -> Result<Vec<(usize, String)>, String> {
    let mut remaining = Vec::new();
    for bytes in archives {
        let members = read_archive(bytes)?.into_iter().map(|(name, object)| {
            let definitions: HashSet<_> = object.symbols.iter().filter(|symbol| !symbol.local
                && symbol.definition != NativeSymbolDefinition::Undefined)
                .map(|symbol| symbol.name.clone()).collect();
            Some((name, object, definitions))
        }).collect::<Vec<_>>();
        remaining.push(members);
    }
    let mut selected = Vec::new();
    loop {
        let before = selected.len();
        for (archive, members) in remaining.iter_mut().enumerate() {
            loop {
                let unresolved = unresolved_globals(objects)?;
                let next = members.iter_mut().find(|member| {
                    member.as_ref().is_some_and(|(_, _, defined)| !defined.is_disjoint(&unresolved))
                });
                let Some((name, object, _)) = next.and_then(Option::take) else { break; };
                objects.push(object);
                selected.push((archive, name));
            }
        }
        if selected.len() == before || archives.len() == 1 {
            return Ok(selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r5asm::{assembler::parse_asm, code_gen_config::CodeGenConfiguration};
    use crate::r5asm::object_file::compile_relocatable;
    use crate::r5asm::object_linker::link_objects;

    fn assemble(source: &str, export: &str) -> Vec<u8> {
        let mut config = CodeGenConfiguration::default();
        let source = parse_asm(source, &mut config).unwrap();
        compile_relocatable(&source, &HashSet::from([export.to_string()]), &[], &mut config).unwrap()
    }

    #[test]
    fn archive_index_and_dependency_extraction_preserve_unneeded_members() {
        let helper = assemble(".text\nhelper:\n li a0, 42\n ret\n", "helper");
        let answer = assemble(".text\nanswer:\n tail helper\n", "answer");
        let unused = assemble(".text\nunused:\n call intentionally_missing\n ret\n", "unused");
        let members = vec![
            ("helper.o".to_string(), helper),
            ("answer.o".to_string(), answer),
            ("unused.o".to_string(), unused),
        ];
        let bytes = write_archive(&members).unwrap();
        assert_eq!(write_archive(&members).unwrap(), bytes);
        let entry = assemble(".text\n_start:\n call answer\n li a7, 93\n ecall\n", "_start");
        let mut objects = vec![read_object(&entry).unwrap()];
        assert_eq!(extract_archive(&mut objects, &bytes).unwrap(), 2);
        assert_eq!(read_archive(&bytes).unwrap().len(), 3);
        link_objects(&objects).unwrap();
        assert!(!objects.iter().any(|object| object.symbols.iter().any(|symbol| symbol.name == "unused")));
        assert!(read_archive(&bytes[..bytes.len() - 10]).is_err());
    }

    #[test]
    fn rescan_loads_back_references_once_and_ignores_weak_imports() {
        let first = write_archive(&[
            ("answer.o".into(), assemble(".text\nanswer:\n li a0, 42\n ret\n", "answer")),
            ("optional.o".into(), assemble(".text\noptional:\n tail missing\n", "optional")),
        ]).unwrap();
        let second = write_archive(&[
            ("provider.o".into(), assemble(".text\nprovider:\n tail answer\n", "provider")),
        ]).unwrap();
        let entry = assemble(".text\n.weak optional\n_start:\n la t0, optional\n tail provider\n", "_start");
        let mut objects = vec![read_object(&entry).unwrap()];
        let selected = extract_archive_group(&mut objects, &[&first, &second]).unwrap();
        assert_eq!(selected, [(1, "provider.o".into()), (0, "answer.o".into())]);
        link_objects(&objects).unwrap();
    }
}
