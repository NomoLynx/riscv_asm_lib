use std::{fs::File, io::Write, ops::ShlAssign, vec};

use core_utils::filesystem::read_file_content;

use super::super::elf_section::*;

use super::{code_section::CodeSection, data_section::{DataSection, ReadOnlySection}};
use super::super::elf_section::NoteSection;
use super::*;
use super::super::elf_section::program_header::*;
use super::traits::*;

pub type ElfHeader = Elf64Header;

pub(crate) const ELF32_HEADER_SIZE: usize = 52;
pub(crate) const ELF32_PROGRAM_HEADER_SIZE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentPlacement {
    Auto,
    Fixed(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentEntry {
    pub header: ProgramHeader,
    pub data: Vec<u8>,
    pub placement: SegmentPlacement,
}

impl SegmentEntry {
    pub fn new(header: ProgramHeader, data: Vec<u8>, placement: SegmentPlacement) -> Self {
        Self {
            header,
            data,
            placement,
        }
    }

    pub fn new_fixed(header: ProgramHeader, data: Vec<u8>) -> Self {
        Self::new(header, data, SegmentPlacement::Fixed(header.get_file_offset()))
    }
}

// Updated ELF file structure with clear names
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfFile {
    pub header: ElfHeader,
    pub segment_entries: Vec<SegmentEntry>,
    pub section_headers: Vec<u8>,

    /// data does not need to be loaded to memory and only stay on disk
    section : Vec<Vec<u8>>, 
    alignment : u32,
}

impl ElfFile {
    pub fn new() -> Self {
        let header = ElfHeader::default();
        Self::new_with_data(header, Vec::new(), Vec::new())
    }

    fn new_with_data(header:ElfHeader, program_headers : Vec<ProgramHeader>, data : Vec<Vec<u8>>) -> Self {
        let segment_entries = program_headers
            .into_iter()
            .zip(data)
            .map(|(header, data)| SegmentEntry::new_fixed(header, data))
            .collect::<Vec<_>>();

        Self {
            header,
            segment_entries,
            alignment : 0x1000,
            section : Vec::default(),
            section_headers: Vec::default(),
        }
    }

    fn add_segment_entry(&mut self, header: ProgramHeader, data: Vec<u8>, placement: SegmentPlacement) {
        self.segment_entries.push(SegmentEntry::new(header, data, placement));
        self.update_header();
    }

    pub(crate) fn add_placed_load(&mut self, header: ProgramHeader, data: Vec<u8>) {
        self.add_segment_entry(header, data, SegmentPlacement::Fixed(header.get_file_offset()));
    }

    pub fn program_headers(&self) -> Vec<ProgramHeader> {
        self.segment_entries.iter().map(|entry| entry.header).collect()
    }

    pub fn segments(&self) -> Vec<Vec<u8>> {
        self.segment_entries.iter().map(|entry| entry.data.clone()).collect()
    }

    pub fn set_entry_point(&mut self, entry: u64) {
        self.header.set_e_entry(entry);
    }

    /// set ELF file type to ET_DYN for dynamic linking
    pub fn set_to_dynamic(&mut self) {
        self.header.set_dyn_type();
    }

    pub fn add_code_section(&mut self, code: CodeSection, vaddr: u64) {
        let size = code.get_size() as u64;
        let alignment = self.alignment as u64;
        let phdr = ProgramHeader::new_code_program_header(0, vaddr, size, size, alignment);
        self.add_segment_entry(phdr, code.into(), SegmentPlacement::Auto);
    }

    pub fn add_data_section(&mut self, data: DataSection, vaddr: u64) {
        let size = data.get_size() as u64;
        self.add_data_section_with_memory_size(data, vaddr, size);
    }

    pub(crate) fn add_data_section_with_memory_size(&mut self, data: DataSection, vaddr: u64, memory_size: u64) {
        let alignment = self.alignment as u64;
        let phdr = ProgramHeader::new_data_program_header(0, vaddr, data.get_size() as u64, memory_size, alignment);
        self.add_segment_entry(phdr, data.into(), SegmentPlacement::Auto);
    }

    /// add dynamic section to the ELF file
    pub fn add_dynamic_section(&mut self, segment_header: &ProgramHeader) {
        let phdr: ProgramHeader = segment_header.clone(); 
        self.add_segment_entry(phdr, vec![], SegmentPlacement::Fixed(segment_header.get_file_offset())); // this is necessary because to_bytes() requires program header entry MUST have a segment
    }

    /// add interpreter section to the ELF file
    pub fn add_interpreter_section(&mut self, segment_header:&ProgramHeader) {
        let phdr = segment_header.clone();
        self.add_segment_entry(phdr, vec![], SegmentPlacement::Fixed(segment_header.get_file_offset())); // this is necessary because to_bytes() requires program header entry MUST have a segment
    }

    /// add phdr section to the ELF file
    pub fn add_phdr_section(&mut self, segment_header:&ProgramHeader) {
        let phdr = segment_header.clone();
        self.add_segment_entry(phdr, vec![], SegmentPlacement::Fixed(segment_header.get_file_offset())); // this is necessary because to_bytes() requires program header entry MUST have a segment
    }

    /// add loadable segment to host phdr and elf header
    pub fn add_segment_for_phdr(&mut self, segment_header:&ProgramHeader) {
        let phdr = segment_header.clone();
        self.add_segment_entry(phdr, vec![], SegmentPlacement::Fixed(segment_header.get_file_offset())); // this is necessary because to_bytes() requires program header entry MUST have a segment
    }

    // Add read-only section to the ELF file
    pub fn add_read_only_section(&mut self, data: ReadOnlySection, vaddr: u64) {
        let size = data.get_size() as u64;
        let alignment = self.alignment as u64;
        let phdr = ProgramHeader::new_readonly_data_program_header(0, vaddr, size, size, alignment);
        self.add_segment_entry(phdr, data.into(), SegmentPlacement::Auto);
    }

    /// Add a note section to the ELF file
    pub fn add_note_section(&mut self, note: NoteSection, vaddr: u64) {
        let bytes = note.to_bytes();
        let size = bytes.len() as u64;
        let alignment = note.get_alignment().get_value() as u64;

        let phdr = ProgramHeader::new_note_program_header(vaddr, size, alignment);

        self.add_segment_entry(phdr, bytes, SegmentPlacement::Fixed(vaddr));
    }

    /// add bss section to the ELF file
    pub fn add_bss_section(&mut self, vaddr: u64, size: u64) {
        let alignment = self.alignment as u64;
        let phdr = ProgramHeader::new_bss_program_header(0, vaddr, size, alignment);        
        self.add_segment_entry(phdr, vec![], SegmentPlacement::Auto); // this is necessary because to_bytes() requires program header entry MUST have a segment
    }

    /// Calculate the next segment offset based on the current program headers and their sizes, 
    /// taking into account alignment and special segments like INTERP, DYNAMIC, and PHDR.
    fn next_segment_offset_with_headers(&self, headers: &[ProgramHeader]) -> u64 {
        let previous_segment_size = headers.iter()
            .map(|x| if x.is_interp_segment() || x.is_dynamic_segment() || x.is_phdr_segment() { 0 }
                                     else { self.round_up(x.get_file_size()) } )
            .sum::<u64>();

        // if there is a segement with zero offset, it means the elf header and phdr are already included
        // so we do not need to add their size again
        let contain_zero_offset = headers.iter().any(|x| x.get_file_offset() == 0);
        if contain_zero_offset {
            self.round_up(previous_segment_size)
        }
        else {
            let r = previous_segment_size + 
                    self.header.get_e_phoff() + 
                    ((headers.len() + 1) as u64 * ProgramHeader::SERIALIZED_SIZE as u64);
            
            self.round_up(r)
        }
    }

    /// layout program headers and return the layouted program headers, 
    /// this function will also update the file offset of each program header
    pub(crate) fn layout_program_headers(&self) -> Vec<ProgramHeader> {
        let mut layout = Vec::with_capacity(self.segment_entries.len());
        for entry in &self.segment_entries {
            let mut phdr = entry.header;
            let offset = match entry.placement {
                SegmentPlacement::Fixed(v) => v,
                SegmentPlacement::Auto => self.next_segment_offset_with_headers(&layout),
            };
            phdr.set_file_offset(offset);
            layout.push(phdr);
        }
        layout
    }

    /// Compute the exact file offset immediately following all serialized headers and segment payloads.
    pub(crate) fn serialized_segments_end(
        &self,
        headers: &[ProgramHeader],
        is_elf32: bool,
    ) -> Result<usize, String> {
        self.validate_layout(headers)?;
        let mut end = if is_elf32 {
            ELF32_HEADER_SIZE
                .checked_add(headers.len().checked_mul(ELF32_PROGRAM_HEADER_SIZE).ok_or("ELF32 phdr table overflow")?)
                .ok_or("ELF32 header end overflow")?
        } else {
            Elf64Header::SERIALIZED_SIZE
                .checked_add(
                    headers
                        .len()
                        .checked_mul(ProgramHeader::SERIALIZED_SIZE)
                        .ok_or("ELF64 phdr table overflow")?,
                )
                .ok_or("ELF64 header end overflow")?
        };
        for (header, entry) in headers.iter().zip(&self.segment_entries) {
            if entry.data.is_empty() {
                continue;
            }
            let offset = usize::try_from(header.get_file_offset())
                .map_err(|_| "ELF segment offset overflow".to_string())?;
            let seg_end = offset
                .checked_add(entry.data.len())
                .ok_or_else(|| "ELF segment end overflow".to_string())?;
            if seg_end > end {
                end = seg_end;
            }
        }
        Ok(end)
    }

    pub(crate) fn set_static_sections(
        &mut self,
        section_blob: Vec<u8>,
        section_headers: Vec<u8>,
        shoff: u64,
        shentsize: u16,
        shnum: u16,
        shstrndx: u16,
    ) {
        self.section = vec![section_blob];
        self.section_headers = section_headers;
        self.header.set_e_shoff(shoff);
        self.header.set_e_shentsize(shentsize);
        self.header.set_e_shnum(shnum);
        self.header.set_e_shstrndx(shstrndx);
    }

    /// Validate file-layout ranges for segments that emit bytes.
    fn validate_layout(&self, headers: &[ProgramHeader]) -> Result<(), String> {
        if headers.len() != self.segment_entries.len() {
            return Err(format!(
                "layout/header mismatch: headers={}, entries={}",
                headers.len(),
                self.segment_entries.len()
            ));
        }

        let mut ranges = Vec::new();
        for (index, (header, entry)) in headers.iter().zip(&self.segment_entries).enumerate() {
            if entry.data.is_empty() {
                continue;
            }

            let start = header.get_file_offset();
            let size = entry.data.len() as u64;
            let end = start
                .checked_add(size)
                .ok_or_else(|| format!("segment {} range overflow: start=0x{:X}, size=0x{:X}", index, start, size))?;

            ranges.push((index, start, end));
        }

        ranges.sort_by_key(|(_, start, _)| *start);
        for pair in ranges.windows(2) {
            let (left_idx, left_start, left_end) = pair[0];
            let (right_idx, right_start, right_end) = pair[1];
            if right_start < left_end {
                return Err(format!(
                    "segment overlap: #{} [0x{:X}, 0x{:X}) overlaps #{} [0x{:X}, 0x{:X})",
                    left_idx,
                    left_start,
                    left_end,
                    right_idx,
                    right_start,
                    right_end
                ));
            }
        }

        Ok(())
    }

    /// round up to alignment for a given value
    pub fn round_up(&self, value: u64) -> u64 {
        let r = value + self.alignment as u64 - 1;
        r - (r % self.alignment as u64)
    }

    /// Update ELF header fields based on current program headers, mainly header length 
    fn update_header(&mut self) {
        self.header.set_e_phnum(self.segment_entries.len() as u16);
    }

    /// get program header index for note segment, return None if not found
    pub fn get_note_segment_index(&self) -> Option<usize> {
        for (i, entry) in self.segment_entries.iter().enumerate() {
            if entry.header.is_note_segment() {
                return Some(i);
            }
        }
        None
    }

    /// serialize the ELFFile struct into a binary representation, 
    /// including the ELF header, program headers, and segment data
    pub fn to_bytes32(&self) -> Result<Vec<u8>, String> {
        if self.header.get_e_type() != 2 {
            return Err("ELF32 output supports static executables only".to_string());
        }
        let has_sections = !self.section_headers.is_empty() || !self.section.is_empty();
        if has_sections {
            let shnum = self.header.get_e_shnum() as usize;
            if shnum == 0
                || self.header.get_e_shentsize() != 40
                || self.section_headers.len() != shnum * 40
                || (self.header.get_e_shstrndx() as usize) >= shnum
            {
                return Err("ELF32 section header table metadata is inconsistent".to_string());
            }
        }
        let headers = self.layout_program_headers();
        self.validate_layout(&headers)?;
        let count = u16::try_from(headers.len()).map_err(|_| "Too many ELF32 segments")?;
        let table_end = ELF32_HEADER_SIZE + headers.len() * ELF32_PROGRAM_HEADER_SIZE;
        let narrow = |value: u64| u32::try_from(value).map_err(|_| format!("ELF32 field exceeds 32 bits: {value:#x}"));
        let mut bytes = vec![0u8; ELF32_HEADER_SIZE];
        bytes[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
        bytes[18..20].copy_from_slice(&243u16.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        bytes[24..28].copy_from_slice(&narrow(self.header.get_e_entry())?.to_le_bytes());
        bytes[28..32].copy_from_slice(&(ELF32_HEADER_SIZE as u32).to_le_bytes());
        bytes[36..40].copy_from_slice(&(self.header.get_e_flags() & 0x9).to_le_bytes());
        bytes[40..42].copy_from_slice(&(ELF32_HEADER_SIZE as u16).to_le_bytes());
        bytes[42..44].copy_from_slice(&(ELF32_PROGRAM_HEADER_SIZE as u16).to_le_bytes());
        bytes[44..46].copy_from_slice(&count.to_le_bytes());
        if has_sections {
            bytes[32..36].copy_from_slice(&narrow(self.header.get_e_shoff())?.to_le_bytes());
            bytes[46..48].copy_from_slice(&40u16.to_le_bytes());
            bytes[48..50].copy_from_slice(&self.header.get_e_shnum().to_le_bytes());
            bytes[50..52].copy_from_slice(&self.header.get_e_shstrndx().to_le_bytes());
        }
        for header in &headers {
            if !matches!(header.get_segment_type(), 1 | 4) {
                return Err("ELF32 dynamic/interpreter segments are unsupported".to_string());
            }
            if header.get_virtual_address().checked_add(header.get_memory_size())
                .filter(|end| *end <= 0x1_0000_0000).is_none() {
                return Err("ELF32 segment address range exceeds 32 bits".to_string());
            }
            for value in [
                header.get_segment_type() as u64, header.get_file_offset(),
                header.get_virtual_address(), header.get_physical_address(),
                header.get_file_size(), header.get_memory_size(),
                header.get_segment_flags() as u64, header.get_alignment(),
            ] {
                bytes.extend_from_slice(&narrow(value)?.to_le_bytes());
            }
        }
        for (header, entry) in headers.iter().zip(&self.segment_entries) {
            if entry.data.len() as u64 != header.get_file_size() {
                return Err("ELF32 segment bytes do not match its file size".to_string());
            }
            if entry.data.is_empty() { continue; }
            let offset = usize::try_from(header.get_file_offset()).map_err(|_| "ELF32 offset overflow")?;
            if offset < table_end { return Err("ELF32 segment overlaps its header table".to_string()); }
            let end = offset.checked_add(entry.data.len()).ok_or("ELF32 segment size overflow")?;
            if end > bytes.len() { bytes.resize(end, 0); }
            bytes[offset..end].copy_from_slice(&entry.data);
        }
        if has_sections {
            for data in &self.section {
                bytes.extend_from_slice(data);
            }
            if bytes.len() as u64 != self.header.get_e_shoff() {
                return Err("ELF32 section header offset does not match serialized section data end".to_string());
            }
            bytes.extend_from_slice(&self.section_headers);
        }
        Ok(bytes)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.try_to_bytes().expect("Invalid ELF segment layout")
    }

    pub fn try_to_bytes(&self) -> Result<Vec<u8>, String> {
        let program_headers = self.layout_program_headers();
        self.validate_layout(&program_headers)?;

        let mut bytes = Vec::new();
        
        // Serialize ELF header
        bytes.extend(self.header.to_bytes());

        // Serialize program headers
        for phdr in &program_headers {
            let header_bytes = phdr.to_bytes();
            bytes.extend(header_bytes);
        }

        // serialize note segment first if exists
        // because it is usually the first segment in ELF file
        let note_index = program_headers.iter().position(|phdr| phdr.is_note_segment());
        if let Some(index) = note_index {
            let entry = &self.segment_entries[index];
            let offset = program_headers[index].get_file_offset() as usize;
            
            // Pad with zeros if needed
            if bytes.len() < offset {
                bytes.resize(offset, 0);
            }
            
            // append the segment data
            if offset + entry.data.len() > bytes.len() {
                bytes.extend_from_slice(&entry.data);
            } else {
                return Err("ELF note segment would overwrite previously serialized bytes".to_string());
            }
        }

        // Serialize segment data with proper padding
        for (header, entry) in program_headers.iter().zip(&self.segment_entries) {
            if entry.data.is_empty() {
                continue; // Skip empty segments (e.g., BSS)
            }

            // skip note segment because it is already added
            if header.is_note_segment() {
                continue;
            }

            let offset = header.get_file_offset() as usize;
            
            // Pad with zeros if needed
            if bytes.len() < offset {
                bytes.resize(offset, 0);
            }
            
            // append the segment data
            if offset + entry.data.len() > bytes.len() {
                bytes.extend_from_slice(&entry.data);
            } else {
                return Err("ELF segment would overwrite previously serialized bytes".to_string());
            }
        }

        // add disk only data in section structure
        for data in self.section.clone().into_iter() {
            bytes.extend_from_slice(&data);
        }

        // add section headers
        bytes.extend(self.section_headers.clone());

        Ok(bytes)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, &'static str> {
        if data.len() < Elf64Header::SERIALIZED_SIZE {
            return Err("Data too small for ELF header");
        }

        let header = unsafe { &*(data.as_ptr() as *const ElfHeader) };
        header.validate()?;

        // Read program headers using correct ELF field names
        let mut program_headers = Vec::new();
        let ph_start = header.get_e_phoff() as usize;  // Program header table offset
        let ph_size = header.get_e_phentsize() as usize;  // Size of each program header
        let ph_count = header.get_e_phnum() as usize;  // Number of program headers
        let section_header_offset = header.get_e_shoff() as usize; // Section header table offset
        let section_header_size = header.get_e_shentsize() as usize; // Size of each section
        let section_header_count = header.get_e_shnum() as usize; // Number of section headers

        // Validate program header table bounds
        let ph_end = ph_start + (ph_size * ph_count);
        if ph_end > data.len() {
            return Err("Program header table exceeds file size");
        }

        // Parse each program header
        for i in 0..ph_count {
            let start = ph_start + (i * ph_size);
            let end = start + ph_size;
            let phdr = ProgramHeader::from_bytes(&data[start..end])?;
            program_headers.push(phdr);
        }

        // Read segment data
        let mut segments = Vec::with_capacity(ph_count);
        for phdr in &program_headers {
            let start = phdr.get_file_offset() as usize;
            let end = start + phdr.get_file_size() as usize;
            
            if end > data.len() {
                return Err("Segment data exceeds file size");
            }
            
            segments.push(data[start..end].to_vec());
        }

        let overall_alignment = program_headers[0].get_alignment() as u32;

        // read section headers
        let mut section_headers = Vec::default();
        if section_header_count > 0 {
            let sh_start = section_header_offset;
            let sh_size = section_header_size;
            let sh_count = section_header_count;

            // Validate section header table bounds
            let sh_end = sh_start + (sh_size * sh_count);
            if sh_end > data.len() {
                return Err("Section header table exceeds file size");
            }

            // Parse each section header
            section_headers = data[sh_start..sh_end].to_vec();
        }

        let section = Vec::new();

        Ok(ElfFile {
            header: *header,
            segment_entries: program_headers
                .into_iter()
                .zip(segments)
                .map(|(header, data)| SegmentEntry::new_fixed(header, data))
                .collect(),
            section,
            alignment : overall_alignment,
            section_headers,
        })
    }

    // Hex conversion functions
    pub fn to_hex(&self) -> String {
        bytes_to_hex(&self.to_bytes())
    }

    pub fn from_hex(hex: &str) -> Result<Self, &'static str> {
        let bytes = hex_to_bytes(hex)?;
        ElfFile::from_bytes(&bytes)
    }

    /// Save the ELF file to disk
    pub fn save(&self, filename: &str) -> Result<(), String> {
        let bytes = self.try_to_bytes()?;
        File::create(filename)
            .map_err(|e| format!("Failed to create file: {}", e))?
            .write_all(&bytes)
            .map_err(|e| format!("Failed to write data: {}", e))?;
        Ok(())
    }

    /// from markdown file to ELF file structure
    pub fn from_markdown_file(filename: &str) -> Result<Self, String> {
        let content = read_file_content(filename).map_err(|e| format!("Failed to read file: {}", e))?;
        let markdown = parser_lib::markdown_lang::markdown_pest::parse(&content).map_err(|e| format!("Failed to parse markdown: {:?}", e))?;
        
        // read elf header
        let code = markdown.get_codes_after_header("ELF Header");
        let bin_str = code.first().ok_or("Markdown ELF input has no ELF Header code block")?.get_code();
        let header = ElfHeader::deserialize_elf(bin_str)?;

        // read program headers
        let mut prog_headers = vec![];
        for item in markdown.get_codes_after_header("Program Headers") {
            let bin_str = item.get_code();
            let ph = ProgramHeader::from_hex(bin_str)?;
            prog_headers.push(ph);
        }

        // read segments
        let mut segments = vec![];
        for item in markdown.get_codes_after_header("Segments") {
            let bin_str = item.get_code();
            let data = hex_to_bytes(&bin_str)?;
            segments.push(data);
        }

        let elf_file = ElfFile::new_with_data(header, prog_headers, segments);
        Ok(elf_file)
    }

    pub fn save_md_file(&self, filename: &str) -> Result<(), String> {
        let md_str = self.to_markdown();
        File::create(filename)
            .map_err(|e| format!("Failed to create file: {}", e))?
            .write_all(md_str.as_bytes())
            .map_err(|e| format!("Failed to write data: {}", e))?;
        Ok(())
    }

    pub fn set_section_headers(&mut self, section_headers: Vec<u8>) {
        self.section_headers = section_headers;
    }
}

impl ShlAssign<&ElfSectionStructure> for ElfFile {
    fn shl_assign(&mut self, rhs: &ElfSectionStructure) {
        self.set_section_headers(rhs.get_section_header_bytes());
        self.section.push( rhs.get_section_bytes() );
        self.header <<= rhs;
    }
}