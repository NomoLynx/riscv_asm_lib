use core_utils::filesystem::*;
use parser_lib::csv::parse_csv_file;
use parser_lib::mermaid_flow::parse_flowchart_from_path;
use parser_lib::mermaid_state::parse_state_graph;
use pest::Parser;

use core_utils::debug::*;
use parser_lib::markdown_lang::*;
use pest::error::Error;
use pest::error::LineColLocation;
use crate::r5asm::asm_solution::CompileFileAction;
use crate::r5asm::foreign_data::csv_data::CSVData;
use crate::r5asm::foreign_data::flowchart_data::FlowchartAsm;
use crate::r5asm::foreign_data::*;
use crate::r5asm::state_machine_code::from_state1_to_asm;

use super::asm_error::AsmError;
use super::build_snippet_parameters::BuildSnippetParameters;
use super::register::Register;
use super::elf_section::*;
use super::asm_program::*;
use parser_lib::common::ParsingError;
use super::{asm_solution::ASMSolution, code_gen_config::CodeGenConfiguration, r5asm_pest::{R5AsmParser, Rule}};

fn pest_error_to_line<R: pest::RuleType>(err: &Error<R>) -> usize {
    match err.line_col {
        LineColLocation::Pos((line, _column)) => line,
        LineColLocation::Span((line, _column), _) => line,
    }
}

/// parse asm input string with default configuration, mainly for 
/// source code simulator, use 100 as base PC value for .text section
pub fn parse_asm_use_default_config(input:&str) -> Result<AsmProgram, AsmError> {
    let mut config = CodeGenConfiguration::default();
    let mut program = parse_asm(input, &mut config)?;

    // Same passes used by assembler build flow
    program.second_round(&mut config)?;
    program.third_round()?;

    // Apply virtual addresses with dynamic-structure awareness.
    program.update_virtual_address_for_parse(&mut config)?;

    Ok(program)
}

pub fn parse_asm(input:&str, config:&mut CodeGenConfiguration) -> Result<AsmProgram, AsmError> {
    let mut pairs = R5AsmParser::parse(Rule::asm_prog, input).map_err(|e| {
        let line = pest_error_to_line(&e) as u32;
        let err_str = format!("Assembler Parsing error: {e} @ {line}");
        error_string(err_str.clone());
        AsmError::GeneralError((file!(), line).into(), format!("error: {err_str}"))
    })?;

    if let Some(pair) = pairs.find(|n| n.as_str().len() == input.len()) {
        let _line_index_guard = super::instruction::push_active_line_index(input);
        let prog_r = AsmProgram::from_pair(&pair, config);
        match prog_r {
            Ok(prog) => {
                prog.validate_section_semantics()?;
                Ok(prog)
            }
            Err(_e) => {
                error_str("cannot get program from Rule::START");
                Err(AsmError::ParsingConversionError((file!(), line!()).into(), format!("cannot get program from Rule::START")) )
            }
        }
    }
    else {
        error_string(format!("Error: {} at {}", "does not catch all string", input.to_owned()));
        debug_string(format!("input: {}\r\nParsed: {:#?}", input, pairs));
        let count = pairs.count();
        debug_string(format!("Pairs count = {count}\r\n"));                
        Err(AsmError::ParsingConversionError((file!(), line!()).into(), format!("does not catch all string")) )
    }
}

const ASM_DATA_FILE_EXTENSION:&str = ".data.md";
const ASM_DATA_FOLDER_EXTENSION:&str = ".data";

const ASM_INI_FILE_EXTENSION:&str = ".ini";
const ASM_MERMAID_FILE_EXTENSION:&str = ".mermaid";
const ASM_MARKDOWN_FILE_EXTENSION:&str = ".md";
const ASM_MARKDOWN_FILE_EXTENSION2:&str = ".mkd";
const ASM_JSON_FILE_EXTENSION:&str = ".json";
const ASM_CSV_FILE_EXTENSION:&str = ".csv";

