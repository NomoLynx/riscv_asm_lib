use object::{Object, ObjectSegment, ObjectSymbol};
use std::fs;
use std::path::{Path, PathBuf};

use riscv_asm_lib::r5asm::assembler::{
    build_asm_from_ini_with_report, build_asm_snippet_with_report,
    build_asm_solution_to_file_with_report, build_asm_with_report, load_asm_solution_from_ini,
    parse_asm_with_report,
};
use riscv_asm_lib::r5asm::build_snippet_parameters::BuildSnippetParameters;
use riscv_asm_lib::r5asm::code_gen_config::CodeGenConfiguration;
use riscv_asm_lib::r5asm::diagnostics::{
    self, BuildContext, BuildReport, Event, EventKind, ExportOptions, ReportOptions,
};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let id = BuildContext::new(false).report(false).build_id;
        let path = std::env::temp_dir().join(format!("r5asm-diagnostics-{id}"));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove this test's private directory");
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn diagnostics(report: &BuildReport) -> Vec<&Event> {
    report.events.iter().filter(|event| event.kind == EventKind::Diagnostic).collect()
}

const PROGRAM: &str = ".text\n_start:\naddi s1, s1, 1\nli a0, 42\nli a7, 93\necall\n";

const SCRIPTED_TEXT: &str = "[region.CODE]\norigin = 0x200000\nlength = 0x400000\n\n[section.text]\nregion = CODE\n";

fn layout_manifest(dir: &TestDir, program: &str, layout: &str, settings: &str) -> PathBuf {
    dir.write("layout.s", program);
    fs::create_dir(dir.0.join("config")).unwrap();
    dir.write("config/firmware.layout.md", layout);
    dir.write("layout.rvsln", &format!(
        "[asm]\nmain = layout.s\n[linker]\nlayout = config\\firmware.layout.md\n{settings}",
    ))
}

#[test]
fn linker_layout_preserves_markdown_diagnostic_locations() {
    let dir = TestDir::new();
    let layout = format!(
        "# Layout\r\n\r\n````markdown\r\n```r5ld-v1\r\n```\r\n````\r\n\r\n```r5ld-v1\r\n{}\r\n```",
        SCRIPTED_TEXT.replace("origin = 0x200000", "origin = 0x200000\norigin = 0x400000").replace('\n', "\r\n"),
    );
    let manifest = layout_manifest(&dir, PROGRAM, &layout, "");
    let output = dir.0.join("result.elf");
    let outcome = build_asm_from_ini_with_report(text(&manifest), text(&output), &ReportOptions::default());
    assert!(outcome.result.unwrap_err().get_error_message().contains("duplicate field 'origin'"));
    let errors = diagnostics(&outcome.report);
    assert_eq!(errors.len(), 1);
    let span = errors[0].source.as_ref().unwrap();
    let source = outcome.report.sources.iter().find(|source| source.id == span.source_id).unwrap();
    assert!(source.name.ends_with("firmware.layout.md"));
    assert_eq!(span.start.line, 11);
    assert!(!output.exists());
}

#[test]
fn linker_layout_reports_placement_in_a_separate_build_context() {
    let dir = TestDir::new();
    let program = ".text\n_start:\necall\n.data\n.word 42\n";
    let layout = format!(
        "# Overlap\n\n```r5ld-v1\n{SCRIPTED_TEXT}[section.data]\nregion = CODE\naddress = 0x200000\n```\n",
    );
    let manifest = layout_manifest(&dir, program, &layout, "");
    let (solution, mut config) = load_asm_solution_from_ini(text(&manifest)).unwrap();
    let output = dir.0.join("result.elf");
    let outcome = build_asm_solution_to_file_with_report(
        &solution, &mut config, text(&output), &ReportOptions::default(),
    );
    assert!(outcome.result.unwrap_err().get_error_message().contains("overlaps or precedes"));
    let errors = diagnostics(&outcome.report);
    assert_eq!(errors.len(), 1);
    let span = errors[0].source.as_ref().unwrap();
    let source = outcome.report.sources.iter().find(|source| source.id == span.source_id).unwrap();
    assert!(source.name.ends_with("firmware.layout.md"));
    assert_eq!(span.start.line, 12);
    assert!(!output.exists());
}

