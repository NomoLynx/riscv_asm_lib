use std::sync::OnceLock;

use core_utils::filesystem::relative_to_str_option;
use crate::r5asm::asm_solution::FileAction;

use super::elf_section::NoteSection;
use super::linker_config::LinkerConfig;
use super::macro_instruction::{self, *};
use super::dynamic_structure::*;
use rust_macro::*;

pub (crate) type BuildTarget = u8;

#[derive(Debug, Clone, Accessors)]
pub struct CodeGenConfiguration {
    replace_pseudo_code : bool,
    generate_bin_and_code: bool,
    optimize_to_compact_code: bool,
    /// Pack the file bytes of later load segments in whole-program executables instead of
    /// keeping their addresses page aligned.
    pack_load_segments: bool,
    build_target : BuildTarget,
    linker_config : LinkerConfig,
    note_section : NoteSection,
    marco_instruction_archive : MacroInstructionHashMap,
    external_function_versions: ExternalFunctionVersions,
    file_actions: Vec<FileAction>,
}

impl CodeGenConfiguration {
    pub fn new(replace_pseudo_code:bool) -> Self {
        let mut r = Self::default();
        r.set_replace_pseudo_code(replace_pseudo_code);
        r
    }

    /// set generate bin and code to false
    pub fn reset_generate_bin_and_code(&mut self) {
        self.set_generate_bin_and_code(false);
    }

    /// set replace pseudo code to true
    pub fn reset_replace_pseudo_code(&mut self) {
        self.set_replace_pseudo_code(true);
    }

    pub fn find_file_action(&self, project_folder: Option<&str>, file: &str) -> Option<&FileAction> {
        let file_relative = relative_to_str_option(project_folder, file);
        if let Some(file_relative) = file_relative {
            for action in &self.file_actions {
                if action.matches(&file_relative) {
                    return Some(action);
                }
            }
        }        
        
        None
    }

    pub fn get_marco_instruction_archive_mut(&mut self) -> &mut MacroInstructionHashMap {
        &mut self.marco_instruction_archive
    }

    pub fn get_linker_config_mut(&mut self) -> &mut LinkerConfig {
        &mut self.linker_config
    }

    /// Get all external function versions, including those from the configuration 
    /// and the linker config.
    pub fn get_all_external_function_versions(&self) -> ExternalFunctionVersions {
        let mut result = ExternalFunctionVersions::new();
        
        // items from config
        result.merge(self.get_external_function_versions());

        // items from linker config
        for item in self.get_linker_config().get_external_file_functions() {
            result.merge(item.get_external_functions())
        }

        result
    }

    /// Get the XLEN (register width) from the linker configuration.
    pub fn get_xlen(&self) -> u8 {
        self.linker_config.get_xlen()
    }
}

impl Default for CodeGenConfiguration {
    /// create a new CodeGenConfiguration with default values
    /// replace_pseudo_code is true
    /// generate_bin_and_code is false
    fn default() -> Self {
        // Parsed once per process: every instruction of every macro expansion builds a
        // default configuration, so re-parsing the table here made macro-heavy input slow.
        static MACRO_ARCHIVE: OnceLock<MacroInstructionHashMap> = OnceLock::new();
        let marco_instruction_archive = MACRO_ARCHIVE.get_or_init(|| {
            let macro_instrution_md_content = include_str!("macro_instruction/macro_instruction.md");
            macro_instruction::parse_macro_instructions(macro_instrution_md_content).unwrap_or_default()
        }).clone();
        let mut r = Self { 
            replace_pseudo_code: true, 
            generate_bin_and_code : false, 
            optimize_to_compact_code: unsafe { super::OPTIMIZE_TO_COMPACT_CODE },
            pack_load_segments: unsafe { super::PACK_LOAD_SEGMENTS },
            build_target : 8, 
            note_section : NoteSection::new_tspt(),
            linker_config : LinkerConfig::default(),
            marco_instruction_archive,
            external_function_versions: ExternalFunctionVersions::default(),
            file_actions: Vec::new(),
        };

        r.reset_replace_pseudo_code();
        r.reset_generate_bin_and_code();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_macro_tables_are_independent_copies() {
        let mut first = CodeGenConfiguration::default();
        assert!(first.get_marco_instruction_archive_mut().0.remove("push64").is_some());
        let mut second = CodeGenConfiguration::default();
        assert!(second.get_marco_instruction_archive_mut().0.contains_key("push64"));
    }
}