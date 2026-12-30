use core_utils::filesystem::*;
use core_utils::diagnostics::{current_reporter, run_stage, Reporter};
use parser_lib::csv::parse_csv_file;
use parser_lib::mermaid_flow::parse_flowchart_from_path;
use parser_lib::mermaid_type::*;
use pest::Parser;

use core_utils::debug::*;
use parser_lib::markdown_lang::*;
use pest::error::InputLocation;
use crate::r5asm::asm_solution::CompileFileAction;
use crate::r5asm::foreign_data::csv_data::CSVData;
use crate::r5asm::foreign_data::flowchart_data::FlowchartAsm;
use crate::r5asm::foreign_data::packet_data::get_offsets_from_packet_section;
use crate::r5asm::foreign_data::sequence_data::*;
use crate::r5asm::foreign_data::*;
use crate::r5asm::state_machine_code::from_state1_to_asm;

use super::asm_error::AsmError;
use super::diagnostics::{self, BuildOutcome, ReportOptions};
use super::build_snippet_parameters::BuildSnippetParameters;
use super::register::Register;
use super::elf_section::*;
use super::asm_program::*;
use parser_lib::common::ParsingError;
use super::{asm_solution::ASMSolution, code_gen_config::CodeGenConfiguration, r5asm_pest::{R5AsmParser, Rule}};

fn pest_error_to_line<R: pest::RuleType>(error: &pest::error::Error<R>) -> usize {
    match error.line_col {
        pest::error::LineColLocation::Pos((line, _)) |
        pest::error::LineColLocation::Span((line, _), _) => line,
    }
}

/// parse asm input string with default configuration, mainly for 
/// source code simulator, use 100 as base PC value for .text section
pub fn parse_asm_use_default_config(input:&str) -> Result<AsmProgram, AsmError> {
    diagnostics::legacy(|| parse_asm_use_default_config_inner(input))
}

fn parse_asm_use_default_config_inner(input:&str) -> Result<AsmProgram, AsmError> {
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
    diagnostics::legacy(|| diagnostics::with_source("<memory>", input, None, || {
        diagnostics::phase("parse", || run_stage("asm.parse", || {
            if let Some(expansion) = super::gnu_macros::expand(input)? {
                diagnostics::with_expanded_source(input, &expansion.text, expansion.chunks,
                    || parse_asm_inner(&expansion.text, config, true))
            } else {
                parse_asm_inner(input, config, false)
            }
        }))
    }))
}

pub fn parse_asm_with_report(input: &str, config: &mut CodeGenConfiguration, options: &ReportOptions) -> BuildOutcome<AsmProgram> {
    diagnostics::with_report(options, || parse_asm(input, config))
}