#[test]
fn linker_layout_rejects_unusable_requests_before_emitting_elf() {
    let cases = [
        (PROGRAM, SCRIPTED_TEXT.to_string(), "start_address = 0x200000\n", "conflicts"),
        (PROGRAM, SCRIPTED_TEXT.to_string(), "is_build_lib = true\n", "only supports whole-program static"),
        (".text\n.globl _start\n_start:\necall\n", SCRIPTED_TEXT.to_string(), "", "only supports whole-program static"),
        (
            ".text\n_start:\nanchor:\nauipc t0, %pcrel_hi(target)\njalr a1, %pcrel_lo(anchor)(t0)\ntarget:\necall\n",
            SCRIPTED_TEXT.to_string(), "", "indirect %pcrel_lo requires relocatable object output",
        ),
        (PROGRAM, format!("[layout]\nentry = missing\n{SCRIPTED_TEXT}"), "", "entry 'missing' must name a label in executable text"),
        (PROGRAM, format!("{SCRIPTED_TEXT}address = 0x200004\n"), "", "not aligned"),
        (PROGRAM, SCRIPTED_TEXT.replace("0x400000", "4"), "", "does not fit"),
        (PROGRAM, SCRIPTED_TEXT.replace("0x200000", "0x100000000"), "[codegen]\nbuild_target = 4\n", "exceeds target address width"),
        (".text\n_start:\necall\n.data\n.word 42\n", SCRIPTED_TEXT.into(), "", "no placement rule for .data"),
        (
            ".text\n_start:\nla t0, value\necall\n.data\nvalue:\n.word 42\n",
            format!("{SCRIPTED_TEXT}[region.RAM]\norigin = 0x100201000\nlength = 0x1000\n[section.data]\nregion = RAM\n"),
            "", "out of AUIPC range",
        ),
    ];
    for (program, layout, settings, message) in cases {
        let dir = TestDir::new();
        let manifest = layout_manifest(&dir, program, &format!("```r5ld-v1\n{layout}```\n"), settings);
        let output = dir.0.join("result.elf");
        let outcome = build_asm_from_ini_with_report(text(&manifest), text(&output), &ReportOptions::default());
        let error = outcome.result.unwrap_err().get_error_message();
        assert!(error.contains(message), "expected {message:?}, got {error}");
        assert!(!output.exists());
    }
}

#[test]
fn linker_layout_uses_final_text_base_for_relaxation() {
    let program = ".text\n_start:\ncall target\n.align 20\ntarget:\necall\n";
    for (address, opcode) in [(0x200000, 0x17), (0x201000, 0x6f)] {
        let dir = TestDir::new();
        let layout = format!("```r5ld-v1\n{SCRIPTED_TEXT}address = {address:#x}\n```\n");
        let manifest = layout_manifest(&dir, program, &layout, "");
        let output = dir.0.join("result.elf");
        let outcome = build_asm_from_ini_with_report(text(&manifest), text(&output), &ReportOptions::default());
        outcome.result.unwrap();
        let bytes = fs::read(output).unwrap();
        let elf = object::File::parse(bytes.as_slice()).unwrap();
        let text = elf.segments().find(|segment| segment.address() == address).unwrap();
        let word = u32::from_le_bytes(text.data().unwrap()[..4].try_into().unwrap());
        assert_eq!(elf.entry(), address);
        assert_eq!(word & 0x7f, opcode);
    }
}

#[test]
fn linker_layout_keeps_htif_symbols_in_relocated_data() {
    let dir = TestDir::new();
    let layout = format!(
        "```r5ld-v1\n{SCRIPTED_TEXT}[region.RAM]\norigin = 0x900000\nlength = 0x1000\n[section.data]\nregion = RAM\n```\n",
    );
    let manifest = layout_manifest(&dir, ".text\n.globl _start\n_start:\necall\n", &layout, "enable_htif = true\n");
    let output = dir.0.join("result.elf");
    let outcome = build_asm_from_ini_with_report(text(&manifest), text(&output), &ReportOptions::default());
    outcome.result.unwrap();
    let bytes = fs::read(output).unwrap();
    let elf = object::File::parse(bytes.as_slice()).unwrap();
    let symbols: Vec<_> = elf.symbols().filter_map(|s| Some((s.name().ok()?, s.address()))).collect();
    assert!(symbols.contains(&("tohost", 0x900000)));
    assert!(symbols.contains(&("fromhost", 0x900040)));
}