pub (crate) fn read_data_md(file_path:&str, recalcuate_file_name:bool) -> Result<String, ParsingError> {
    let data_file = if recalcuate_file_name { get_related_data_file(file_path).ok_or(ParsingError::NoFound((file!().to_string(), line!()).into(), "data file not found".to_string()))? }
                                            else { file_path.to_string() };
    let md_file = load_md_file(&data_file)?;
    let tables = md_file.get_tables();
    
    let mut r = Vec::default();
    r.push(".data".to_string());
    for table in tables {
        let inc_strings = md_table_to_asm_data_section(table, &md_file)?;
        let incs = inc_strings.join("\r\n");
        r.push(incs);
    }

    let rr = r.iter().fold(String::default(), |acc, s| { format!("{acc}{s}") });
    Ok(rr)
}

fn get_related_data_file(file_path:&str) -> Option<String> {
    let file_name = get_file_name_without_extension(file_path);
    let folder = get_file_containing_folder(file_path);
    match (folder, file_name) {
        (Some(folder), Some(file)) => {
            let extension = ASM_DATA_FILE_EXTENSION;
            let full_path = std::path::Path::new(&folder).join(format!("{file}{extension}"));
            if full_path.exists() {
                full_path.as_os_str().to_str().map(|x| x.to_string())
            }
            else {
                None
            }
        }
        _ => None
    }
}

pub fn get_additional_file_and_folder(file_path:&str) -> Option<(String, String)> {
    let separator = std::path::MAIN_SEPARATOR;
    let file_name_without_extension_option = get_file_name_without_extension(file_path);
    let containing_folder_option = get_file_containing_folder(file_path);
    match (file_name_without_extension_option, containing_folder_option) {
        (Some(file_name_without_extension), Some(containing_folder)) => {
            let file = format!("{file_name_without_extension}{ASM_DATA_FILE_EXTENSION}");
            let folder = format!("{containing_folder}{separator}{file_name_without_extension}{ASM_DATA_FOLDER_EXTENSION}{separator}");
            Some((folder, file))
        }
        _ => None,
    }
}

/// load an ASMSolution and CodeGenConfiguration from an ini/.rvsln manifest without building
pub fn load_asm_solution_from_ini(ini_file_path: &str) -> Result<(ASMSolution, CodeGenConfiguration), AsmError> {
    ASMSolution::form_init_file(ini_file_path)
}

/// build asm solution into an explicit output file path
pub fn build_asm_solution_to_file(
    asm_solution: &ASMSolution,
    config: &mut CodeGenConfiguration,
    output_file_name: &str,
) -> Result<(), AsmError> {
    if asm_solution.has_multiple_source_files() {
        let input = asm_solution.get_combined_source();
        let mut ast = parse_asm(&input, config)?;
        ast.second_round(config)?;
        ast.third_round()?;
        ast.link_to_bin(output_file_name, config)?;
    } else {
        build_asm(&asm_solution.get_main_file_name(), output_file_name, config)?;
    }

    output_string(format!("built asm file: {}", output_file_name));
    Ok(())
}

/// build asm solution which contains one or more source files plus optional data files
pub fn build_asm_solution(asm_solution:&ASMSolution, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
    let output_file_name = asm_solution.get_output_file_name_with_linker_config(config.get_linker_config());
    build_asm_solution_to_file(asm_solution, config, &output_file_name)
}

/// Build an assembly file or solution based on the input file.
/// If the input file is a single assembly source file, it will be built directly.
/// If the input file is an ini file, it will be used to build an ASMSolution.
pub fn build(file_path:&str) -> Result<(), AsmError> {
    let exe_extension = "elf";
    let extension = get_file_extension(file_path);
    match extension {
        Some("s") => {
            let mut config = CodeGenConfiguration::default();
            let output_file_name = replace_file_extension(file_path, exe_extension)
                                                .display()
                                                .to_string();
            build_asm(file_path, &output_file_name, &mut config)
        },
        Some("rvsln") => build_asm_solution_from_ini(file_path),
        _ => Err(AsmError::GeneralError(
            (file!(), line!()).into(),
            format!("unsupported file extension for '{}'", file_path),
        )),
    }
}

/// build asm directly from an ini file. The ini drives both ASMSolution and CodeGenConfiguration.
pub fn build_asm_solution_from_ini(ini_file_path:&str) -> Result<(), AsmError> {
    let (solution, mut config) = ASMSolution::form_init_file(ini_file_path)?;
    build_asm_solution(&solution, &mut config)
}