fn parse_asm_inner(input:&str, config:&mut CodeGenConfiguration, expanded: bool) -> Result<AsmProgram, AsmError> {
    let mut pairs = match R5AsmParser::parse(Rule::asm_prog, input) {
        Ok(pairs) => pairs,
        Err(error) => {
            let (start, end) = match error.location {
                InputLocation::Pos(position) => (position, position),
                InputLocation::Span((start, end)) => (start, end),
            };
            let source = diagnostics::source_span(input, start, end)?;
            let line = source.as_ref().filter(|_| expanded)
                .map_or_else(|| pest_error_to_line(&error), |source| source.start.line);
            diagnostics::note_failure("ASM_PARSE", &format!("assembly syntax error: {:?}", error.variant), source, None);
            return Err(AsmError::GeneralError((file!(), line!()).into(), format!("Assembler parsing error: {error} @ {line}")));
        }
    };

    if let Some(pair) = pairs.find(|n| n.as_str().len() == input.len()) {
        let _line_index_guard = super::instruction::push_active_line_index(input);
        let prog_r = AsmProgram::from_pair(&pair, config);
        match prog_r {
            Ok(prog) => {
                prog.validate_section_semantics()?;
                Ok(prog)
            }
            Err(error) => Err(error),
        }
    }
    else {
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
    diagnostics::legacy(|| diagnostics::phase("manifest", || ASMSolution::form_init_file(ini_file_path)))
}

/// build asm solution into an explicit output file path
pub fn build_asm_solution_to_file(
    asm_solution: &ASMSolution,
    config: &mut CodeGenConfiguration,
    output_file_name: &str,
) -> Result<(), AsmError> {
    diagnostics::legacy(|| build_asm_solution_to_file_inner(asm_solution, config, output_file_name))
}

pub fn build_asm_solution_to_file_with_report(
    solution: &ASMSolution, config: &mut CodeGenConfiguration, output: &str, options: &ReportOptions,
) -> BuildOutcome<()> {
    diagnostics::with_report(options, || build_asm_solution_to_file(solution, config, output))
}

fn build_asm_solution_to_file_inner(
    asm_solution: &ASMSolution, config: &mut CodeGenConfiguration, output_file_name: &str,
) -> Result<(), AsmError> {
    diagnostics::metadata(config, Some(output_file_name));
    run_stage("asm.build_solution", || {
        if asm_solution.has_multiple_source_files() {
            let input = asm_solution.get_combined_source();
            let mut ast = diagnostics::with_sources(&asm_solution.source_units(), &input, || parse_asm(&input, config))?;
            assemble_program_to_file(&mut ast, output_file_name, config)?;
        } else {
            build_asm(&asm_solution.get_main_file_name(), output_file_name, config)?;
        }
        output_string(format!("built asm file: {}", output_file_name));
        Ok::<_, AsmError>(())
    }).map_err(|error| error.with_context(format!(
        "Cannot build assembly solution '{}' to '{output_file_name}'",
        asm_solution.get_main_file_name(),
    )))
}

/// Build to an explicit output using a compilation reporter. The caller publishes errors.
pub fn build_asm_solution_to_file_with_reporter(
    asm_solution: &ASMSolution,
    config: &mut CodeGenConfiguration,
    output_file_name: &str,
    reporter: &Reporter,
) -> Result<(), AsmError> {
    let _entered = reporter.enter();
    build_asm_solution_to_file(asm_solution, config, output_file_name)
}

/// build asm solution which contains one or more source files plus optional data files
pub fn build_asm_solution(asm_solution:&ASMSolution, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
    let output_file_name = asm_solution.get_output_file_name_with_linker_config(config.get_linker_config());
    build_asm_solution_to_file(asm_solution, config, &output_file_name)
}

/// Build a solution using a compilation reporter without changing legacy logging configuration.
pub fn build_asm_solution_with_reporter(
    asm_solution: &ASMSolution,
    config: &mut CodeGenConfiguration,
    reporter: &Reporter,
) -> Result<(), AsmError> {
    let _entered = reporter.enter();
    build_asm_solution(asm_solution, config)
}

fn assemble_program_to_file(
    ast: &mut AsmProgram,
    output_file_name: &str,
    config: &mut CodeGenConfiguration,
) -> Result<(), AsmError> {
    run_stage("asm.rounds.second", || ast.second_round(config))?;
    if config.get_linker_config().layout().is_none() {
        run_stage("asm.rounds.third", || ast.third_round())?;
    }
    run_stage("asm.link", || ast.link_to_bin(output_file_name, config))?;
    if let Some(reporter) = current_reporter() {
        reporter.artifact("elf", output_file_name);
    }
    Ok(())
}

/// Build an assembly file or solution based on the input file.
/// If the input file is a single assembly source file, it will be built directly.
/// If the input file is an ini file, it will be used to build an ASMSolution.
pub fn build(file_path:&str) -> Result<(), AsmError> {
    diagnostics::legacy(|| build_inner(file_path))
}

pub fn build_with_report(file_path: &str, options: &ReportOptions) -> BuildOutcome<()> {
    diagnostics::with_report(options, || build(file_path))
}

fn build_inner(file_path:&str) -> Result<(), AsmError> {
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
    diagnostics::legacy(|| {
        let (solution, mut config) = load_asm_solution_from_ini(ini_file_path)?;
        build_asm_solution(&solution, &mut config)
    })
}

/// build asm from ini and write resulting elf to a requested output file name (or manifest default if empty).
pub fn build_asm_from_ini(ini_file_path:&str, output_file_name:&str) -> Result<(), AsmError> {
    diagnostics::legacy(|| {
        let (solution, mut config) = load_asm_solution_from_ini(ini_file_path)?;
        if output_file_name.is_empty() {
            build_asm_solution(&solution, &mut config)
        } else {
            build_asm_solution_to_file(&solution, &mut config, output_file_name)
        }
    })
}

pub fn build_asm_from_ini_with_report(path: &str, output: &str, options: &ReportOptions) -> BuildOutcome<()> {
    diagnostics::with_report(options, || build_asm_from_ini(path, output))
}

fn merge_companion(
    file: &str, input: &mut String, program: &mut AsmProgram, config: &mut CodeGenConfiguration,
    convert: impl FnOnce(&mut CodeGenConfiguration, &str) -> Result<String, AsmError>,
) -> Result<(), AsmError> {
    let original = diagnostics::read_source(file)?;
    diagnostics::with_source(file, &original, None, || diagnostics::phase("companion", || {
        let origin = diagnostics::source_span(&original, 0, original.len())?;
        let data = convert(config, &original).map_err(|error| {
            diagnostics::note_failure("ASM_COMPANION", "companion conversion failed", origin.clone(), Some(error.get_error_message()));
            error
        })?;
        if !data.is_empty() {
            let parse_result = diagnostics::with_source(&format!("{file} [generated]"), &data, origin, || parse_asm(&data, config));
            if let Ok(mut part) = parse_result {
                program.merge(&mut part);
                input.push_str("\r\n\r\n");
                input.push_str(&data);
            }
            else {
                let err = parse_result.err().unwrap();
                error_string(format!("error: {:?}", err));
                return Err(err);
            }
        }
        Ok(())
    }))
}

fn optional_companion(path: &std::path::Path, directory: bool) -> Result<bool, AsmError> {
    if let Some(context) = core_utils::diagnostics::current_context() {
        context.redact_path(&path.to_string_lossy());
    }
    match std::fs::metadata(path) {
        Ok(metadata) if (directory && metadata.is_dir()) || (!directory && metadata.is_file()) => Ok(true),
        Ok(_) => {
            let expected = if directory { "directory" } else { "file" };
            let message = format!("companion path must be a {expected}");
            diagnostics::note_failure("ASM_COMPANION", &message, None, Some(format!("{} is not a {expected}", path.display())));
            Err(AsmError::GeneralError((file!(), line!()).into(), format!("{message}: {}", path.display())))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(diagnostics::io_error("inspect companion", &path.to_string_lossy(), error)),
    }
}

fn companion_state(file_path: &str) -> Result<(Option<String>, bool), AsmError> {
    diagnostics::phase("discover_companions", || {
        let Some((folder, name)) = get_additional_file_and_folder(file_path) else {
            return Ok((None, false));
        };
        let file = std::path::Path::new(file_path).with_file_name(name);
        let file_exists = optional_companion(&file, false)?;
        let folder: std::path::PathBuf = std::path::Path::new(&folder).components().collect();
        let folder_exists = optional_companion(&folder, true)?;
        Ok((file_exists.then(|| file.to_string_lossy().to_string()), folder_exists))
    })
}

fn companion_files(folder: &str, extension: &str) -> Result<Vec<String>, AsmError> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(diagnostics::io_error("read companion directory", folder, error)),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| diagnostics::io_error("read companion directory entry", folder, error))?;
        let path = entry.path();
        if path.extension().is_some_and(|value| value == extension.trim_start_matches('.')) {
            let metadata = path.metadata().map_err(|error| diagnostics::io_error("inspect companion entry", &path.to_string_lossy(), error))?;
            if metadata.is_file() {
                let name = path.to_str().ok_or_else(|| diagnostics::io_error("read companion path", &path.to_string_lossy(),
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "companion path is not UTF-8")))?;
                files.push(name.to_string());
            }
        }
    }
    Ok(files)
}