#[test]
fn manifest_error_maps_to_the_original_second_file_and_column() {
    let dir = TestDir::new();
    dir.write("main.s", ".text\r\n_start:\r\naddi a0, x0, 42\r\n");
    let helper = dir.write("helper.s", ".text\r\n    ? a1, x0, 1\r\n");
    let manifest = dir.write("project.rvsln", "[asm]\nmain = main.s\nsource = helper.s\n");
    let output = dir.0.join("result.elf");
    let outcome = build_asm_from_ini_with_report(text(&manifest), text(&output), &ReportOptions::default());
    assert!(outcome.result.is_err());
    let errors = diagnostics(&outcome.report);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code.as_deref(), Some("ASM_PARSE"));
    let span = errors[0].source.as_ref().unwrap();
    let source = outcome.report.sources.iter().find(|source| source.id == span.source_id).unwrap();
    assert_eq!(source.name, text(&helper));
    assert_eq!((span.start.line, span.start.column), (2, 5));
    let parent = errors[0].parent.unwrap();
    assert!(outcome.report.events.iter().any(|event| event.sequence == parent && event.kind == EventKind::PassStarted && event.phase == "parse"));
    assert!(!output.exists());
}

#[test]
fn semantic_failure_keeps_the_cause_and_has_only_one_diagnostic() {
    let mut config = CodeGenConfiguration::default();
    let outcome = parse_asm_with_report(".text\nzip a0, a1\n", &mut config, &ReportOptions::default());
    assert!(outcome.result.unwrap_err().get_error_message().contains("not valid for the configured XLEN"));
    let errors = diagnostics(&outcome.report);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].source.as_ref().unwrap().start.line, 2);
    assert!(errors[0].implementation.as_ref().unwrap().file.ends_with("instruction.rs"));
    assert!(!outcome.report.events.iter().any(|event| event.kind == EventKind::Message && event.message.contains("cannot get program")));
}

#[test]
fn malformed_existing_companion_is_not_silently_skipped() {
    let dir = TestDir::new();
    let source = dir.write("input.s", PROGRAM);
    let folder = dir.0.join("input.data");
    fs::create_dir(&folder).unwrap();
    let companion = folder.join("broken.json");
    fs::write(&companion, "{\"value\": [1, 2}").unwrap();
    let outcome = build_asm_with_report(text(&source), text(&dir.0.join("result.elf")),
        &mut CodeGenConfiguration::default(), &ReportOptions::default());
    assert!(outcome.result.is_err());
    let errors = diagnostics(&outcome.report);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code.as_deref(), Some("ASM_COMPANION"));
    let span = errors[0].source.as_ref().unwrap();
    assert_eq!(outcome.report.sources.iter().find(|source| source.id == span.source_id).unwrap().name, text(&companion));
    assert!(errors[0].details.get("cause").unwrap().as_str().unwrap().contains("JSON"));
}

#[test]
fn invalid_companion_path_types_are_not_treated_as_optional_absence() {
    for (name, directory) in [("input.data", false), ("input.data.md", true)] {
        let dir = TestDir::new();
        let source = dir.write("input.s", PROGRAM);
        if directory {
            fs::create_dir(dir.0.join(name)).unwrap();
        } else {
            dir.write(name, "this is not a companion directory");
        }
        let output = dir.0.join("result.elf");
        let outcome = build_asm_with_report(text(&source), text(&output),
            &mut CodeGenConfiguration::default(), &ReportOptions::default());
        assert!(outcome.result.is_err());
        assert_eq!(diagnostics(&outcome.report)[0].code.as_deref(), Some("ASM_COMPANION"));
        assert!(!output.exists());
    }
}

