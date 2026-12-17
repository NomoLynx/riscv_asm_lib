use super::vector_inc::{VLoadKind, VStoreKind, VWidth, ValueForm};

pub fn parse_value_form(inc_name: &str) -> Option<ValueForm> {
    let lower = inc_name.to_ascii_lowercase();
    if lower.ends_with(".vv") || lower.ends_with(".v.v") || lower.ends_with(".mm") || lower.ends_with(".vs") {
        Some(ValueForm::VV)
    } else if lower.ends_with(".vx") || lower.ends_with(".v.x") {
        Some(ValueForm::VX)
    } else if lower.ends_with(".vi") || lower.ends_with(".v.i") {
        Some(ValueForm::VI)
    } else {
        None
    }
}

pub fn parse_vm_from_option(option: Option<&str>) -> bool {
    !matches!(option.map(|x| x.to_ascii_lowercase()), Some(s) if s == "v0.t")
}

pub fn parse_vload_kind(inc_name: &str) -> Option<VLoadKind> {
    let lower = inc_name.to_ascii_lowercase();
    if lower.starts_with("vlux") || lower.starts_with("vlox") {
        Some(VLoadKind::Indexed)
    } else if lower.starts_with("vlse") || lower.starts_with("vlsseg") {
        Some(VLoadKind::Strided)
    } else if lower.starts_with("vle")
        || lower.starts_with("vlseg")
        || lower.starts_with("vl1r")
        || lower.starts_with("vl2r")
        || lower.starts_with("vl4r")
        || lower.starts_with("vl8r")
        || lower == "vlm.v"
        || lower == "vle1.v"
    {
        Some(VLoadKind::UnitStride)
    } else {
        None
    }
}

pub fn parse_vstore_kind(inc_name: &str) -> Option<VStoreKind> {
    let lower = inc_name.to_ascii_lowercase();
    if lower.starts_with("vsux") || lower.starts_with("vsox") {
        Some(VStoreKind::Indexed)
    } else if lower.starts_with("vsse") || lower.starts_with("vssseg") {
        Some(VStoreKind::Strided)
    } else if lower.starts_with("vse")
        || lower.starts_with("vsseg")
        || lower.starts_with("vs1r")
        || lower.starts_with("vs2r")
        || lower.starts_with("vs4r")
        || lower.starts_with("vs8r")
        || lower == "vsm.v"
        || lower == "vse1.v"
    {
        Some(VStoreKind::UnitStride)
    } else {
        None
    }
}

pub fn parse_vwidth(inc_name: &str) -> Option<VWidth> {
    let lower = inc_name.to_ascii_lowercase();
    if lower.contains("e64") || lower.contains("ei64") {
        Some(VWidth::E64)
    } else if lower.contains("e32") || lower.contains("ei32") {
        Some(VWidth::E32)
    } else if lower.contains("e16") || lower.contains("ei16") {
        Some(VWidth::E16)
    } else if lower.contains("e8")
        || lower.contains("ei8")
        || matches!(
            lower.as_str(),
            "vl1r.v" | "vl2r.v" | "vl4r.v" | "vl8r.v" | "vs1r.v" | "vs2r.v" | "vs4r.v" | "vs8r.v" | "vlm.v" | "vsm.v" | "vle1.v" | "vse1.v"
        )
    {
        Some(VWidth::E8)
    } else {
        None
    }
}

pub fn parse_vtypei(spec: &str) -> Option<u16> {
    let normalized: String = spec
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let parts = normalized
        .split(',')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();

    if parts.is_empty() || parts.len() > 4 {
        return None;
    }

    let vsew = match parts[0] {
        "e8" => 0b000,
        "e16" => 0b001,
        "e32" => 0b010,
        "e64" => 0b011,
        "e128" => 0b100,
        "e256" => 0b101,
        "e512" => 0b110,
        "e1024" => 0b111,
        _ => return None,
    };

    let mut vlmul: Option<u16> = None;
    let mut vta: Option<u16> = None;
    let mut vma: Option<u16> = None;

    for part in parts.iter().skip(1) {
        match *part {
            "m1" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b000),
            "m2" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b001),
            "m4" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b010),
            "m8" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b011),
            "mf8" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b101),
            "mf4" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b110),
            "mf2" if vlmul.is_none() && vta.is_none() && vma.is_none() => vlmul = Some(0b111),
            "ta" if vta.is_none() && vma.is_none() => vta = Some(1),
            "tu" if vta.is_none() && vma.is_none() => vta = Some(0),
            "ma" if vma.is_none() => vma = Some(1),
            "mu" if vma.is_none() => vma = Some(0),
            _ => return None,
        }
    }

    Some((vma.unwrap_or(0) << 7) | (vta.unwrap_or(0) << 6) | (vsew << 3) | vlmul.unwrap_or(0))
}

pub fn base_vector_mnemonic(inc_name: &str) -> &str {
    inc_name.split('.').next().unwrap_or(inc_name)
}