/// Merge all JSON files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each JSON file.
/// Returns an AsmError if any JSON file cannot be parsed.
fn merge_json_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = companion_files(&folder, ASM_JSON_FILE_EXTENSION)?;
    for file in files {
        merge_companion(&file, input, part0, config, |_, _| {
            json_file_to_asm_data_code(&file)
                .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("JSON companion: {error:?}")))
        })?;
    }

    Ok(())
}

/// Merge all INI files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each INI file.
/// Returns an AsmError if any INI file cannot be parsed.
fn merge_ini_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = companion_files(&folder, ASM_INI_FILE_EXTENSION)?;
    for file in files {
        merge_companion(&file, input, part0, config, |_, _| {
            ini_file_to_asm_data_code(&file)
                .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("INI companion: {error:?}")))
        })?;
    }

    Ok(())
}

/// Merge all Markdown files in the additional folder for the given file path into the input string and part0 AsmProgram.
/// Updates the input string and part0 with the parsed data from each Markdown file.
/// Returns an AsmError if any Markdown file cannot be read or parsed.
fn merge_markdown_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = companion_files(&folder, ASM_MARKDOWN_FILE_EXTENSION)?;
    for file in files.iter() {
        merge_companion(file, input, part0, config, |_, _| {
            read_data_md(file, false)
                .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("Markdown companion: {error:?}")))
        })?;
    }

    Ok(())
}

