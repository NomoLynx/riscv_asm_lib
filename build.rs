use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use core_utils::datetime::DateTime;
use core_utils::filesystem::{append_to_file, delete_file_option};
use parser_lib::markdown_lang::load_md_file_from_str;
use parser_lib::pest_parser::{PestAtom, PestExpression};
use parser_lib::pest_parser::pest_pest::pest_parse;

pub const WARNING_OUTPUT_FOLDER: &str = "logs/warnings";

fn print_time(label: &str) {
    let now = DateTime::now().format("%Y-%m-%d %H:%M:%S");
    println!("cargo:warning={}: [riscv_asm_lib build] {label}", now);
}

/// Parse all macro instruction names from the given markdown content.
/// Returns a vector of macro instruction names found in the markdown.
fn parse_macro_instruction_names(markdown: &str) -> Vec<String> {
    let md = load_md_file_from_str(markdown).expect("failed to parse macro_instruction.md");
    let tables = md.get_tables();
    let table = tables.first().expect("no table found in macro_instruction.md");
    table
        .data_rows()
        .iter()
        .map(|row| row[0].get_text().trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Extract all string literals from the given PestExpression.
/// Returns a vector of string literals found within the expression.
fn extract_string_literals(expression: &PestExpression) -> Vec<String> {
    let mut values = Vec::new();

    for atom in expression.get_all_atoms() {
        match atom {
            PestAtom::String(_, _, value, _) => {
                values.push(core_utils::string::remove_prefix_suffix_double_quote(value));
            }
            PestAtom::Expression(_, _, nested, _) => {
                values.extend(extract_string_literals(nested));
            }
            _ => {}
        }
    }

    values
}

fn normalize_pest_source_for_parser(pest_source: &str) -> String {
    pest_source.replace("#inc_name = ", "")
}

/// Parse all string literals from the given pest source.
/// Returns a vector of unique string literals found in the source.
fn parse_all_pest_string_literals(pest_source: &str) -> Vec<String> {
    let normalized_pest_source = normalize_pest_source_for_parser(pest_source);
    let rules = pest_parse(&normalized_pest_source).expect("failed to parse r5asm.pest");
    let mut instruction_names = BTreeSet::new();

    for rule in rules {
        for value in extract_string_literals(rule.get_expression()) {
            if !value.is_empty() {
                instruction_names.insert(value);
            }
        }
    }

    instruction_names.into_iter().collect()
}

fn validate_markdown_instructions_are_defined(markdown_names: &[String], pest_source: &str) {
    let pest_names: HashSet<String> = parse_all_pest_string_literals(pest_source)
        .into_iter()
        .collect();
    
    let warning_file_path = Path::new(WARNING_OUTPUT_FOLDER).join("missing_macro_instructions.txt");
    let warning_file_name = warning_file_path.to_string_lossy().to_string();
    let _ = delete_file_option(Some(&warning_file_name));
    for missing_name in markdown_names
        .iter()
        .filter(|name| !pest_names.contains(name.as_str()))
    {
        let current_time = DateTime::now();
        let current_time_string = current_time.format("%Y-%m-%d %H:%M:%S").to_string();
        let err_msg = format!("[{current_time_string}] macro instruction '{missing_name}' NOT defined in r5asm.pest\n");
        
        match append_to_file(&warning_file_name, &err_msg) {
            Ok(_) => {}
            Err(_) => eprintln!("Failed to append to file: {}", warning_file_path.display()),
        }
        print_time(&err_msg);
    }
}

/// check if all opcode defined in instruction_register.csv are defined 
/// in opcode.csv, if not, print warning message
fn validate_opcode_defined() {
    print_time("starting validate_opcode_defined");
    // parse instruction_register.csv
    let instrution_register_meta = parser_lib::csv::parse_csv_file("src/r5asm/meta/instruction_register.csv")
        .expect("failed to parse instruction_register.csv");
    let ops = instrution_register_meta.get_column_data(0);

    // parse opcode.csv
    let opcode_meta = parser_lib::csv::parse_csv_file("src/r5asm/opcode/opcode.csv")
        .expect("failed to parse opcode.csv");
    let opcode_names = opcode_meta.get_column_data(0);

    let mut missing_names = Vec::new();
    let normalized_ops = ops
        .iter()
        .map(|x| x.trim().to_lowercase().replace('.', ""))
        .collect::<std::collections::HashSet<_>>();
    for opcode in opcode_names {
        let opcode_norm = opcode.trim().to_lowercase().replace('.', "");
        if !normalized_ops.contains(&opcode_norm) {
            missing_names.push(opcode.trim().to_lowercase());
        }
    }

    if missing_names.len() > 0 {
        let missings = missing_names.join(", ");
        print_time(& format!("{} opcode missing: {missings}", missing_names.len()));
    }
    else {
        print_time("All opcode defined in opcode.csv are defined in instruction_register.csv");
    }

    print_time("Done validate_opcode_defined!!");
}

fn main() {
    print_time("start");

    validate_opcode_defined();

    let asm_dir = Path::new("src/data");
    if asm_dir.exists() {
        println!("cargo:rerun-if-changed={}", asm_dir.display());
    }

    println!("cargo:rerun-if-changed=src/r5asm/meta/instruction_register.csv");
    println!("cargo:rerun-if-changed=src/r5asm/opcode/opcode.csv");

    let macro_instruction_md = Path::new("src/r5asm/macro_instruction/macro_instruction.md");
    println!("cargo:rerun-if-changed={}", macro_instruction_md.display());

    let r5asm_pest = Path::new("src/r5asm/r5asm.pest");
    println!("cargo:rerun-if-changed={}", r5asm_pest.display());

    let vector_inc_mmd = Path::new("src/r5asm/vector_incs/vector_inc.mmd");
    println!("cargo:rerun-if-changed={}", vector_inc_mmd.display());

    let markdown = core_utils::filesystem::read_text_file(macro_instruction_md)
        .expect("failed to read macro_instruction.md");
    let macro_instruction_names = parse_macro_instruction_names(&markdown);
    let pest_source = core_utils::filesystem::read_text_file(r5asm_pest)
        .expect("failed to read r5asm.pest");

    validate_markdown_instructions_are_defined(&macro_instruction_names, &pest_source);

    print_time(& format!("parsed {} macro instructions", macro_instruction_names.len()));

    print_time("end");
}
