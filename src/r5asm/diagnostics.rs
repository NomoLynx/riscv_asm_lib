//! Report-enabled entry points share this context with unchanged legacy APIs.

pub use core_utils::diagnostics::{
    BuildContext, BuildReport, Event, EventKind, ExportOptions, ImplementationLocation, Severity,
    SourceSpan,
};
use core_utils::diagnostics::{details_object, JsonlSink, Value, SCHEMA_VERSION};
use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::asm_error::AsmError;

#[derive(Debug, Clone, Default)]
pub struct ReportOptions {
    pub report_root: Option<PathBuf>,
    pub trace: bool,
    pub artifacts: bool,
    pub console: bool,
    pub export: ExportOptions,
}

pub struct BuildOutcome<T> {
    pub result: Result<T, AsmError>,
    pub report: BuildReport,
    pub report_directory: Option<PathBuf>,
}

#[derive(Clone)]
struct Segment {
    start: usize,
    end: usize,
    source: u64,
}

#[derive(Clone)]
struct Input {
    pointer: usize,
    length: usize,
    segments: Vec<Segment>,
    expansion: Option<Rc<ExpansionMap>>,
}

pub(crate) struct ExpansionChunk {
    pub expanded: Range<usize>,
    pub source: Range<usize>,
    pub generated: bool,
}

struct ExpansionMap {
    original_length: usize,
    chunks: Vec<ExpansionChunk>,
}

#[derive(Clone, Default)]
struct Failure {
    source: Option<SourceSpan>,
    parent: Option<u64>,
    phase: Option<String>,
    code: Option<String>,
    message: Option<String>,
    cause: Option<String>,
    io: Option<Value>,
}

struct Run {
    context: BuildContext,
    options: ReportOptions,
    failure: Failure,
    artifacts: Vec<(String, Vec<u8>)>,
}

#[derive(Clone)]
struct Active {
    run: Rc<RefCell<Run>>,
    input: Option<Input>,
    origin: Option<SourceSpan>,
}

thread_local! {
    static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
}

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        ACTIVE.with(|active| {
            active.borrow_mut().pop();
        });
    }
}

fn active() -> Option<Active> {
    ACTIVE.with(|active| active.borrow().last().cloned())
}

fn scope<T>(frame: Active, f: impl FnOnce() -> T) -> T {
    ACTIVE.with(|active| active.borrow_mut().push(frame));
    let _guard = Guard;
    f()
}

pub fn with_report<T>(options: &ReportOptions, operation: impl FnOnce() -> Result<T, AsmError>) -> BuildOutcome<T> {
    let context = BuildContext::new(options.trace);
    let start = context.event("r5asm", "build", EventKind::BuildStarted, None, "assembly build started",
        details_object([("tool", "riscv_asm_lib".into()), ("version", env!("CARGO_PKG_VERSION").into())]));
    let run = Rc::new(RefCell::new(Run {
        context: context.clone(),
        options: options.clone(),
        failure: Failure::default(),
        artifacts: Vec::new(),
    }));
    let mut result = context.scope("r5asm", "build", Some(start), || {
        scope(Active { run: run.clone(), input: None, origin: None }, operation)
    });
    if let Err(error) = &result {
        record_failure(&run, error);
    }

    let mut report_directory = None;
    if let Some(root) = &options.report_root {
        context.redact_path(&root.to_string_lossy());
        match write_artifacts(root, &run) {
            Ok(directory) => report_directory = Some(directory),
            Err(error) => report_error(&context, "create report directory or artifact", &error),
        }
    } else if options.artifacts {
        report_error(&context, "configure artifacts", &io::Error::new(io::ErrorKind::InvalidInput, "artifacts require a report_root"));
    }

    apply_reporting_failure(&context, &mut result);
    if options.console {
        let report = context.report(options.export.include_source_text);
        if let Err(error) = render_console(&report) {
            report_error(&context, "write console diagnostics", &error);
            apply_reporting_failure(&context, &mut result);
        }
    }
    context.finish(result.is_ok());
    if let Some(directory) = &report_directory {
        let report = context.report(options.export.include_source_text);
        if let Err(error) = write_report(directory, &report, options.export) {
            report_error(&context, "write report events or summary", &error);
            apply_reporting_failure(&context, &mut result);
        }
    }
    BuildOutcome {
        result,
        report: context.report(options.export.include_source_text),
        report_directory,
    }
}