fn merge_csv_files(file_path:&str, input: &mut String, part0: &mut AsmProgram, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    let folder = get_additional_file_and_folder(file_path).unwrap().0;
    let files = companion_files(&folder, ASM_CSV_FILE_EXTENSION)?;
    for file in files.iter() {
        merge_companion(file, input, part0, config, |config, _| {
        let csv_file = parse_csv_file(file)
                .map_err(|x| AsmError::GeneralError((file!(), line!()).into(), format!("cannot parse csv file {file}: {x:?}")))?;
        
        let mut data : CSVData = (get_file_name_without_extension(file).unwrap(), csv_file).into();
        let project_folder = get_file_containing_folder(file_path);
        if let Some(action) = config.find_file_action(project_folder.as_deref(), &file) {
            if action.get_action().len() != 1 {
                return Err(AsmError::GeneralError((file!(), line!()).into(), format!("CSV companion '{file}' requires exactly one file action")));
            }

            if let Some(compile_action) = action.get_action()
                                                            .get(0)
                                                            .and_then(|x| x.get_csv_data_type()) {
                data.set_data_type(compile_action.clone());
        
                let code = data.to_asm()
                            .map_err(|s| AsmError::GeneralError((file!(), line!()).into(), s) )?;
                return Ok(code);
            }            
        }
        warn_string(format!("CSV companion '{file}' has no CSV file action; no data generated"));
        Ok(String::new())
        })?;
    }

    Ok(())
}

/// build the asm file to get output file, file_path is the input file, output_file_name is the output file name
/// for general build, please use [`build_asm_solution`] instead, which will handle data file and data folder automatically
pub fn build_asm(file_path:&str, output_file_name:&str, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
    diagnostics::legacy(|| build_asm_inner(file_path, output_file_name, config))
}

pub fn build_asm_with_report(
    file_path: &str, output: &str, config: &mut CodeGenConfiguration, options: &ReportOptions,
) -> BuildOutcome<()> {
    diagnostics::with_report(options, || build_asm(file_path, output, config))
}

fn build_asm_inner(file_path:&str, output_file_name:&str, config:&mut CodeGenConfiguration) -> Result<(), AsmError> {
    diagnostics::metadata(config, Some(output_file_name));
    run_stage("asm.build", || {
        let (mut ast, _) = load_asm_source_inner(file_path, Some(output_file_name), config)?;
        build_asm_program(&mut ast, output_file_name, config)
    })
        .map_err(|error| error.with_context(format!(
            "Cannot assemble '{file_path}' to '{output_file_name}'",
        )))
}

/// Build an assembly file using a compilation reporter. Errors are returned, not published.
pub fn build_asm_with_reporter(
    file_path: &str,
    output_file_name: &str,
    config: &mut CodeGenConfiguration,
    reporter: &Reporter,
) -> Result<(), AsmError> {
    let _entered = reporter.enter();
    build_asm(file_path, output_file_name, config)
}

/// Assemble and link a source program after all translation units have been combined.
pub fn build_asm_program(ast: &mut AsmProgram, output_file_name: &str, config: &mut CodeGenConfiguration) -> Result<(), AsmError> {
    assemble_program_to_file(ast, output_file_name, config)
}

/// Load a source and its real companion files without assigning final addresses.
pub fn load_asm_source(file_path: &str, config: &mut CodeGenConfiguration) -> Result<AsmProgram, AsmError> {
    load_asm_source_inner(file_path, None, config).map(|(program, _)| program)
}

