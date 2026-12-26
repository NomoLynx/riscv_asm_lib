use std::{collections::HashMap, ops::Range};

use pest::{iterators::Pair, Parser, Span};

use super::{
    asm_error::AsmError,
    diagnostics::{self, ExpansionChunk},
    r5asm_pest::{pair_to_i64, R5AsmParser, Rule},
};

pub(super) struct Expansion {
    pub(super) text: String,
    pub(super) chunks: Vec<ExpansionChunk>,
}

struct Definition<'a> {
    name: &'a str,
    parameters: Vec<&'a str>,
    start: Span<'a>,
    body: Vec<Pair<'a, Rule>>,
}

struct Conditional {
    outer_active: bool,
    matches: bool,
    else_seen: bool,
}

fn error(span: Span<'_>, message: &str) -> AsmError {
    let source = diagnostics::source_span(span.get_input(), span.start(), span.end());
    let source = match source {
        Ok(source) => source,
        Err(error) => return error,
    };
    diagnostics::note_failure("ASM_GNU_MACRO", message, source, None);
    AsmError::GeneralError((file!(), line!()).into(),
        format!("GNU macro at line {}: {message}", span.start_pos().line_col().0))
}

fn head_and_operands(code: &str) -> (&str, &str) {
    let code = code.trim_ascii();
    let end = code.find(char::is_whitespace).unwrap_or(code.len());
    (&code[..end], code[end..].trim_ascii())
}

fn words(text: &str) -> Option<Vec<&str>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let mut words = Vec::new();
    for group in text.split(',') {
        if group.trim_ascii().is_empty() {
            return None;
        }
        words.extend(group.split_ascii_whitespace());
    }
    Some(words)
}

fn is_name(word: &str) -> bool {
    let mut bytes = word.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn parse_constant(rule: Rule, text: &str) -> Result<i64, AsmError> {
    let value = R5AsmParser::parse(rule, text).ok()
        .and_then(|mut pairs| pairs.next())
        .and_then(|pair| pair.into_inner().next())
        .ok_or_else(|| AsmError::GeneralError((file!(), line!()).into(), format!("invalid integer constant '{text}'")))?;
    pair_to_i64(&value)
}

fn append(out: &mut String, fragment: &str, budget: &mut usize, span: Span<'_>) -> Result<(), AsmError> {
    *budget = budget.checked_sub(fragment.len())
        .ok_or_else(|| error(span, "macro expansion exceeds 16 MiB"))?;
    out.push_str(fragment);
    Ok(())
}

impl Definition<'_> {
    fn expand(
        &self, at: Span<'_>, args: &str, definitions: &HashMap<&str, Definition<'_>>, budget: &mut usize,
    ) -> Result<String, AsmError> {
        let args = words(args).filter(|args| args.len() == self.parameters.len())
            .ok_or_else(|| error(at, &format!("'{}' expects {} positional arguments", self.name, self.parameters.len())))?;
        for arg in &args {
            parse_constant(Rule::gnu_macro_argument, arg)
                .map_err(|_| error(at, &format!("'{}' requires integer literal arguments, got '{arg}'", self.name)))?;
        }

        let mut out = String::new();
        let mut conditions: Vec<Conditional> = Vec::new();
        let mut active = true;
        for code in &self.body {
            let span = code.as_span();
            let (head, rest) = head_and_operands(span.as_str());
            match head {
                ".if" | ".ifeq" | ".ifne" => {
                    let matches = if active {
                        let expanded = self.substitute(code, &args, budget)?;
                        let (_, expr) = head_and_operands(&expanded);
                        let value = parse_constant(Rule::gnu_macro_condition, expr)
                            .map_err(|why| error(span, &format!("invalid {head} expression '{expr}': {why}")))?;
                        (value == 0) == (head == ".ifeq")
                    } else {
                        false
                    };
                    conditions.push(Conditional { outer_active: active, matches, else_seen: false });
                    active &= matches;
                }
                ".else" => {
                    let condition = conditions.last_mut().filter(|c| !c.else_seen && rest.is_empty())
                        .ok_or_else(|| error(span, "unexpected .else in macro"))?;
                    condition.else_seen = true;
                    active = condition.outer_active && !condition.matches;
                }
                ".endif" => {
                    let condition = conditions.pop().filter(|_| rest.is_empty())
                        .ok_or_else(|| error(span, "unexpected .endif in macro"))?;
                    active = condition.outer_active;
                }
                _ if active => {
                    let line = self.substitute(code, &args, budget)?;
                    if definitions.contains_key(head_and_operands(&line).0) {
                        return Err(error(span, "nested macro invocations are not supported"));
                    }
                    out.push_str(&line);
                    append(&mut out, "\n", budget, span)?;
                }
                _ => {}
            }
        }
        if !conditions.is_empty() {
            return Err(error(self.start, "macro has an unterminated conditional"));
        }
        Ok(out)
    }

    fn substitute(&self, code: &Pair<'_, Rule>, args: &[&str], budget: &mut usize) -> Result<String, AsmError> {
        let span = code.as_span();
        let input = span.get_input();
        let mut cursor = span.start();
        let mut out = String::new();
        for parameter in code.clone().into_inner().filter(|part| part.as_rule() == Rule::gnu_macro_parameter) {
            let reference = parameter.as_span();
            let name = &reference.as_str()[1..];
            let index = self.parameters.iter().position(|param| *param == name)
                .ok_or_else(|| error(reference, &format!("unknown parameter '\\{name}' in '{}'", self.name)))?;
            append(&mut out, &input[cursor..reference.start()], budget, span)?;
            append(&mut out, args[index], budget, span)?;
            cursor = reference.end();
        }
        append(&mut out, &input[cursor..span.end()], budget, span)?;
        Ok(out)
    }
}