/// Contributes assembler events to an owner's context without finishing that build.
pub fn in_context<T>(context: &BuildContext, operation: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    if active().is_some_and(|frame| frame.run.borrow().context.same_build(context)) {
        return operation();
    }
    let run = Rc::new(RefCell::new(Run {
        context: context.clone(),
        options: ReportOptions { trace: context.trace_enabled(), ..ReportOptions::default() },
        failure: Failure::default(),
        artifacts: Vec::new(),
    }));
    let result = context.in_phase("r5asm", "assembly", || {
        scope(Active { run: run.clone(), input: None, origin: None }, operation)
    });
    if let Err(error) = &result {
        record_failure(&run, error);
    }
    result
}

pub(crate) fn legacy<T>(operation: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    if active().is_some() {
        operation()
    } else if let Some(context) = core_utils::diagnostics::current_context() {
        in_context(&context, operation)
    } else {
        let console = core_utils::diagnostics::current_reporter().is_none();
        with_report(&ReportOptions { console, ..ReportOptions::default() }, operation).result
    }
}

pub(crate) fn phase<T>(name: &str, operation: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    let Some(frame) = active() else { return operation() };
    let context = frame.run.borrow().context.clone();
    let previous = frame.run.borrow().failure.clone();
    let result = context.in_phase("r5asm", name, || {
        let result = operation();
        if result.is_err() {
            let mut run = frame.run.borrow_mut();
            if run.failure.parent.is_none() {
                run.failure.parent = core_utils::diagnostics::current_span();
            }
        }
        result
    });
    if result.is_err() {
        frame.run.borrow_mut().failure.phase.get_or_insert_with(|| name.to_string());
    } else {
        frame.run.borrow_mut().failure = previous;
    }
    result
}

pub(crate) fn metadata(config: &super::code_gen_config::CodeGenConfiguration, output: Option<&str>) {
    if let Some(frame) = active() {
        let context = frame.run.borrow().context.clone();
        if let Some(path) = output {
            context.redact_path(path);
        }
        core_utils::diagnostics::event(EventKind::Message, "assembly configuration", || details_object([
            ("target_bytes", (*config.get_build_target()).into()),
            ("compact", config.get_optimize_to_compact_code().into()),
            ("output_path", output.into()),
        ]));
    }
}

pub(crate) fn with_source<T>(name: &str, text: &str, origin: Option<SourceSpan>, f: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    let Some(mut frame) = active() else { return f() };
    if frame.input.as_ref().is_some_and(|input| input.pointer == text.as_ptr() as usize && input.length == text.len()) {
        return f();
    }
    let context = frame.run.borrow().context.clone();
    let source = context.register_source(name, text, origin.or_else(|| frame.origin.clone()));
    frame.input = Some(Input {
        pointer: text.as_ptr() as usize,
        length: text.len(),
        segments: vec![Segment { start: 0, end: text.len(), source }],
        expansion: None,
    });
    scope(frame, f)
}

pub(crate) fn with_sources<T>(units: &[(String, &str)], text: &str, f: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    let Some(mut frame) = active() else { return f() };
    let context = frame.run.borrow().context.clone();
    let mut start = 0;
    let mut segments = Vec::new();
    for (index, (name, content)) in units.iter().enumerate() {
        if index != 0 { start += 4; }
        let source = context.register_source(name, content, None);
        segments.push(Segment { start, end: start + content.len(), source });
        start += content.len();
    }
    if start != text.len() {
        return Err(AsmError::GeneralError((file!(), line!()).into(), "combined source map does not match input".to_string()));
    }
    frame.input = Some(Input { pointer: text.as_ptr() as usize, length: text.len(), segments, expansion: None });
    scope(frame, f)
}