/// build asm from ini and write resulting elf to a requested output file name (or manifest default if empty).
pub fn build_asm_from_ini(ini_file_path:&str, output_file_name:&str) -> Result<(), AsmError> {
    let (solution, mut config) = ASMSolution::form_init_file(ini_file_path)?;
    if output_file_name.is_empty() {
        build_asm_solution(&solution, &mut config)
    } else {
        build_asm_solution_to_file(&solution, &mut config, output_file_name)
    }
}

/// Merge all JSON files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each JSON file.
/// Returns an AsmError if any JSON file cannot be parsed.
fn merge_json_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = get_files_in_folder(&folder, ASM_JSON_FILE_EXTENSION);
    for file in files {
        let data = json_file_to_asm_data_code(&file)
            .map_err(|_| AsmError::GeneralError((file!(), line!()).into(), format!("json file to asm code wrong")))?;
        input.push_str(& format!("{input}\r\n\r\n{data}"));
        let mut part1 = parse_asm(&data, config)?;
        part0.merge(&mut part1);
    }

    Ok(())
}

/// Merge all INI files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each INI file.
/// Returns an AsmError if any INI file cannot be parsed.
fn merge_ini_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = get_files_in_folder(&folder, ASM_INI_FILE_EXTENSION);
    for file in files {
        let data = ini_file_to_asm_data_code(&file)
            .map_err(|_| AsmError::GeneralError((file!(), line!()).into(), format!("ini file to asm code wrong")))?;
        input.push_str(& format!("{input}\r\n\r\n{data}"));
        let mut part1 = parse_asm(&data, config)?;
        part0.merge(&mut part1);
    }

    Ok(())
}

/// Merge all Markdown files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each Markdown file.
/// Returns an AsmError if any Markdown file cannot be read or parsed.
fn merge_markdown_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = get_files_in_folder(&folder, ASM_MARKDOWN_FILE_EXTENSION);
    for file in files.iter() {
        let data = read_data_md(file, false)
                .map_err(|x| AsmError::GeneralError((file!(), line!()).into(), format!("cannot read data md file {file}: {x:?}")))?;
        input.push_str(& format!("{input}\r\n\r\n{data}"));
        let mut part1 = parse_asm(&data, config)?;
        part0.merge(&mut part1);
    }

    Ok(())
}

fn merge_csv_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = get_files_in_folder(&folder, ASM_CSV_FILE_EXTENSION);
    for file in files.iter() {
        let csv_file = parse_csv_file(file)
                .map_err(|x| AsmError::GeneralError((file!(), line!()).into(), format!("cannot parse csv file {file}: {x:?}")))?;
        
        let mut data : CSVData = (get_file_name_without_extension(file).unwrap(), csv_file).into();
        let project_folder = get_file_containing_folder(file_path);
        if let Some(action) = config.find_file_action(project_folder.as_deref(), &file) {
            assert!(action.get_action().len() == 1);

            if let Some(compile_action) = action.get_action()
                                                            .get(0)
                                                            .and_then(|x| x.get_csv_data_type()) {
                data.set_data_type(compile_action.clone());
        
                let code = data.to_asm()
                            .map_err(|s| AsmError::GeneralError((file!(), line!()).into(), s) )?;
                input.push_str(& format!("{input}\r\n\r\n{code}"));
                let mut part1 = parse_asm(&code, config)?;
                part0.merge(&mut part1);
            }            
        }
    }

    Ok(())
}

/// build the asm file to get output file, file_path is the input file, output_file_name is the output file name
/// for general build, please use [`build_asm_solution`] instead, which will handle data file and data folder automatically
pub fn build_asm(file_path:&str, output_file_name:&str, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
    let mut ast = load_asm_source_inner(file_path, Some(output_file_name), config)?;
    build_asm_program(&mut ast, output_file_name, config)
}

/// Assemble and link a source program after all translation units have been combined.
pub fn build_asm_program(ast: &mut AsmProgram, output_file_name: &str, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    ast.second_round(config)?;
    ast.third_round()?;
    ast.link_to_bin(output_file_name, config)
}

/// Load a source and its real companion files without assigning final addresses.
pub fn load_asm_source(file_path: &str, config: &mut CodeGenConfiguration) -> Result<AsmProgram, AsmError> {
    load_asm_source_inner(file_path, None, config)
}