#[test]
fn input_and_output_io_failures_are_reported_without_panicking() {
    let dir = TestDir::new();
    let missing = dir.0.join("missing.s");
    let outcome = build_asm_with_report(text(&missing), text(&dir.0.join("unused.elf")),
        &mut CodeGenConfiguration::default(), &ReportOptions::default());
    assert!(outcome.result.is_err());
    assert_eq!(diagnostics(&outcome.report)[0].code.as_deref(), Some("ASM_IO"));
    let failures = diagnostics(&outcome.report);
    let details = &failures[0].details;
    assert!(details.get("cause").unwrap().as_str().unwrap().contains("NotFound"));
    assert_eq!(details.get("io").and_then(|value| value.get("path")).and_then(|value| value.as_str()), Some(text(&missing)));

    let source = dir.write("input.s", PROGRAM);
    let output = dir.0.join("directory.elf");
    fs::create_dir(&output).unwrap();
    let outcome = build_asm_with_report(text(&source), text(&output),
        &mut CodeGenConfiguration::default(), &ReportOptions::default());
    assert!(outcome.result.is_err());
    assert_eq!(diagnostics(&outcome.report)[0].code.as_deref(), Some("ASM_IO"));
    assert!(diagnostics(&outcome.report)[0].message.contains("write ELF"));
}

#[test]
fn report_sink_failure_preserves_a_build_failure_and_never_looks_successful() {
    let dir = TestDir::new();
    let root = dir.write("not-a-directory", "occupied");
    let options = ReportOptions { report_root: Some(root), ..ReportOptions::default() };
    let outcome = parse_asm_with_report(".text\nnot_an_instruction\n",
        &mut CodeGenConfiguration::default(), &options);
    assert!(outcome.result.unwrap_err().get_error_message().contains("parsing error"));
    assert!(!outcome.report.succeeded);
    assert!(!outcome.report.reporting_failures.is_empty());
    let codes: Vec<_> = diagnostics(&outcome.report).iter().map(|event| event.code.as_deref().unwrap()).collect();
    assert_eq!(codes, ["ASM_PARSE", "ASM_REPORT_IO"]);

    let outcome = parse_asm_with_report(".text\naddi a0, x0, 1\n",
        &mut CodeGenConfiguration::default(), &options);
    assert!(outcome.result.unwrap_err().get_error_message().contains("reporting failed"));
    assert!(!outcome.report.succeeded);
    assert_eq!(outcome.report.events.last().unwrap().details.get("succeeded").unwrap().as_bool(), Some(false));
}

#[test]
fn tracing_and_artifacts_preserve_exact_elf_bytes_and_share_one_output_home() {
    let dir = TestDir::new();
    let source = dir.write("input.s", PROGRAM);
    let plain_output = dir.0.join("plain.elf");
    let traced_output = dir.0.join("traced.elf");
    let mut config = CodeGenConfiguration::default();
    config.set_optimize_to_compact_code(true);
    let mut other_config = config.clone();
    let plain = build_asm_with_report(text(&source), text(&plain_output), &mut config, &ReportOptions::default());
    plain.result.unwrap();
    let options = ReportOptions {
        report_root: Some(dir.0.join("reports")), trace: true, artifacts: true,
        ..ReportOptions::default()
    };
    let traced = build_asm_with_report(text(&source), text(&traced_output), &mut other_config, &options);
    traced.result.unwrap();
    assert_eq!(fs::read(plain_output).unwrap(), fs::read(traced_output).unwrap());
    assert!(!plain.report.events.iter().any(|event| event.kind == EventKind::Transformation));
    assert!(traced.report.events.iter().any(|event| event.kind == EventKind::Transformation && event.source.is_some()));
    assert!(traced.report.events.iter().any(|event| event.kind == EventKind::PassStarted && event.phase == "encode"));
    let report_root = traced.report_directory.unwrap();
    let jsonl = fs::read_to_string(report_root.join("events.jsonl")).unwrap();
    assert_eq!(jsonl.lines().count(), traced.report.events.len());
    assert!(!jsonl.contains(text(&dir.0)));
    assert!(report_root.join("summary.json").is_file());
    let artifact_names: Vec<_> = fs::read_dir(report_root.join("artifacts")).unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert!(artifact_names.iter().any(|name| name.ends_with("linker.md")));
    assert!(artifact_names.iter().any(|name| name.ends_with("text.s")));
    assert!(!dir.0.join("linker_debug.md").exists());
    assert!(!dir.0.join("temp.s").exists());
}