pub(crate) fn with_expanded_source<T>(
    original: &str, expanded: &str, chunks: Vec<ExpansionChunk>, f: impl FnOnce() -> Result<T, AsmError>,
) -> Result<T, AsmError> {
    let Some(mut frame) = active() else { return f() };
    if let Some(input) = &mut frame.input {
        if input.pointer == original.as_ptr() as usize && input.length == original.len() {
            input.pointer = expanded.as_ptr() as usize;
            input.length = expanded.len();
            input.expansion = Some(Rc::new(ExpansionMap { original_length: original.len(), chunks }));
            return scope(frame, f);
        }
    }
    f()
}

pub(crate) fn source_span(input: &str, start: usize, end: usize) -> Result<Option<SourceSpan>, AsmError> {
    let Some(frame) = active() else { return Ok(None) };
    let Some(mapping) = frame.input else { return Ok(None) };
    if mapping.pointer != input.as_ptr() as usize || mapping.length != input.len() {
        return Ok(None);
    }
    let (start, end) = if let Some(expansion) = &mapping.expansion {
        if start == mapping.length {
            (expansion.original_length, expansion.original_length)
        } else {
            let index = expansion.chunks.partition_point(|chunk| chunk.expanded.end <= start);
            let chunk = expansion.chunks.get(index).ok_or_else(||
                AsmError::GeneralError((file!(), line!()).into(), "missing assembly expansion source range".to_string()))?;
            if chunk.generated {
                (chunk.source.start, chunk.source.end)
            } else {
                let original_start = chunk.source.start + start - chunk.expanded.start;
                let original_end = chunk.source.start + end.min(chunk.expanded.end) - chunk.expanded.start;
                (original_start, original_end)
            }
        }
    } else {
        (start, end)
    };
    let segment = mapping.segments.iter().find(|segment| segment.start <= start && start <= segment.end);
    match segment {
        Some(segment) => frame.run.borrow().context.source_span(
            segment.source, start - segment.start, end.min(segment.end) - segment.start,
        ).map(Some).map_err(|error| io_error("map source span", "<source map>", error)),
        None => Ok(None),
    }
}

pub(crate) fn pair_span(pair: &pest::iterators::Pair<'_, super::r5asm_pest::Rule>) -> Result<Option<SourceSpan>, AsmError> {
    let span = pair.as_span();
    source_span(span.get_input(), span.start(), span.end())
}

pub(crate) fn note_source(source: Option<SourceSpan>) {
    if let Some(frame) = active() {
        if frame.run.borrow().failure.source.is_none() {
            frame.run.borrow_mut().failure.source = source;
        }
    }
}

pub(crate) fn note_container_source(source: Option<SourceSpan>) {
    if let Some(frame) = active() {
        if frame.run.borrow().failure.code.is_none() {
            note_source(source);
        }
    }
}

pub(crate) fn at_source<T>(source: Option<SourceSpan>, f: impl FnOnce() -> Result<T, AsmError>) -> Result<T, AsmError> {
    let result = f();
    if result.is_err() {
        note_source(source);
    }
    result
}

pub(crate) fn with_origin<T>(origin: Option<SourceSpan>, f: impl FnOnce() -> T) -> T {
    match active() {
        Some(mut frame) => {
            frame.origin = origin;
            scope(frame, f)
        }
        None => f(),
    }
}