fn load_asm_source_inner(file_path: &str, output_file_name: Option<&str>, config: &mut CodeGenConfiguration) -> Result<AsmProgram, AsmError> {
    //check if has md data file or data folder
    let is_data_md_file_exist = if let Some((folder, file)) = get_additional_file_and_folder(file_path) {
            let containing_folder = get_file_containing_folder(file_path).unwrap();
            let data_file_exists = path_file_exists(&containing_folder, &file);
            let folder_exists = folder_exists(&folder);
            data_file_exists || folder_exists
        }
        else {
            false
        };

    let ast = if is_data_md_file_exist {
        let mut input = String::default();

        //merge the .md file
        let mut part0 = parse_asm(&read_file_to_string(file_path), config)?;

        if let Ok(data) = read_data_md(file_path, true) {
            input = format!("{}\r\n\r\n{}", read_file_to_string(file_path), data);
            
            let mut part1 = parse_asm(&data, config)?;
            part0.merge(&mut part1);
        }

        //merge markdown files in the data folder (date template will be handle later)
        merge_markdown_files(file_path, &mut input, &mut part0, config)?;

        // merge json files in the data folder
        merge_json_files(file_path, &mut input, &mut part0, config)?;

        //merge ini files in the data folder
        merge_ini_files(file_path, &mut input, &mut part0, config)?;

        // merge csv files in the data folder
        merge_csv_files(file_path, &mut input, &mut part0, config)?;

        // merge mermaid (1)state diagram and (2) diagram packet files 
        // as type template in the data folder
        let folder = get_additional_file_and_folder(file_path).unwrap().0;
        let files = get_files_in_folder(&folder, ASM_MERMAID_FILE_EXTENSION);
        let project_folder = get_file_containing_folder(file_path);
        for file in files {
            if let Some(file_action) = config.find_file_action(project_folder.as_deref(), &file) {
                let actions = file_action.get_action().as_slice();
                match actions {
                    [CompileFileAction::TreeArray] => {
                        // parse flowchart from file
                        let flowchart = parse_flowchart_from_path(&file)
                            .map_err(|_| AsmError::GeneralError((file!(), line!()).into(), format!("Failed to parse flowchart from file")))?;
                        let flow_asm = FlowchartAsm::from_flowchart(&flowchart)
                            .map_err(|_| AsmError::GeneralError((file!(), line!()).into(), format!("Failed to convert flowchart to flowchartAsm")))?;
                        let asm_code = flow_asm.to_asm_data_section_code(& config.into())?;
                        let mut part1 = parse_asm(&asm_code, config)?;
                        part0.merge(&mut part1);
                    }
                    _ => {
                        return Err(AsmError::GeneralError((file!(), line!()).into(), 
                            format!("Unsupported file action for file: {file_action:?}")));
                    }
                }
            }
            else {
                let file_content = read_file_content(&file)
                                            .map_err(|_| AsmError::IOError)?;
                if let Ok(state) = parse_state_graph(&file_content) {
                    let data = from_state1_to_asm(&state)?;
                    let mut part1 = parse_asm(&data, config)?;
                    part0.merge(&mut part1);
                }
                else if parser_lib::mermaid_packet::parse_str(&file_content).is_ok() {
                    let data = generate_equ_statements_from_packet(&file)
                        .map_err(|e| AsmError::GeneralError((file!(), line!()).into(), format!("packet file to asm code wrong: {e:?}")))?;
                    let data_str = format!(".data\r\n{}", data.join("\r\n"));
                    input = format!("{input}\r\n\r\n{}", data_str);
                    let mut part1 = parse_asm(&data_str, config)?;
                    part0.merge(&mut part1);
                }
            }
        }

        // merge mkd file in the data folder as type template
        let folder = get_additional_file_and_folder(file_path).unwrap().0;
        let files = get_files_in_folder(&folder, ASM_MARKDOWN_FILE_EXTENSION2);
        for file in files {
            let md_file = load_md_file(&file)
                                    .map_err(|x| AsmError::GeneralError((file!(), line!()).into(), format!("{x:?}")))?;
            let tables = md_file.get_tables();
            for table in tables {
                let data = get_equ_asm_statements_from_md_table(&table, &md_file, MDTableOffsetOrder::RowFirst)
                                                .map_err(|_| AsmError::GeneralError((file!(), line!()).into(), format!("mkd file to asm code wrong")))?;
                let data_str = format!(".data\r\n{}", data.join("\r\n"));
                input = format!("{input}\r\n\r\n{}", data_str);
                let mut part1 = parse_asm(&data_str, config)?;
                part0.merge(&mut part1);
            }
        }

        if let Some(output_file_name) = output_file_name {
            let temp_path = std::path::Path::new(output_file_name)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("temp.s");
            super::write_to_file(&temp_path.to_string_lossy(), &input)?;
        }

        part0
    }
    else {
            let input = read_file_to_string(file_path);
            parse_asm(input.as_str(), config)?
    };

    Ok(ast)
}

