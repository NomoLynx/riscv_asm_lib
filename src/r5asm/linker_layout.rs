use core_utils::traits::generate_code::GenerateCode;

use super::{asm_error::AsmError, diagnostics, elf_section::SectionType};

pub(crate) const PAGE_SIZE: u64 = 0x1000;

#[derive(Debug, Clone)]
struct LayoutSource {
    path: String,
    input: String,
}

#[derive(Debug, Clone)]
struct Site {
    line: usize,
    start: usize,
    end: usize,
}

impl Site {
    fn error(&self, source: &LayoutSource, message: impl AsRef<str>) -> AsmError {
        self.annotate(source, AsmError::GeneralError(
            (file!(), line!()).into(),
            format!("{}:{}: {}", source.path, self.line, message.as_ref()),
        ))
    }

    fn annotate(&self, source: &LayoutSource, error: AsmError) -> AsmError {
        let result = diagnostics::with_source(&source.path, &source.input, None, || {
            diagnostics::note_source(diagnostics::source_span(&source.input, self.start, self.end)?);
            Ok(())
        });
        match result {
            Ok(()) => error,
            Err(span_error) => error.with_context(span_error.to_string()),
        }
    }
}

struct Record<'a> {
    name: &'a str,
    site: Site,
    fields: Vec<(&'a str, &'a str, Site)>,
}

impl<'a> Record<'a> {
    fn field(&self, name: &str) -> Option<(&'a str, &Site)> {
        self.fields
            .iter()
            .find(|(key, _, _)| *key == name)
            .map(|(_, value, site)| (*value, site))
    }

    fn required(&self, source: &LayoutSource, name: &str) -> Result<(&'a str, &Site), AsmError> {
        self.field(name)
            .ok_or_else(|| self.site.error(source, format!("[{}] requires '{name}'", self.name)))
    }
}

#[derive(Debug, Clone)]
struct Region {
    name: String,
    origin: u64,
    end: u64,
    site: Site,
}

#[derive(Debug, Clone)]
struct Rule {
    section: SectionType,
    region: usize,
    address: Option<(u64, Site)>,
    alignment: u64,
    site: Site,
}

#[derive(Debug, Clone)]
pub(crate) struct LinkerLayout {
    source: LayoutSource,
    site: Site,
    entry: Option<(String, Site)>,
    regions: Vec<Region>,
    rules: Vec<Rule>,
}

pub(crate) struct PlacedSection {
    pub(crate) section: SectionType,
    pub(crate) address: u64,
    pub(crate) size: u64,
}

impl LinkerLayout {
    pub(crate) fn load(path: &str) -> Result<Self, AsmError> {
        diagnostics::phase("load_layout", || {
            let input = diagnostics::read_source(path)?;
            Self::parse(LayoutSource { path: path.into(), input })
        })
    }

    fn parse(source: LayoutSource) -> Result<Self, AsmError> {
        let (site, records) = parse_records(&source)?;
        let mut regions = Vec::new();
        let mut entry = None;
        for record in &records {
            if let Some(name) = record.name.strip_prefix("region.") {
                let (origin, origin_site) = record.required(&source, "origin")?;
                let (length, length_site) = record.required(&source, "length")?;
                let origin = number(&source, origin_site, "origin", origin)?;
                let length = number(&source, length_site, "length", length)?;
                let end = origin.checked_add(length).filter(|end| *end > origin).ok_or_else(
                    || length_site.error(&source, "region length is zero or its address range overflows"),
                )?;
                regions.push(Region { name: name.into(), origin, end, site: record.site.clone() });
            } else if let ("layout", Some((value, site))) = (record.name, record.field("entry")) {
                entry = Some((value.into(), site.clone()));
            }
        }
        regions.sort_by_key(|region| region.origin);
        for pair in regions.windows(2) {
            if pair[1].origin < pair[0].end {
                return Err(pair[1].site.error(&source, format!(
                    "region '{}' overlaps region '{}'", pair[1].name, pair[0].name,
                )));
            }
        }

        let mut rules = Vec::new();
        for record in &records {
            let Some(section) = section_kind(record.name) else { continue };
            let (name, region_site) = record.required(&source, "region")?;
            let region = regions.iter().position(|region| region.name == name)
                .ok_or_else(|| region_site.error(&source, format!("unknown region '{name}'")))?;
            let address = record.field("address")
                .map(|(value, site)| number(&source, site, "address", value).map(|n| (n, site.clone())))
                .transpose()?;
            let alignment = if let Some((value, site)) = record.field("align") {
                let alignment = number(&source, site, "align", value)?;
                if alignment < PAGE_SIZE || !alignment.is_power_of_two() {
                    return Err(site.error(&source, "align must be a power of two of at least 4096 bytes"));
                }
                alignment
            } else {
                PAGE_SIZE
            };
            rules.push(Rule { section, region, address, alignment, site: record.site.clone() });
        }
        if !rules.iter().any(|rule| rule.section == SectionType::Text) {
            return Err(site.error(&source, "expected a [section.text] rule"));
        }

        Ok(Self { source, site, entry, regions, rules })
    }