pub(crate) fn replacements(
    original: &super::r5asm_pest::SectionItem2, mut items: Vec<super::r5asm_pest::SectionItem2>, rule: &str,
) -> Vec<super::r5asm_pest::SectionItem2> {
    for item in &mut items {
        item.set_source(original.get_source().cloned());
    }
    if !items.is_empty() {
        use core_utils::traits::generate_code::GenerateCode;
        transformation(original.get_source().cloned(), rule, || {
            let size = |item: &super::r5asm_pest::SectionItem2| match item.get_item().get_size() {
                Ok(bytes) => details_object([("bytes", bytes.into())]),
                Err(error) => details_object([("unavailable", error.get_error_message().into())]),
            };
            details_object([
                ("before_source_text", original.get_item().generate_code_string().into()),
                ("after_source_text", items.iter().map(|item| item.get_item().generate_code_string()).collect::<Vec<_>>().into()),
                ("before_opcode", original.get_inc().map(|inc| inc.get_instruction_name()).into()),
                ("after_opcodes", items.iter().map(|item| item.get_inc().map(|inc| inc.get_instruction_name())).collect::<Vec<_>>().into()),
                ("before_size", size(original)),
                ("after_sizes", items.iter().map(size).collect::<Vec<_>>().into()),
                ("offset", original.get_offset().into()),
            ])
        });
    }
    items
}

pub(crate) fn note_failure(code: &str, message: &str, source: Option<SourceSpan>, cause: Option<String>) {
    if let Some(frame) = active() {
        let mut run = frame.run.borrow_mut();
        if run.failure.code.is_none() {
            run.failure.code = Some(code.to_string());
            run.failure.message = Some(message.to_string());
            run.failure.source = source;
            run.failure.cause = cause;
        }
    }
}

pub(crate) fn io_error(operation: &str, path: &str, error: io::Error) -> AsmError {
    if let Some(frame) = active() {
        frame.run.borrow().context.redact_path(path);
    }
    note_failure("ASM_IO", &format!("{operation} failed"), None, Some(format!("{:?}: {error}", error.kind())));
    if let Some(frame) = active() {
        let mut run = frame.run.borrow_mut();
        if run.failure.io.is_none() {
            run.failure.io = Some(details_object([
                ("operation", operation.into()),
                ("path", path.into()),
                ("kind", format!("{:?}", error.kind()).into()),
                ("os_error", error.raw_os_error().into()),
            ]));
        }
    }
    AsmError::io_error(operation, path, error)
}

pub(crate) fn read_source(path: &str) -> Result<String, AsmError> {
    phase("load", || core_utils::filesystem::read_text_file(path).map_err(|error| io_error("read source", path, error)))
}

pub(crate) fn artifact(name: &str, bytes: impl FnOnce() -> Vec<u8>) {
    if let Some(frame) = active() {
        if frame.run.borrow().options.artifacts {
            frame.run.borrow_mut().artifacts.push((name.to_string(), bytes()));
        }
    }
}

pub(crate) fn artifacts_enabled() -> bool {
    active().is_some_and(|frame| frame.run.borrow().options.artifacts)
}

pub(crate) fn transformation(source: Option<SourceSpan>, rule: &str, details: impl FnOnce() -> Value) {
    core_utils::diagnostics::event_with_source(EventKind::Transformation, rule, source, details);
}

fn error_code(error: &AsmError) -> &'static str {
    match error {
        AsmError::IOError | AsmError::IOErrorWithContext { .. } => "ASM_IO",
        AsmError::NoFound(..) => "ASM_NOT_FOUND",
        AsmError::NotSupportedOperation(..) => "ASM_UNSUPPORTED",
        AsmError::ConversionFailed(..) | AsmError::ConverstionError(..) => "ASM_CONVERSION",
        AsmError::MissingCase(..) | AsmError::ParsingConversionError(..) => "ASM_PARSE",
        _ => "ASM_SEMANTIC",
    }
}