#[test]
fn independent_parallel_builds_and_inherited_contexts_do_not_leak() {
    let workers: Vec<_> = (1..=4).map(|value| std::thread::spawn(move || {
        let input = format!(".text\naddi a0, x0, {value}\n");
        let outcome = build_asm_snippet_with_report(&input, &BuildSnippetParameters::default(), &ReportOptions::default());
        let bytes = outcome.result.unwrap();
        assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), (value << 20) | 0x513);
        assert!(outcome.report.events.iter().all(|event| event.build_id == outcome.report.build_id));
        outcome.report.build_id
    })).collect();
    let ids: std::collections::HashSet<_> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
    assert_eq!(ids.len(), 4);

    let context = BuildContext::new(false);
    diagnostics::in_context(&context, || {
        riscv_asm_lib::r5asm::assembler::parse_asm(".text\naddi a0, x0, 1\n", &mut CodeGenConfiguration::default())
    }).unwrap();
    assert!(!context.report(false).events.iter().any(|event| event.kind == EventKind::BuildFinished));
    context.finish(true);
    assert!(context.report(false).succeeded);
    assert!(core_utils::diagnostics::current_context().is_none());
}

#[test]
fn source_text_and_full_paths_require_explicit_export_opt_in() {
    let outcome = diagnostics::with_report(&ReportOptions { export: ExportOptions { include_source_text: true, include_paths: true }, ..ReportOptions::default() }, || {
        riscv_asm_lib::r5asm::assembler::parse_asm(".text\naddi a0, x0, 37\n", &mut CodeGenConfiguration::default())
    });
    outcome.result.unwrap();
    assert!(outcome.report.sources[0].content.is_some());
    let public = outcome.report.export(ExportOptions::default());
    assert!(public.sources[0].content.is_none());
    assert_eq!(public.sources[0].name, "source:1");
}

#[test]
fn explicitly_reentering_the_same_owner_does_not_duplicate_a_failure() {
    let outcome = diagnostics::with_report(&ReportOptions::default(), || {
        let context = core_utils::diagnostics::current_context().unwrap();
        diagnostics::in_context(&context, || {
            riscv_asm_lib::r5asm::assembler::parse_asm(".text\n?\n", &mut CodeGenConfiguration::default())
        })
    });
    assert!(outcome.result.is_err());
    assert_eq!(diagnostics(&outcome.report).len(), 1);
    assert_eq!(diagnostics(&outcome.report)[0].source.as_ref().unwrap().start.line, 2);
}

#[test]
fn trace_preserves_rv32_static_and_rv64_dynamic_outputs() {
    let dir = TestDir::new();
    for (name, width, body, phase) in [
        ("rv32", 4, PROGRAM.to_string(), "layout_static"),
        ("dynamic", 8, PROGRAM.replace("_start:", ".globl _start\n_start:"), "layout_dynamic"),
    ] {
        let source = dir.write(&format!("{name}.s"), &body);
        let mut config = CodeGenConfiguration::default();
        config.set_build_target(width);
        let mut copy = config.clone();
        let plain_path = dir.0.join(format!("{name}-plain.elf"));
        let traced_path = dir.0.join(format!("{name}-trace.elf"));
        build_asm_with_report(text(&source), text(&plain_path), &mut config, &ReportOptions::default()).result.unwrap();
        let outcome = build_asm_with_report(text(&source), text(&traced_path), &mut copy,
            &ReportOptions { trace: true, ..ReportOptions::default() });
        outcome.result.unwrap();
        assert!(outcome.report.events.iter().any(|event| event.kind == EventKind::PassStarted && event.phase == phase));
        assert_eq!(fs::read(plain_path).unwrap(), fs::read(traced_path).unwrap());
    }
}