    pub(crate) fn error(&self, message: impl AsRef<str>) -> AsmError {
        self.site.error(&self.source, message)
    }

    pub(crate) fn entry(&self) -> Option<&str> {
        self.entry.as_ref().map(|(value, _)| value.as_str())
    }

    pub(crate) fn entry_error(&self, message: impl AsRef<str>) -> AsmError {
        let site = self.entry.as_ref().map_or(&self.site, |(_, site)| site);
        site.error(&self.source, message)
    }

    pub(crate) fn maps(&self, section: &SectionType) -> bool {
        self.rules.iter().any(|rule| &rule.section == section)
    }

    pub(crate) fn text_address(
        &self,
        target: u8,
        mut measure: impl FnMut(&SectionType, u64) -> Result<u64, AsmError>,
    ) -> Result<u64, AsmError> {
        let text = self.rules.iter().position(|rule| rule.section == SectionType::Text)
            .ok_or_else(|| self.error("expected a [section.text] rule"))?;
        // Preceding sections have fixed sizes; text itself has not relaxed yet.
        let placed = self.place_rules(&self.rules[..=text], target, |section, address| {
            if *section == SectionType::Text { Ok(0) } else { measure(section, address) }
        })?;
        Ok(placed[text].address)
    }

    pub(crate) fn place(
        &self,
        target: u8,
        measure: impl FnMut(&SectionType, u64) -> Result<u64, AsmError>,
    ) -> Result<Vec<PlacedSection>, AsmError> {
        self.place_rules(&self.rules, target, measure)
    }

    fn place_rules(
        &self,
        rules: &[Rule],
        target: u8,
        mut measure: impl FnMut(&SectionType, u64) -> Result<u64, AsmError>,
    ) -> Result<Vec<PlacedSection>, AsmError> {
        let max_address = match target {
            4 => u64::from(u32::MAX),
            8 => u64::MAX,
            _ => return Err(self.error("layout requires an RV32 or RV64 target")),
        };
        let mut cursors = Vec::with_capacity(self.regions.len());
        for region in &self.regions {
            if region.end - 1 > max_address {
                return Err(region.site.error(&self.source, format!("region '{}' exceeds target address width", region.name)));
            }
            cursors.push(region.origin);
        }
        let mut placed = Vec::with_capacity(rules.len());
        for rule in rules {
            let region = &self.regions[rule.region];
            let cursor = &mut cursors[rule.region];
            let name = rule.section.generate_code_string();
            let (address, site) = match &rule.address {
                Some((address, site)) => (*address, site),
                None => (
                    align_up(*cursor, rule.alignment).ok_or_else(
                        || rule.site.error(&self.source, format!("{name} alignment overflows")),
                    )?,
                    &rule.site,
                ),
            };
            if address & (rule.alignment - 1) != 0 {
                return Err(site.error(&self.source, format!("{name} address is not aligned to {:#x}", rule.alignment)));
            }
            if address < region.origin || address > max_address || address > region.end {
                return Err(site.error(&self.source, format!("{name} address is outside region '{}'", region.name)));
            }
            if address < *cursor {
                return Err(site.error(&self.source, format!("{name} overlaps or precedes the previous placement in '{}'", region.name)));
            }
            let size = measure(&rule.section, address).map_err(|error| site.annotate(&self.source, error))?;
            *cursor = address.checked_add(size).filter(|end| *end <= region.end)
                .ok_or_else(|| site.error(&self.source, format!("{name} does not fit in region '{}'", region.name)))?;
            placed.push(PlacedSection { section: rule.section.clone(), address, size });
        }
        Ok(placed)
    }
}

pub(crate) fn align_up(value: u64, alignment: u64) -> Option<u64> {
    value.checked_add(value.wrapping_neg() & (alignment - 1))
}

/// The address of a segment that follows `memory_end` on its own page while its file bytes stay
/// packed after `file_end`, the address where the preceding file bytes end. A loadable segment
/// only needs its file offset to match its address modulo the page size.
pub(crate) fn packed_address(memory_end: u64, file_end: u64, alignment: u64) -> Option<u64> {
    if alignment > PAGE_SIZE {
        return align_up(memory_end, alignment);
    }
    align_up(memory_end, PAGE_SIZE)?.checked_add(align_up(file_end, alignment)? % PAGE_SIZE)
}