impl Expansion {
    fn append(&mut self, text: &str, source: Range<usize>, generated: bool) {
        if !text.is_empty() {
            let start = self.text.len();
            self.text.push_str(text);
            self.chunks.push(ExpansionChunk { expanded: start..self.text.len(), source, generated });
        }
    }
}

pub(super) fn expand(input: &str) -> Result<Option<Expansion>, AsmError> {
    if !input.contains(".macro") {
        return Ok(None);
    }
    let mut parsed = R5AsmParser::parse(Rule::gnu_macro_source, input).map_err(|why| {
        let pos = match why.location {
            pest::error::InputLocation::Pos(pos) => pos,
            pest::error::InputLocation::Span((start, _)) => start,
        };
        let at = Span::new(input, pos, pos).expect("Pest reports valid source offsets");
        error(at, &format!("cannot tokenize assembly: {why}"))
    })?;
    let program = parsed.next().expect("gnu_macro_source produces one pair");
    let mut definitions = HashMap::new();
    let mut in_definition: Option<Definition<'_>> = None;
    let mut expansion = Expansion { text: String::new(), chunks: Vec::new() };
    let mut cursor = 0;
    let mut budget = 16 * 1024 * 1024;
    for statement in program.into_inner().filter(|pair| pair.as_rule() == Rule::gnu_macro_statement) {
        let span = statement.as_span();
        let code = statement.into_inner().next().expect("statement contains its code");
        let (head, args) = head_and_operands(code.as_str());
        match head {
            ".macro" => {
                if in_definition.is_some() {
                    return Err(error(span, "nested .macro definitions are not supported"));
                }
                let mut signature = words(args).filter(|args| !args.is_empty() && args.iter().all(|word| is_name(word)))
                    .ok_or_else(|| error(span, "expected a macro name and optional parameter names"))?;
                let name = signature.remove(0);
                if definitions.contains_key(name) {
                    return Err(error(span, &format!("duplicate macro '{name}'")));
                }
                if signature.iter().enumerate().any(|(index, param)| signature[..index].contains(param)) {
                    return Err(error(span, &format!("duplicate parameter in macro '{name}'")));
                }
                in_definition = Some(Definition { name, parameters: signature, start: span, body: Vec::new() });
            }
            ".endm" => {
                let definition = in_definition.take().filter(|_| args.is_empty())
                    .ok_or_else(|| error(span, "unexpected .endm"))?;
                let start = definition.start.start();
                expansion.append(&input[cursor..start], cursor..start, false);
                cursor = span.end();
                definitions.insert(definition.name, definition);
            }
            _ => {
                if let Some(definition) = &mut in_definition {
                    definition.body.push(code);
                } else if let Some(definition) = definitions.get(head) {
                    let replacement = definition.expand(span, args, &definitions, &mut budget)?;
                    expansion.append(&input[cursor..span.start()], cursor..span.start(), false);
                    expansion.append(&replacement, span.start()..span.end(), true);
                    cursor = span.end();
                }
            }
        }
    }
    if let Some(definition) = in_definition {
        return Err(error(definition.start, &format!("unterminated macro '{}'", definition.name)));
    }
    if cursor == 0 {
        return Ok(None);
    }
    expansion.append(&input[cursor..], cursor..input.len(), false);
    Ok(Some(expansion))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::r5asm::{
        assembler::{parse_asm, parse_asm_with_report},
        code_gen_config::CodeGenConfiguration,
        diagnostics::ReportOptions,
        object_file::compile_relocatable,
    };

    #[test]
    fn positional_macros_expand_nested_conditionals_and_label_suffixes() {
        let source = r#"
.text
.macro choose i n
  .if \i+1-\n
    addi a0,a0,\n
    .ifne \i
      not_an_instruction
    .else
      j .Ldone\i
    .endif
  .else
    .ifeq \i-1
      addi a0,a0,7
    .endif
  .endif
  .Ldone\i:
.endm
entry:
  choose 0 2 # comment with ; .endm
  choose 1, 2
  ret
.data
  .string "keep # ; .macro"
"#;
        let expected = ".text\nentry:\n addi a0,a0,2\n j .Ldone0\n.Ldone0:\n\
                       addi a0,a0,7\n.Ldone1:\n ret\n.data\n .string \"keep # ; .macro\"\n";
        let assemble = |text| {
            let mut config = CodeGenConfiguration::default();
            let program = parse_asm(text, &mut config).unwrap();
            compile_relocatable(&program, &HashSet::from(["entry".into()]), &[], &mut config).unwrap()
        };
        assert_eq!(assemble(source), assemble(expected));
    }

    #[test]
    fn macro_errors_reference_the_original_source() {
        let prefixes = ".text\n.macro test count\n  unrecognized_opcode\n  .if \\count\n  .endif\n.endm\n";
        let mut config = CodeGenConfiguration::default();
        let options = ReportOptions::default();
        let outcome = parse_asm_with_report(&format!("{prefixes}\n test 1\n"), &mut config, &options);
        assert!(outcome.result.is_err());
        let failure = outcome.report.events.iter().find(|event| event.code.as_deref() == Some("ASM_PARSE")).unwrap();
        assert_eq!(failure.source.as_ref().unwrap().start.line, 8);

        let outcome = parse_asm_with_report(&format!("{prefixes} test\n"), &mut config, &options);
        assert!(outcome.result.unwrap_err().to_string().contains("expects 1 positional arguments"));
        let failure = outcome.report.events.iter().find(|event| event.code.as_deref() == Some("ASM_GNU_MACRO")).unwrap();
        assert_eq!(failure.source.as_ref().unwrap().start.line, 7);
    }
}