/// build asm snippet from input string, it will parse the input and generate binary code
#[cfg(test)]
mod tests {
    use std::path::Path;

use super::*;

    #[test]
    fn pest_error_to_line_reports_source_line_not_offset() {
        let err = R5AsmParser::parse(Rule::asm_prog, "\n\nfn efg {")
            .expect_err("input should fail to parse on line 3");

        assert_eq!(pest_error_to_line(&err), 3);
    }

    #[test]
    fn load_asm_solution_from_ini_sets_linker_config_and_sources() {
        let dir = std::env::temp_dir().join("r5asm_ini_test");
        let _ = std::fs::create_dir_all(&dir);

        let main_path = dir.join("main.s");
        let helper_path = dir.join("helper.s");
        let ini_path = dir.join("build.ini");

        std::fs::write(&main_path, ".text\naddi x1, x2, 1\n").unwrap();
        std::fs::write(&helper_path, ".text\naddi x3, x4, 2\n").unwrap();

        let ini = format!(
            "[asm]\nmain = main.s\nsource = helper.s\n\n[linker]\nvirtual_address_start = 0x81000000\nneeded_libs = libxyz.so, libfoo.so\n\n[codegen]\nreplace_pseudo_code = true\ngenerate_bin_and_code = false\nbuild_target = 8\n"
        );
        std::fs::write(&ini_path, ini).unwrap();

        let (solution, config) = ASMSolution::form_init_file(ini_path.to_str().unwrap()).unwrap();

        assert_eq!(solution.get_source_files().len(), 2);
        assert!(solution.get_combined_source().contains("addi x1, x2, 1"));
        assert!(solution.get_combined_source().contains("addi x3, x4, 2"));
        assert_eq!(config.get_linker_config().get_virutual_address_start(), 0x8100_0000);
        assert_eq!(config.get_linker_config().get_needed_libs(), &vec!["libxyz.so".to_string(), "libfoo.so".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_asm_rejects_instruction_inside_data_section() {
        let mut config = CodeGenConfiguration::default();
        let input = ".data\naddi x1, x2, 1\n";

        let result = parse_asm(input, &mut config);
        assert!(result.is_err(), "instruction in .data should fail semantic validation");

        match result {
            Err(AsmError::GeneralError(_, msg)) => {
                assert!(msg.contains("not allowed in .data section"), "unexpected error message: {msg}");
            }
            Err(other) => panic!("unexpected error type: {other:?}"),
            Ok(_) => panic!("expected semantic error for instruction in .data"),
        }
    }

    #[test]
    fn parse_half_precision_unit_tests() {
        let fixtures = [
            "bfloat16_support.s",
            "faddh.s",
            "fsubh.s",
            "fmulh.s",
            "fdivh.s",
            "fsqrth.s",
            "fmaddh.s",
            "fmsubh.s",
            "fnmsubh.s",
            "fnmaddh.s",
            "fsgnjh.s",
            "fsgnjnh.s",
            "fsgnjxh.s",
            "fminh.s",
            "fmaxh.s",
            "feqh.s",
            "flth.s",
            "fleh.s",
            "fhalf_support.s",
        ];

        for fixture in fixtures {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("test_code_data")
                .join("test_r5asm")
                .join("unit_tests")
                .join(fixture);
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
            let mut config = CodeGenConfiguration::default();

            parse_asm(&source, &mut config)
                .unwrap_or_else(|error| panic!("failed to parse {fixture}: {error:?}"));
        }
    }

    #[test]
    fn build_bfloat16_support_unit_test() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test_code_data")
            .join("test_r5asm")
            .join("unit_tests")
            .join("bfloat16_support.s");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read bfloat16 fixture: {error}",));

        let bytes = build_asm_snippet(
            &source,
            &BuildSnippetParameters::default(),
        )
        .expect("BFloat16 support fixture should build");

        let words = bytes
            .chunks_exact(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("4-byte instruction")))
            .collect::<Vec<_>>();

        assert!(
            words.contains(&0x448070d3),
            "missing FCVT.BF16.S encoding; words: {words:?}",
        );
        assert!(
            words.contains(&0x4060f153),
            "missing FCVT.S.BF16 encoding; words: {words:?}",
        );
    }

    #[test]
    fn parse_asm_rejects_data_directive_inside_text_section() {
        let mut config = CodeGenConfiguration::default();
        let input = ".text\n.word 1\n";

        let result = parse_asm(input, &mut config);
        assert!(result.is_err(), "data directive in .text should fail semantic validation");

        match result {
            Err(AsmError::GeneralError(_, msg)) => {
                assert!(msg.contains("not allowed in .text section"), "unexpected error message: {msg}");
            }
            Err(other) => panic!("unexpected error type: {other:?}"),
            Ok(_) => panic!("expected semantic error for .word in .text"),
        }
    }

    #[test]
    fn build_asm_solution_to_file_ignores_missing_manifest_output_folder() {
        let dir = std::env::temp_dir().join(format!("r5asm_explicit_out_{}", std::process::id()));
        let out_dir = dir.join("explicit_out");
        let _ = std::fs::create_dir_all(&out_dir);

        let main_path = dir.join("main.s");
        let ini_path = dir.join("test.rvsln");
        let out_elf = out_dir.join("custom.elf");

        std::fs::write(
            &main_path,
            ".text\n.globl _start\n_start:\naddi a0, zero, 42\naddi a7, zero, 93\necall\n",
        )
        .unwrap();
        std::fs::write(
            &ini_path,
            "[asm]\nmain = main.s\noutput_folder = ../../../../does_not_exist_dir\n[codegen]\nbuild_target = 8\n",
        )
        .unwrap();

        let (solution, mut config) = load_asm_solution_from_ini(ini_path.to_str().unwrap()).unwrap();
        build_asm_solution_to_file(&solution, &mut config, out_elf.to_str().unwrap())
            .expect("explicit output build should succeed without manifest output_folder");

        let bytes = std::fs::read(&out_elf).unwrap();
        assert_eq!(&bytes[..4], b"\x7fELF");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub fn build_asm_snippet(input:&str, parameters:&BuildSnippetParameters) -> Result<Vec<u8>, AsmError> {
    build_asm_snippet_with_compact(input, parameters, unsafe { super::OPTIMIZE_TO_COMPACT_CODE })
}

pub (crate) fn build_asm_snippet_with_compact(input:&str, parameters:&BuildSnippetParameters, optimize_compact:bool) -> Result<Vec<u8>, AsmError> {
    debug_str("Build asm snippet...");
    debug_string(format!("Parameters: {:?}", parameters));
    let mut config = CodeGenConfiguration::default();
    match parse_asm(input, &mut config) {
        Ok(mut ast) => {
            ast.second_round_with_compact(&mut config, optimize_compact)?;
            ast.third_round()?;

            let pc = parameters.get_pc().unwrap_or(0);
            ast.update_section(SectionType::Text, pc as usize);
            
            // add label to text section
            let mut txt_sections_mut = ast.get_txt_sections_mut();
            let text_section = txt_sections_mut.get_mut(0)
                                .ok_or(AsmError::CannotRetrieveValue((file!(), line!()).into()))?;
            for (label, offset) in parameters.get_u64_parameters() {
                text_section.append_label(offset as usize, &label);
            }
            
            ast.update_label_virtual_address(None)?;
            let regs = Register::new();
            let labels = ast.get_labels()?;

            // generate machine code for all txt sections
            let mut code_bin = Vec::default();         
            for section in ast.get_txt_sections() {
                for inc in section.get_instructions() {                
                    let machine_codes = ast.get_machine_code_list_for_target(inc, &regs, &labels, *config.get_build_target())?;
                    let bin = machine_codes.iter().map(|x| x.to_vec()).flatten().collect::<Vec<_>>();
                    code_bin.extend(bin);
                }
            }
            
            Ok(code_bin)
        }
        Err(e) => {
            error_string(format!("asm snippet build error: {e:?}"));
            Err(e)
        }
    }
}
