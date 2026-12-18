use std::{env, path::Path, process::ExitCode};

use riscv_asm_lib::r5asm::{
    assembler::{build_asm_from_ini_with_report, build_asm_with_report},
    code_gen_config::CodeGenConfiguration,
    diagnostics::ReportOptions,
};

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() < 3 {
        return Err("usage: report_build <input.s|project.rvsln> <output.elf> <report-root> [--trace] [--artifacts]".to_string());
    }
    let input = args[0].to_str().ok_or("input path must be UTF-8")?;
    let output = args[1].to_str().ok_or("output path must be UTF-8")?;
    let mut options = ReportOptions {
        report_root: Some((&args[2]).into()),
        ..ReportOptions::default()
    };
    for argument in &args[3..] {
        match argument.to_str() {
            Some("--trace") => options.trace = true,
            Some("--artifacts") => options.artifacts = true,
            _ => return Err(format!("unknown report option: {argument:?}")),
        }
    }
    let outcome = match Path::new(input).extension().and_then(|extension| extension.to_str()) {
        Some("rvsln" | "ini") => build_asm_from_ini_with_report(input, output, &options),
        Some("s") => build_asm_with_report(input, output, &mut CodeGenConfiguration::default(), &options),
        _ => return Err("input must be .s, .rvsln, or .ini".to_string()),
    };
    if let Some(directory) = outcome.report_directory {
        println!("report: {}", directory.display());
    }
    for failure in &outcome.report.reporting_failures {
        eprintln!("reporting failure ({}): {}", failure.operation, failure.message);
    }
    outcome.result.map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