/// Return the authored assembly followed by raw companion expansions, before
/// pseudo-instructions lose their original spelling or relocation metadata.
pub fn load_asm_source_text(file_path: &str, config: &mut CodeGenConfiguration) -> Result<String, AsmError> {
    diagnostics::legacy(|| load_asm_source_inner(file_path, None, config).map(|(_, text)| text))
}

fn load_asm_source_inner(file_path: &str, output_file_name: Option<&str>, config: &mut CodeGenConfiguration) -> Result<(AsmProgram, String), AsmError> {
    diagnostics::metadata(config, output_file_name);
    let source = run_stage("asm.read", || {
        diagnostics::phase("load", || {
            std::fs::read_to_string(file_path)
                .map_err(|error| diagnostics::io_error("read assembly", file_path, error))
        })
    })?;
    let (data_file, data_folder_exists) = companion_state(file_path)?;
    let (ast, text) = if data_file.is_some() || data_folder_exists {
        let mut input = source.clone();
        let mut part0 = diagnostics::with_source(file_path, &source, None, || parse_asm(&source, config))?;

        if let Some(data_path) = data_file {
            merge_companion(&data_path, &mut input, &mut part0, config, |_, _| {
                read_data_md(&data_path, false).map_err(|error| {
                    AsmError::GeneralError((file!(), line!()).into(),
                        format!("Cannot read assembly data '{data_path}': {error:?}"))
                })
            })?;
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
        let files = companion_files(&folder, ASM_MERMAID_FILE_EXTENSION)?;
        let project_folder = get_file_containing_folder(file_path);
        for file in files {
            merge_companion(&file, &mut input, &mut part0, config, |config, file_content| {
            if let Some(file_action) = config.find_file_action(project_folder.as_deref(), &file) {
                let actions = file_action.get_action().as_slice();
                match actions {
                    [CompileFileAction::TreeArray] => {
                        // parse flowchart from file
                        let flowchart = parse_flowchart_from_path(&file)
                            .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("Failed to parse flowchart: {error:?}")))?;
                        let flow_asm = FlowchartAsm::from_flowchart(&flowchart)
                            .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("Failed to convert flowchart: {error:?}")))?;
                        flow_asm.to_asm_data_section_code(& config.into())
                    }
                    _ => {
                        Err(AsmError::GeneralError((file!(), line!()).into(),
                            format!("Unsupported file action for file: {file_action:?}")))
                    }
                }
            }
            else {
                let mermaid_type = MermaidType::get_mermaid_type_from_string_content(file_content);
                match mermaid_type {
                    Some(MermaidType::State(state)) => from_state1_to_asm(&state),
                    Some(MermaidType::Sequence(seq)) => Ok(get_seqdata_from_diagram(&seq, &file)),
                    Some(MermaidType::Packet(packet)) => Ok(format!(".data\n{}", get_offsets_from_packet_section(&packet))),
                    _ => Err(AsmError::GeneralError((file!(), line!()).into(), format!("Unsupported Mermaid type for file: {file:?}"))),
                }
            }
            })?;
        }

        // merge mkd file in the data folder as type template
        let folder = get_additional_file_and_folder(file_path).unwrap().0;
        let files = companion_files(&folder, ASM_MARKDOWN_FILE_EXTENSION2)?;
        for file in files {
            merge_companion(&file, &mut input, &mut part0, config, |_, _| {
            let md_file = load_md_file(&file)
                                    .map_err(|x| AsmError::GeneralError((file!(), line!()).into(), format!("Cannot load Markdown data '{file}': {x:?}")))?;
            let tables = md_file.get_tables();
            let mut parts = Vec::new();
            for table in tables {
                let data = get_equ_asm_statements_from_md_table(&table, &md_file, MDTableOffsetOrder::RowFirst)
                    .map_err(|error| AsmError::GeneralError((file!(), line!()).into(), format!("Markdown layout companion: {error:?}")))?;
                parts.push(format!(".data\r\n{}", data.join("\r\n")));
            }
            Ok(parts.join("\r\n"))
            })?;
        }

            diagnostics::artifact("expanded.s", || input.as_bytes().to_vec());

            (part0, input)
    }
    else {
            let program = diagnostics::with_source(file_path, &source, None, || parse_asm(&source, config))?;
            (program, source)
    };

    Ok((ast, text))
}