fn record_failure(run: &Rc<RefCell<Run>>, error: &AsmError) {
    let run = run.borrow();
    let failure = &run.failure;
    run.context.diagnostic(Event {
        schema_version: SCHEMA_VERSION,
        build_id: String::new(),
        sequence: 0,
        parent: failure.parent,
        component: "r5asm".to_string(),
        phase: failure.phase.clone().unwrap_or_else(|| "build".to_string()),
        kind: EventKind::Diagnostic,
        severity: Some(Severity::Error),
        code: Some(failure.code.clone().unwrap_or_else(|| error_code(error).to_string())),
        message: failure.message.clone().unwrap_or_else(|| error.get_error_message()),
        source: failure.source.clone(),
        implementation: error.get_error_location().map(|location| ImplementationLocation { file: location.0.clone(), line: location.1, column: 0 }),
        details: details_object([("cause", failure.cause.clone().into()), ("io", failure.io.clone().into())]),
        context: Vec::new(),
    });
}

fn report_error(context: &BuildContext, operation: &str, error: &io::Error) {
    context.reporting_failure(operation, error);
    let event = Event {
        schema_version: SCHEMA_VERSION, build_id: String::new(), sequence: 0, parent: None,
        component: "r5asm".to_string(), phase: "report".to_string(), kind: EventKind::Diagnostic,
        severity: Some(Severity::Error), code: Some("ASM_REPORT_IO".to_string()),
        message: format!("{operation}: {error}"), source: None, implementation: None,
        details: details_object([("operation", operation.into()), ("io_kind", format!("{:?}", error.kind()).into())]),
        context: Vec::new(),
    };
    context.push(event);
}

fn apply_reporting_failure<T>(context: &BuildContext, result: &mut Result<T, AsmError>) {
    let report = context.report(false);
    if result.is_ok() && !report.reporting_failures.is_empty() {
        *result = Err(AsmError::GeneralError((file!(), line!()).into(),
            format!("assembly reporting failed: {}", report.reporting_failures[0].message)));
    }
}

fn write_artifacts(root: &Path, run: &Rc<RefCell<Run>>) -> io::Result<PathBuf> {
    let run = run.borrow();
    fs::create_dir_all(root)?;
    let directory = root.join(&run.context.report(false).build_id);
    fs::create_dir(&directory)?;
    run.context.redact_path(&directory.to_string_lossy());
    if !run.artifacts.is_empty() {
        let artifact_root = directory.join("artifacts");
        fs::create_dir(&artifact_root)?;
        for (index, (name, bytes)) in run.artifacts.iter().enumerate() {
            let path = artifact_root.join(format!("{index:04}-{name}"));
            let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
            file.write_all(bytes)?;
            file.flush()?;
            let path = path.to_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "debug artifact path is not valid UTF-8")
            })?;
            run.context.event("r5asm", "report", EventKind::Artifact, None, "debug artifact written",
                details_object([("path", path.into()), ("bytes", bytes.len().into())]));
        }
    }
    Ok(directory)
}

fn write_report(directory: &Path, report: &BuildReport, options: ExportOptions) -> io::Result<()> {
    let events = OpenOptions::new().write(true).create_new(true).open(directory.join("events.jsonl"))?;
    report.write_events(&mut JsonlSink::new(BufWriter::new(events)), options)?;
    let summary = File::create(directory.join("summary.json"))?;
    report.write_summary(BufWriter::new(summary), options)
}

fn render_console(report: &BuildReport) -> io::Result<()> {
    for event in &report.events {
        if event.kind == EventKind::Diagnostic {
            let location = event.source.as_ref().and_then(|span| {
                report.sources.iter().find(|source| source.id == span.source_id)
                    .map(|source| format!("{}:{}:{}: ", source.name, span.start.line, span.start.column))
            }).unwrap_or_default();
            writeln!(io::stderr().lock(), "{location}{}: {}", event.code.as_deref().unwrap_or("ASM"), event.message)?;
        } else if event.kind == EventKind::Message && event.severity.is_some() {
            match event.severity {
                Some(Severity::Info) => writeln!(io::stdout().lock(), "Info: {}", event.message)?,
                _ => writeln!(io::stderr().lock(), "{:?}: {}", event.severity, event.message)?,
            }
        }
    }
    Ok(())
}
