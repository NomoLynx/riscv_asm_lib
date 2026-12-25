use parser_lib::mermaid_packet::*;
use parser_lib::mermaid_error::MermaidError;

pub (crate) fn get_offsets_from_packet_section(packet_file: &PacketSection) -> String {
    let name = core_utils::string::remove_prefix_suffix_double_quote(packet_file.get_name());
    let package_name = if let Some(name2) = packet_file.get_name2() {
        format!("{name}.{name2}") }
        else { name };

    let mut r = Vec::default();
    let mut offset = 0;
    for entry in packet_file.get_entries() {
        let (value, name) = entry.into();
        r.push((offset, format!("{package_name}_{name}")));
        offset += value;
    }

    let mut result = String::new();
    for (offset, name) in r {
        result.push_str(&format!(".equ {name}, {offset}\n"));
    }

    result
}