/// build asm snippet from input string, it will parse the input and generate binary code
#[cfg(test)]
mod tests {
    use std::path::Path;

use super::*;
    use core_utils::diagnostics::{CompilationMetadata, CompilationSession, Outcome, ReportingOptions};
    use crate::r5asm::asm_solution::FileObject;

    struct ReportingDirectory(std::path::PathBuf);

    impl ReportingDirectory {
        fn new(name: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!(
                "reporting-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ));
            std::fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }

        fn session(&self) -> CompilationSession {
            self.session_with_trace(false)
        }

        fn session_with_trace(&self, trace: bool) -> CompilationSession {
            CompilationSession::new(
                CompilationMetadata::default(),
                ReportingOptions {
                    directory: Some(self.0.join("reports")),
                    console: false,
                    trace,
                },
            ).unwrap()
        }
    }

    impl Drop for ReportingDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn reporting_events(session: &CompilationSession, outcome: Outcome) -> String {
        let summary = session.finish(outcome).unwrap();
        assert_eq!(summary.errors, 0, "the owning frontend publishes diagnostics");
        std::fs::read_to_string(summary.report_directory.unwrap().join("events.jsonl")).unwrap()
    }

    #[test]
    fn expanded_source_preserves_companion_pseudo_instructions() {
        let directory = ReportingDirectory::new("expanded-source");
        let input = directory.0.join("states.s");
        let companions = input.with_extension("data");
        let authored = ".text\nprocess_STATE_Load:\nret\nprocess_STATE_Pass:\nret\n";
        std::fs::write(&input, authored).unwrap();
        std::fs::create_dir(&companions).unwrap();
        std::fs::write(
            companions.join("states.mermaid"),
            "stateDiagram-v2\n    Load --> Pass: loaded\n",
        ).unwrap();

        let text = load_asm_source_text(input.to_str().unwrap(), &mut CodeGenConfiguration::default()).unwrap();
        assert!(text.starts_with(authored));
        assert!(text.contains("la   t1, state_table"));
        assert!(!text.contains("%pcrel_lo_la"));
    }

    #[test]
    fn packet_companion_offsets_reach_native_object() {
        use crate::r5asm::object_file::{compile_relocatable, read_object, NativeSectionKind};

        let directory = ReportingDirectory::new("packet-offset");
        let source = directory.0.join("load_value.s");
        let companions = source.with_extension("data");
        std::fs::write(&source, ".text\nload_value:\nlw a0, t0, TestPacket_value\nret\n").unwrap();
        std::fs::create_dir(&companions).unwrap();
        std::fs::write(
            companions.join("packet.mermaid"),
            "---\ntitle: \"TestPacket\"\n---\npacket\n0-31: \"tag\"\n32-63: \"value\"\n",
        ).unwrap();

        let mut config = CodeGenConfiguration::default();
        let program = load_asm_source(source.to_str().unwrap(), &mut config).unwrap();
        let bytes = compile_relocatable(&program, &Default::default(), &[], &mut config).unwrap();
        let object = read_object(&bytes).unwrap();
        let text = object.sections.iter().find(|section| section.kind == NativeSectionKind::Text).unwrap();
        assert!(text.data.starts_with(&0x0042_a503_u32.to_le_bytes())); // lw a0, 4(t0)
    }

    #[test]
    fn loads_mermaid_packet_offsets_from_a_companion() {
        let directory = ReportingDirectory::new("packet-companion");
        let input = directory.0.join("packet.s");
        let companions = directory.0.join("packet.data");
        std::fs::write(&input, ".text\n_start:\naddi a0, zero, 0\n").unwrap();
        std::fs::create_dir(&companions).unwrap();
        std::fs::write(
            companions.join("layout.mermaid"),
            "---\ntitle: \"Layout\"\n---\npacket\n0-7: \"tag\"\n8-31: \"_pad0\"\n32-63: \"payload\"\n",
        ).unwrap();

        let program = load_asm_source(input.to_str().unwrap(), &mut CodeGenConfiguration::default())
            .expect("load packet offsets alongside the assembly source");
        let offsets = program.get_equals();
        assert_eq!(offsets.get("Layout_tag").map(String::as_str), Some("0"));
        assert_eq!(offsets.get("Layout_payload").map(String::as_str), Some("4"));
    }

