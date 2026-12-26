use super::super::{bytes_to_hex, code_section::CodeSection, data_section::DataSection};
use super::super::elf_file::{ElfFile, ELF32_HEADER_SIZE, ELF32_PROGRAM_HEADER_SIZE};
use super::super::super::elf_section::NoteSection;
use super::super::*;
use super::super::super::elf_section::*;

pub trait ToMarkdown {
    fn to_markdown(&self) -> String;
}

impl ToMarkdown for DataSection {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Data Section\n\n");
        r.push_str(& format!("```bin\n{}\n```", self.to_hex()));
        r.push_str("\n");
        r
    }
    
}

impl ToMarkdown for Vec<DataSection> {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Data Section\n\n");
        for (i, section) in self.iter().enumerate() {
            r.push_str(& format!("```bin\n{}\n```", section.to_hex()));
            if i < self.len() - 1 {
                r.push_str("\n");
            }
        }
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for CodeSection {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Text Section\n\n");
        r.push_str(& format!("```bin\n{}\n```", self.to_hex()));
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for Vec<CodeSection> {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Text Section\n\n");
        for (i, section) in self.iter().enumerate() {
            r.push_str(& format!("```bin\n{}\n```", section.to_hex()));
            if i < self.len() - 1 {
                r.push_str("\n\n");
            }
        }
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for Elf64Header {
    fn to_markdown(&self) -> String {
        let mut r = format!("## ELF Header\n\n");
        r.push_str(& format!("```bin\n{}\n```", self.to_hex()));
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for ProgramHeader {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Program Header\n\n");
        r.push_str(& format!("```bin\n{}\n```", self.to_hex()));
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for Vec<ProgramHeader> {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Program Headers\n\n");
        for (i, header) in self.iter().enumerate() {
            r.push_str(& format!("```bin\n{}\n```", header.to_hex()));
            if i < self.len() - 1 {
                r.push_str("\n\n");
            }
        }

        r.push_str("\n");
        r
    }
}

impl ToMarkdown for NoteSection {
    fn to_markdown(&self) -> String {
        let mut r = format!("## Note Section\n\n");
        r.push_str(& format!("```bin\n{}\n```", self.to_hex()));
        r.push_str("\n");
        r
    }
}

impl ToMarkdown for Vec<u8> {
    fn to_markdown(&self) -> String {
        bin_block(self)
    }
}

fn bin_block(bytes: &[u8]) -> String {
    format!("```bin\n{}\n```\n", bytes_to_hex(bytes))
}

impl ElfFile {
    pub(crate) fn to_elf32_markdown(&self, bytes: &[u8]) -> String {
        // Use the serialized ELF32 headers, not the ELF64 in-memory model.
        let (header, rest) = bytes.split_at(ELF32_HEADER_SIZE);
        let headers = &rest[..self.segment_entries.len() * ELF32_PROGRAM_HEADER_SIZE];
        let mut report = String::from("# ELF file\n\n## ELF Header\n\n");
        report.push_str(&bin_block(header));
        report.push_str("\n## Program Headers\n\n");
        for header in headers.chunks_exact(ELF32_PROGRAM_HEADER_SIZE) {
            report.push_str(&bin_block(header));
            report.push('\n');
        }
        self.append_markdown_segments(&mut report);
        report
    }

    fn append_markdown_segments(&self, report: &mut String) {
        report.push_str("## Segments\n\n");
        for entry in &self.segment_entries {
            report.push_str(&bin_block(&entry.data));
            report.push('\n');
        }
    }
}

impl ToMarkdown for ElfFile {
    fn to_markdown(&self) -> String {
        let mut r = format!("# ELF file\n");
        r.push_str("\n");

        //serialize elf header
        r.push_str(& self.header.to_markdown());
        r.push_str("\n");

        // serialize program header
        r.push_str(& self.program_headers().to_markdown());
        r.push_str("\n");

        self.append_markdown_segments(&mut r);
        r
    }
}