fn number(source: &LayoutSource, site: &Site, field: &str, value: &str) -> Result<u64, AsmError> {
    let parsed = if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
    } else {
        value.parse()
    };
    parsed.map_err(|_| site.error(source, format!("'{field}' must be an unsigned decimal or hexadecimal integer")))
}

fn section_kind(name: &str) -> Option<SectionType> {
    match name {
        "section.text" => Some(SectionType::Text),
        "section.rodata" => Some(SectionType::Readonlydata),
        "section.data" => Some(SectionType::Data),
        "section.bss" => Some(SectionType::Bss),
        _ => None,
    }
}

fn allowed_fields(name: &str) -> Option<&'static [&'static str]> {
    if name == "layout" {
        Some(&["entry"])
    } else if section_kind(name).is_some() {
        Some(&["region", "address", "align"])
    } else if name.strip_prefix("region.").is_some_and(|name| {
        !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    }) {
        Some(&["origin", "length"])
    } else {
        None
    }
}

fn fence(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = *trimmed.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = trimmed.bytes().take_while(|byte| *byte == marker).count();
    (count >= 3).then(|| (marker, count, trimmed[count..].trim()))
}

fn parse_records(source: &LayoutSource) -> Result<(Site, Vec<Record<'_>>), AsmError> {
    let mut opener = None;
    let mut active: Option<(u8, usize, bool)> = None;
    let mut outside_comment = false;
    let mut records: Vec<Record<'_>> = Vec::new();
    let mut offset = 0;
    for (index, raw) in source.input.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        let site = || Site { line: index + 1, start, end: start + line.len() };
        let line = if index == 0 { line.strip_prefix('\u{feff}').unwrap_or(line) } else { line };
        if let Some((marker, count, is_layout)) = active {
            if fence(line).is_some_and(|(m, n, info)| m == marker && n >= count && info.is_empty()) {
                active = None;
                continue;
            }
            if !is_layout {
                continue;
            }
        } else {
            if outside_comment || line.trim_start().starts_with("<!--") {
                outside_comment = !line.contains("-->");
                continue;
            }
            if let Some((marker, count, info)) = fence(line) {
                if marker == b'`' && info.contains('`') {
                    continue;
                }
                let is_layout = info == "r5ld-v1";
                if !is_layout && info.starts_with("r5ld-") {
                    return Err(site().error(source, format!("unsupported layout fence '{info}'; expected r5ld-v1")));
                }
                if is_layout {
                    let here = site();
                    if opener.is_some() {
                        return Err(here.error(source, "expected exactly one r5ld-v1 fence"));
                    }
                    opener = Some(here);
                }
                active = Some((marker, count, is_layout));
            }
            continue;
        }

        let content = line.trim();
        if content.is_empty() || content.starts_with(['#', ';']) {
            continue;
        }
        let site = site();
        if let Some(name) = content.strip_prefix('[').and_then(|name| name.strip_suffix(']')) {
            if allowed_fields(name).is_none() {
                return Err(site.error(source, format!("unknown layout record '[{name}]'")));
            }
            if records.iter().any(|record| record.name == name) {
                return Err(site.error(source, format!("duplicate layout record '[{name}]'")));
            }
            records.push(Record { name, site, fields: Vec::new() });
        } else {
            let (key, value) = content.split_once('=').map(|(key, value)| (key.trim(), value.trim()))
                .filter(|(key, value)| !key.is_empty() && !value.is_empty())
                .ok_or_else(|| site.error(source, "expected '[record]' or 'key = value'"))?;
            let record = records.last_mut().ok_or_else(|| site.error(source, "expected a layout record before fields"))?;
            if !allowed_fields(record.name).is_some_and(|fields| fields.contains(&key)) {
                return Err(site.error(source, format!("unknown field '{key}' in [{}]", record.name)));
            }
            if record.field(key).is_some() {
                return Err(site.error(source, format!("duplicate field '{key}' in [{}]", record.name)));
            }
            record.fields.push((key, value, site));
        }
    }
    let Some(opener) = opener else {
        let start = Site { line: 1, start: 0, end: 0 };
        return Err(start.error(source, "expected one r5ld-v1 fence"));
    };
    if active.is_some_and(|(_, _, is_layout)| is_layout) {
        return Err(opener.error(source, "unterminated r5ld-v1 fence"));
    }
    Ok((opener, records))
}