    #[test]
    fn reporting_asm_stages_preserve_legacy_binary() {
        let directory = ReportingDirectory::new("asm-success");
        let input = directory.0.join("input.s");
        let legacy_output = directory.0.join("legacy.elf");
        let reported_output = directory.0.join("reported.elf");
        std::fs::write(&input, ".text\n_start:\naddi a0, zero, 42\naddi a7, zero, 93\necall\n").unwrap();
        let mut legacy_config = CodeGenConfiguration::default();
        let mut reported_config = legacy_config.clone();
        build_asm(input.to_str().unwrap(), legacy_output.to_str().unwrap(), &mut legacy_config).unwrap();

        let session = directory.session();
        build_asm_with_reporter(
            input.to_str().unwrap(),
            reported_output.to_str().unwrap(),
            &mut reported_config,
            &session.reporter(),
        ).unwrap();
        assert!(current_reporter().is_none());
        assert_eq!(std::fs::read(&legacy_output).unwrap(), std::fs::read(&reported_output).unwrap());
        let events = reporting_events(&session, Outcome::Succeeded);
        for stage in ["asm.build", "asm.read", "asm.parse", "asm.rounds.second", "asm.rounds.third", "asm.link"] {
            for kind in ["stage_started", "stage_finished"] {
                assert_eq!(events.lines().filter(|line| {
                    line.contains(&format!("\"stage\":\"{stage}\""))
                        && line.contains(&format!("\"kind\":\"{kind}\""))
                }).count(), 1, "{stage}/{kind}: {events}");
            }
        }
        assert!(!events.contains("\"kind\":\"diagnostic\""));
        assert!(events.contains("\"role\":\"elf\""));
        assert!(!events.contains("\"role\":\"debug_snapshot\""));

        let traced_session = directory.session_with_trace(true);
        build_asm_with_reporter(
            input.to_str().unwrap(),
            reported_output.to_str().unwrap(),
            &mut CodeGenConfiguration::default(),
            &traced_session.reporter(),
        ).unwrap();
        let trace_directory = traced_session.reporter().directory().unwrap().to_path_buf();
        let trace_events = reporting_events(&traced_session, Outcome::Succeeded);
        assert!(trace_events.contains("\"role\":\"debug_snapshot\""));
        assert!(trace_directory.join("asm-linker.md").is_file());
    }

    #[test]
    fn reporting_asm_failures_retain_paths_and_causes_without_publication() {
        for failure in ["read", "parse", "link"] {
            let directory = ReportingDirectory::new(failure);
            let input = directory.0.join("input.s");
            let output = directory.0.join("output.elf");
            let cause = match failure {
                "read" => std::fs::read_to_string(&input).unwrap_err().to_string(),
                "parse" => {
                    std::fs::write(&input, "\n\nfn efg {").unwrap();
                    "expected".to_string()
                }
                _ => {
                    std::fs::write(&input, ".text\n_start:\naddi a0, zero, 42\necall\n").unwrap();
                    std::fs::create_dir(&output).unwrap();
                    std::fs::write(&output, "").unwrap_err().to_string()
                }
            };
            let session = directory.session();
            let error = build_asm_with_reporter(
                input.to_str().unwrap(),
                output.to_str().unwrap(),
                &mut CodeGenConfiguration::default(),
                &session.reporter(),
            ).unwrap_err();
            assert_eq!(error.is_io_error(), failure != "parse", "{error:?}");
            if failure == "parse" {
                assert!(error.io_context().is_none(), "{error:?}");
            } else {
                let (operation, path, retained_cause) = error.io_context().expect("typed I/O context");
                let expected_path = if failure == "read" { &input } else { &output };
                let expected_operation = if failure == "read" { "read assembly" } else { "write ELF" };
                assert_eq!(operation, expected_operation);
                assert_eq!(path, expected_path.to_str().unwrap());
                assert!(retained_cause.ends_with(&cause), "{retained_cause}");
            }
            let message = error.get_error_message();
            assert!(message.contains(input.to_str().unwrap()), "{message}");
            assert!(message.contains(output.to_str().unwrap()), "{message}");
            assert!(message.contains(&cause), "{message}");
            let events = reporting_events(&session, Outcome::Failed);
            assert!(events.lines().any(|line| {
                line.contains(&format!("\"stage\":\"asm.{failure}\""))
                    && line.contains("\"kind\":\"stage_finished\"")
                    && line.contains("\"outcome\":\"failed\"")
            }), "{events}");
            assert!(!events.contains("\"kind\":\"diagnostic\""));
            assert!(!events.contains("\"severity\":\"error\""), "{events}");
        }
    }