#[test]
fn rv32_linker_markdown_matches_serialized_elf() {
    use core_utils::diagnostics::{CompilationMetadata, CompilationSession, Outcome, ReportingOptions};
    use riscv_asm_lib::r5asm::elf_file::hex_to_bytes;

    let dir = TestDir::new();
    let program = format!("{PROGRAM}\n.bss\nscratch:\n.zero 16\n");
    let layout = format!(
        "# RV32 layout\n\n```r5ld-v1\n{SCRIPTED_TEXT}\n[region.RAM]\norigin = 0x800000\nlength = 0x2000\n[section.data]\nregion = RAM\n[section.bss]\nregion = RAM\n```\n",
    );
    let manifest = layout_manifest(&dir, &program, &layout, "enable_htif = true\n[codegen]\nbuild_target = 4\n");
    let output = dir.0.join("result.elf");
    let options = ReportOptions {
        report_root: Some(dir.0.join("artifacts")), artifacts: true,
        ..ReportOptions::default()
    };
    let session = CompilationSession::new(CompilationMetadata::default(), ReportingOptions {
        directory: Some(dir.0.join("snapshots")), trace: true, console: false,
    }).unwrap();
    let reporter = session.reporter();
    let outcome = {
        let _entered = reporter.enter();
        build_asm_from_ini_with_report(text(&manifest), text(&output), &options)
    };
    outcome.result.unwrap();
    session.finish(Outcome::Succeeded).unwrap();

    let artifact = fs::read_dir(outcome.report_directory.unwrap().join("artifacts")).unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_str().unwrap().ends_with("linker.md")).unwrap();
    let markdown = fs::read_to_string(artifact).unwrap();
    let snapshot = fs::read_to_string(reporter.directory().unwrap().join("asm-linker.md")).unwrap();
    assert_eq!(snapshot, markdown);

    let report = parser_lib::markdown_lang::parse(&markdown).unwrap();
    let elf = fs::read(output).unwrap();
    let half = |at| usize::from(u16::from_le_bytes(elf[at..at + 2].try_into().unwrap()));
    let word = |bytes: &[u8], at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let headers = report.get_codes_after_header("ELF Header");
    assert_eq!(headers.len(), 1);
    assert_eq!(hex_to_bytes(headers[0].get_code()).unwrap(), elf[..half(40)]);

    let program_headers = report.get_codes_after_header("Program Headers");
    let segments = report.get_codes_after_header("Segments");
    assert_eq!(program_headers.len(), half(44));
    assert_eq!(segments.len(), program_headers.len());
    let table = word(&elf, 28);
    let len = half(42);
    for (index, (header, segment)) in program_headers.iter().zip(segments).enumerate() {
        let entry = &elf[table + index * len..table + (index + 1) * len];
        assert_eq!(hex_to_bytes(header.get_code()).unwrap(), entry);
        let offset = word(entry, 4);
        let size = word(entry, 16);
        assert_eq!(hex_to_bytes(segment.get_code()).unwrap(), elf[offset..offset + size]);
    }
}

#[test]
fn ambiguous_branch_symbols_and_unconfigured_externals_are_diagnostics_not_panics() {
    let dir = TestDir::new();
    let source = dir.write("duplicate.s", ".text\n_start:\nj duplicate\nduplicate:\naddi a0, x0, 1\nduplicate:\necall\n");
    let outcome = build_asm_with_report(text(&source), text(&dir.0.join("duplicate.elf")),
        &mut CodeGenConfiguration::default(), &ReportOptions::default());
    assert!(outcome.result.is_err());
    assert_eq!(diagnostics(&outcome.report)[0].code.as_deref(), Some("ASM_AMBIGUOUS_SYMBOL"));
    assert_eq!(diagnostics(&outcome.report)[0].source.as_ref().unwrap().start.line, 3);

    let source = dir.write("external.s", ".data\n.extern issue52_missing_external_version\n.text\n_start:\ncall issue52_missing_external_version\n");
    let outcome = build_asm_with_report(text(&source), text(&dir.0.join("external.elf")),
        &mut CodeGenConfiguration::default(), &ReportOptions::default());
    assert!(outcome.result.is_err());
    assert_eq!(diagnostics(&outcome.report)[0].code.as_deref(), Some("ASM_EXTERNAL_VERSION"));
    assert_eq!(diagnostics(&outcome.report)[0].source.as_ref().unwrap().start.line, 2);
}