    #[test]
    fn reporting_asm_solution_checked_save_and_multisource_build() {
        let directory = ReportingDirectory::new("solution");
        let main = ".text\n_start:\naddi a0, zero, 42\necall\n";
        let helper = ".text\nhelper:\nret\n";
        let mut solution = ASMSolution::from_code_string(main);
        solution.add_source_file(FileObject::new("helper", "s", helper));
        let session = directory.session();
        {
            let _entered = session.reporter().enter();
            solution.try_save_to_disk(directory.0.to_str().unwrap()).unwrap();
        }
        assert_eq!(std::fs::read_to_string(directory.0.join("main.s")).unwrap(), main);
        assert_eq!(std::fs::read_to_string(directory.0.join("helper.s")).unwrap(), helper);
        let explicit_output = directory.0.join("explicit.elf");
        let mut explicit_config = CodeGenConfiguration::default();
        let mut default_config = explicit_config.clone();
        build_asm_solution_to_file_with_reporter(
            &solution,
            &mut explicit_config,
            explicit_output.to_str().unwrap(),
            &session.reporter(),
        ).unwrap();
        build_asm_solution_with_reporter(&solution, &mut default_config, &session.reporter()).unwrap();
        assert_eq!(
            std::fs::read(explicit_output).unwrap(),
            std::fs::read(directory.0.join("main.elf")).unwrap(),
        );
        let events = reporting_events(&session, Outcome::Succeeded);
        assert!(events.lines().any(|line| {
            line.contains("\"stage\":\"asm.write_solution\"")
                && line.contains("\"kind\":\"stage_finished\"")
                && line.contains("\"outcome\":\"succeeded\"")
        }));
        assert_eq!(events.lines().filter(|line| {
            line.contains("\"stage\":\"asm.parse\"") && line.contains("\"kind\":\"stage_started\"")
        }).count(), 2);
    }

    #[test]
    fn reporting_checked_save_retains_requested_source_write_failure() {
        let directory = ReportingDirectory::new("save-failure");
        let blocked = directory.0.join("main.s");
        std::fs::create_dir(&blocked).unwrap();
        let cause = std::fs::write(&blocked, "").unwrap_err().to_string();
        let session = directory.session();
        let mut solution = ASMSolution::from_code_string(".text\nret\n");
        let result = {
            let _entered = session.reporter().enter();
            solution.try_save_to_disk(directory.0.to_str().unwrap())
        };
        let error = result.unwrap_err();
        assert!(error.is_io_error(), "{error:?}");
        let (operation, path, retained_cause) = error.io_context().expect("typed I/O context");
        let legacy_path = format!("{}/main.s", directory.0.display());
        assert_eq!(operation, "write assembly source");
        assert_eq!(path, legacy_path);
        assert_eq!(retained_cause, cause);
        let events = reporting_events(&session, Outcome::Failed);
        assert!(events.lines().any(|line| {
            line.contains("\"stage\":\"asm.write_solution\"")
                && line.contains("\"outcome\":\"failed\"")
        }));
    }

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

pub fn build_asm_snippet_with_report(input: &str, parameters: &BuildSnippetParameters, options: &ReportOptions) -> BuildOutcome<Vec<u8>> {
    diagnostics::with_report(options, || build_asm_snippet(input, parameters))
}

pub (crate) fn build_asm_snippet_with_compact(input:&str, parameters:&BuildSnippetParameters, optimize_compact:bool) -> Result<Vec<u8>, AsmError> {
    diagnostics::legacy(|| build_asm_snippet_inner(input, parameters, optimize_compact))
}

fn build_asm_snippet_inner(input:&str, parameters:&BuildSnippetParameters, optimize_compact:bool) -> Result<Vec<u8>, AsmError> {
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
        Err(e) => Err(e),
    }
}
