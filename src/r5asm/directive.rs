use pest::{iterators::Pair, Parser};
use core_utils::string::*;
use core_utils::number::*;
use parser_lib::expr_lang::*;
use parser_lib::expr_lang::expression_lang_pest::Rule as ExpressionRule;
use parser_lib::string_format::formatted_string::FormattedString;

use super::asm_error::AsmError;
use core_utils::traits::generate_code::GenerateCode;
use super::{code_gen_config::CodeGenConfiguration, machinecode::MachineCode, r5asm_pest::Rule};

/// Represents the names of directives in R5ASM assembly language.
/// These directives are used to control the assembly process, define data, and set various options.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DirectiveName {
    Align,
    File,
    Globl,
    Weak,
    Local,
    Common,
    Ident,
    Size,
    String,
    ASCIIZ,
    Equ,
    Option,
    Byte,
    TwoByte,
    FourByte,
    EightByte,
    Short,
    Long,
    Quad,
    Half,
    Float,
    Double,
    DWord,
    Word,
    DtpRelWord,
    DtpRelDWorld,
    SLEB128,
    ULEB128,
    P2Align,
    BAlign,
    Zero,
    Space,
    VariantCC,
    Attribute,
    End,
    Extern,
    Type,
}

impl DirectiveName {
    pub fn from_str(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            ".align" => DirectiveName::Align,
            ".file" => DirectiveName::File,
            ".local" => DirectiveName::Local,
            ".globl" | ".global" => DirectiveName::Globl,
            ".weak" => DirectiveName::Weak,
            ".common" => DirectiveName::Common,
            ".comm" => DirectiveName::Common,
            ".ident" => DirectiveName::Ident,
            ".size" => DirectiveName::Size,
            ".string" => DirectiveName::String,
            ".asciz" => DirectiveName::ASCIIZ,
            ".equ" => DirectiveName::Equ,
            ".option" => DirectiveName::Option,
            ".byte" => DirectiveName::Byte,
            ".2byte" => DirectiveName::TwoByte,
            ".4byte" => DirectiveName::FourByte,
            ".8byte" => DirectiveName::EightByte,
            ".short" => DirectiveName::Short,
            ".long" => DirectiveName::Long,
            ".quad" => DirectiveName::Quad,
            ".half" => DirectiveName::Half,
            ".float" => DirectiveName::Float,
            ".double" => DirectiveName::Double,
            ".dword" => DirectiveName::DWord,
            ".word" => DirectiveName::Word,
            ".dtprelword" => DirectiveName::DtpRelWord,
            ".dtpreldword" => DirectiveName::DtpRelDWorld,
            ".sleb128" => DirectiveName::SLEB128,
            ".uleb128" => DirectiveName::ULEB128,
            ".p2align" => DirectiveName::P2Align,
            ".balign" => DirectiveName::BAlign,
            ".space" => DirectiveName::Space,
            ".zero" => DirectiveName::Zero,
            ".variant_cc" => DirectiveName::VariantCC,
            ".attribute" => DirectiveName::Attribute,
            ".end" => DirectiveName::End,
            ".extern" => DirectiveName::Extern,
            ".type" => DirectiveName::Type,
            _ => panic!("Unknown directive name: {}", name),
        }
    }

    pub fn is_string_based(&self) -> bool {
        match self {
            DirectiveName::File |
            DirectiveName::String |
            DirectiveName::ASCIIZ => true,
            _ => false,
        }
    }
}

impl GenerateCode for DirectiveName {
    fn generate_code_string(&self) -> String {
        let name = match self {
            DirectiveName::Align => ".align",
            DirectiveName::File => ".file",
            DirectiveName::Globl => ".globl",
            DirectiveName::Weak => ".weak",
            DirectiveName::Local => ".local",
            DirectiveName::Common => ".common",
            DirectiveName::Ident => ".ident",
            DirectiveName::Size => ".size",
            DirectiveName::String => ".string",
            DirectiveName::ASCIIZ => ".asciz",
            DirectiveName::Equ => ".equ",
            DirectiveName::Option => ".option",
            DirectiveName::Byte => ".byte",
            DirectiveName::TwoByte => ".2byte",
            DirectiveName::FourByte => ".4byte",
            DirectiveName::EightByte => ".8byte",
            DirectiveName::Short => ".short",
            DirectiveName::Long => ".long",
            DirectiveName::Quad => ".quad",
            DirectiveName::Half => ".half",
            DirectiveName::Float => ".float",
            DirectiveName::Double => ".double",
            DirectiveName::DWord => ".dword",
            DirectiveName::Word => ".word",
            DirectiveName::DtpRelWord => ".dtprelword",
            DirectiveName::DtpRelDWorld => ".dtpreldword",
            DirectiveName::SLEB128 => ".sleb128",
            DirectiveName::ULEB128 => ".uleb128",
            DirectiveName::P2Align => ".p2align",
            DirectiveName::BAlign => ".balign",
            DirectiveName::Zero => ".zero",
            DirectiveName::Space => ".space",
            DirectiveName::VariantCC => ".variant_cc",
            DirectiveName::Attribute => ".attribute",
            DirectiveName::End => ".end",
            DirectiveName::Extern => ".extern",
            DirectiveName::Type => ".type",
        };

        name.to_string()
    }
}

impl From<&str> for DirectiveName {
    fn from(value: &str) -> Self {
        DirectiveName::from_str(value)
    }
}

impl From<String> for DirectiveName {
    fn from(value: String) -> Self {
        value.as_str().into()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Directive {
    inc_name : DirectiveName,

    /// the parameters of the directive, for .align it's value can be changed
    parameters : Vec<String>,
}

/// Parse a quoted assembly string. `FormattedString` reads `{0}` as a format argument and
/// rejects an empty literal; assembly strings have neither rule.
fn parse_string_literal(literal: &str) -> Result<String, AsmError> {
    if literal == "\"\"" {
        return Ok(String::new());
    }
    let mut escaped = String::with_capacity(literal.len());
    let mut after_backslash = false;
    for c in literal.chars() {
        if c == '{' && !after_backslash {
            escaped.push('\\');
        }
        escaped.push(c);
        after_backslash = c == '\\' && !after_backslash;
    }
    FormattedString::parse(&escaped)
        .and_then(|text| text.process(&Vec::default()))
        .map_err(|error| AsmError::ConversionFailed(
            (file!(), line!()).into(),
            format!("invalid string literal {literal}: {error:?}"),
        ))
}

impl Directive {
    pub fn new(name:&str, parameters:Vec<String>) -> Option<Self> {
        let inc_name = name.into();
        let r = Self { inc_name, parameters };
        Some(r)
    }

    pub fn compute_expr_as_u64(expr_str:&String) -> String {
        let y = expr_to_clrobj(expr_str, None).unwrap();
        let yy = y.conv_u64().unwrap().u64().unwrap();
        format!("{yy}")
    }

    pub fn compute_expr_as_i64(expr_str:&String) -> String {
        let y = expr_to_clrobj(expr_str, None).unwrap();
        let yy = y.conv_i64().unwrap().i64().unwrap();
        format!("{yy}")
    }

    pub fn compute_expr_as_float(expr_str:&String) -> String {
        Self::floating_operand(expr_str, true).unwrap()
    }

    pub fn compute_expr_as_double(expr_str:&String) -> String {
        Self::floating_operand(expr_str, false).unwrap()
    }

    fn floating_operand(expr: &str, single: bool) -> Result<String, AsmError> {
        let expr = expr.trim();
        let literal = if single {
            expr.parse::<f32>().ok().map(|value| value.to_string())
        } else {
            expr.parse::<f64>().ok().map(|value| value.to_string())
        };
        if let Some(literal) = literal {
            return Ok(literal);
        }
        let invalid = |error: &dyn std::fmt::Debug| {
            AsmError::ConversionFailed((file!(), line!()).into(), format!("invalid floating operand '{expr}': {error:?}"))
        };
        let expression = BasicTypeParser::parse(ExpressionRule::expr, expr)
            .map_err(|error| invalid(&error))?.next().and_then(|pair| pair.into_inner().next())
            .ok_or_else(|| invalid(&"missing expression"))?;
        let value = compute_tenary_expression(&create_pratt(), expression, None)
            .map_err(|error| invalid(&error))?;
        if single {
            value.conv_f32().and_then(|value| value.f32()).map(|value| value.to_string())
        } else {
            value.conv_f64().and_then(|value| value.f64()).map(|value| value.to_string())
        }.map_err(|error| invalid(&error))
    }

    /// get size directive like .size label, size (for example: .size   add2, .-add2)
    pub fn get_size_directive(&self) -> Option<(String, String)> {
        match self.inc_name {
            DirectiveName::Size => {
                let name = self.parameters.iter().nth(0).unwrap().to_string();
                let value = self.parameters.iter().nth(1).unwrap().to_string();
                Some((name, value))
            }
            _ => None,
        }
    }

    pub fn get_type_directive(&self) -> Option<(String, String)> {
        match self.inc_name {
            DirectiveName::Type => {
                let name = self.parameters.iter().nth(0).unwrap().to_string();
                let value = self.parameters.iter().nth(1).unwrap().to_string();
                Some((name, value))
            }
            _ => None,
        }
    }

    pub fn from_pair(pair:&Pair<Rule>, _config:&mut CodeGenConfiguration) -> Result<Self, AsmError> {
        let inner = pair.to_owned().into_inner();
        let inner = match inner.clone().next() {
            Some(form) if form.as_rule() == Rule::weak_directive => form.into_inner(),
            _ => inner,
        };
        let inc_name_str = inner
                                .find_first_tagged("inc_name")
                                .ok_or(AsmError::NoFound((file!(), line!()).into(), format!("cannot find #inc_name = in {pair}, consider add #inc_name")))?
                                .as_str();
        
        let inc_name = DirectiveName::from(inc_name_str);
        let unsupported = match inc_name {
            DirectiveName::Common => Some("common symbols are not allocated; define the symbol in .bss with .zero"),
            DirectiveName::DtpRelWord | DirectiveName::DtpRelDWorld => Some("TLS DTP-relative relocations are not supported"),
            _ => None,
        };
        if let Some(reason) = unsupported {
            return Err(AsmError::NotSupportedOperation(
                (file!(), line!()).into(),
                format!("'{}' is not supported: {reason}", pair.as_str().trim()),
            ));
        }
        // The generic evaluator can recognize a letter-only address operand as NaN or infinity.
        let keep_address_label = |value: &str| {
            let value = value.trim();
            matches!(
                inc_name,
                DirectiveName::Word | DirectiveName::FourByte | DirectiveName::DWord
                    | DirectiveName::EightByte | DirectiveName::Quad | DirectiveName::Long
            )
                && value.bytes().all(|byte| byte.is_ascii_alphabetic())
                && value.parse::<f64>().is_ok()
        };
        let parameters = match inc_name {
            DirectiveName::ASCIIZ |
            DirectiveName::String => {
                inner.skip(1)
                    .map(|x| parse_string_literal(x.as_str()))
                    .collect::<Result<Vec<_>, AsmError>>()?
            }
            DirectiveName::TwoByte | 
            DirectiveName::FourByte |
            DirectiveName::EightByte |
            DirectiveName::Half | 
            DirectiveName::Word |           
            DirectiveName::Byte => {
                inner.skip(1)
                .map(|x| {
                    let expr_str = x.as_str().to_string();
                    if x.as_rule() == Rule::expression && !keep_address_label(&expr_str) {
                        if let Ok(y) = expr_to_clrobj(&expr_str, None) {
                            if y.is_invalid() {
                                expr_str
                            }
                            else {
                                y.conv_u64()
                                    .and_then(|v| v.u64())
                                    .map(|v| format!("{v}"))
                                    .unwrap_or(expr_str)
                            }
                        }
                        else {
                            expr_str
                        }
                    }
                    else {
                        expr_str
                    }
                })
                .collect::<Vec<_>>()
            }
            DirectiveName::Long |
            DirectiveName::Short => {
                inner.skip(1)
                    .map(|x| {
                        let expr_str = x.as_str().to_string();
                        if x.as_rule() == Rule::expression && !keep_address_label(&expr_str) {
                            Self::compute_expr_as_i64(&expr_str)
                        }
                        else {
                            expr_str
                        }
                    })
                    .collect::<Vec<_>>()
            }
            DirectiveName::Float | DirectiveName::Double =>
                inner.skip(1)
                    .map(|operand| Self::floating_operand(operand.as_str(), inc_name == DirectiveName::Float))
                    .collect::<Result<Vec<_>, AsmError>>()?,
            DirectiveName::Align => {
                inner.skip(1)
                    .map(|x| {
                        let expr_str = x.as_str().to_string();
                        if x.as_rule() == Rule::expression {
                            Self::compute_expr_as_u64(&expr_str)
                        }
                        else {
                            expr_str
                        }
                    })
                    .collect::<Vec<_>>()
            }
            _ => inner.skip(1)
                    .map(|x| {
                        let expr_str = x.as_str().to_string();
                        if x.as_rule() == Rule::expression && !keep_address_label(&expr_str) {
                            if let Ok(y) = expr_to_clrobj(&expr_str, None) {
                                if y.is_invalid() {
                                    return expr_str;
                                }
                            }

                            Self::compute_expr_as_i64(&expr_str)
                        }
                        else {
                            expr_str
                        }
                    })
                    .collect::<Vec<_>>(),
        };

        if inc_name == DirectiveName::P2Align
            && !parameters.first().is_some_and(|value| get_u32_from_str(value).is_ok_and(|power| power < u32::BITS))
        {
            return Err(AsmError::GeneralError((file!(), line!()).into(), ".p2align expects a power in [0, 31]".to_string()));
        }
        let r = Self::new(&inc_name_str, parameters)
            .ok_or(AsmError::NoFound((file!(), line!()).into(), format!("cannot create directive from {pair} with inc_name {inc_name_str}")))?;
        Ok(r)
    }

    pub fn get_directive_size(&self) -> Result<usize, AsmError> {
        match self.inc_name {
            DirectiveName::Align | DirectiveName::P2Align => if self.parameters.len() <2 { Ok(0) }
                else { self.parameters[1].parse::<usize>()
                        .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), format!("cannot convert {} to usize", self.parameters[1]))) },
            DirectiveName::File => Ok(0),
            DirectiveName::Globl | DirectiveName::Weak => Ok(0),
            DirectiveName::Local => Ok(0),
            DirectiveName::Common => Ok(0),
            DirectiveName::Ident => Ok(0),
            DirectiveName::Size => Ok(0),
            DirectiveName::String => Ok(self.parameters.iter().fold(0, |acc, x| acc + x.len() + 1)),  //plus one because extra \0 is inserted at end
            DirectiveName::ASCIIZ => Ok(self.parameters.iter().fold(0, |acc, x| acc + x.len() + 1)),  //plus one because extra \0 is inserted at end
            DirectiveName::Equ => Ok(0),
            DirectiveName::Option => Ok(0),
            DirectiveName::Byte => Ok(self.parameters.len()),
            DirectiveName::TwoByte => Ok(self.parameters.len() * 2),
            DirectiveName::FourByte => Ok(self.parameters.len() * 4),
            DirectiveName::EightByte => Ok(self.parameters.len() * 8),
            DirectiveName::Short => Ok(self.parameters.len() * 2),
            DirectiveName::Long => Ok(self.parameters.len() * 4),
            DirectiveName::Quad => Ok(self.parameters.len() * 8),
            DirectiveName::Half => Ok(self.parameters.len() * 2),
            DirectiveName::Float => Ok(self.parameters.len() * 4),
            DirectiveName::Double => Ok(self.parameters.len() * 8),
            DirectiveName::DWord => Ok(self.parameters.len() * 8),
            DirectiveName::Word => Ok(self.parameters.len() * 4),
            DirectiveName::DtpRelWord => Ok(self.parameters.len() * 4),
            DirectiveName::DtpRelDWorld => Ok(self.parameters.len() * 8),
            DirectiveName::SLEB128 => Ok(self.parameters.len() * 16),
            DirectiveName::ULEB128 => Ok(self.parameters.len() * 16),
            DirectiveName::BAlign => Ok(0),
            DirectiveName::Space |
            DirectiveName::Zero => {
                let len_string = &self.parameters[0];
                let r = len_string.parse::<usize>()
                                .map_err(|_| AsmError::ConversionFailed((file!(), line!()).into(), format!("cannot convert {len_string} to usize")))?;
                Ok(r)
            }
            DirectiveName::VariantCC => Ok(0),
            DirectiveName::Attribute => Ok(0),
            DirectiveName::Extern => Ok(0),
            DirectiveName::End => Ok(0),
            DirectiveName::Type => Ok(0),
        }
    }

    pub fn get_machine_code(&self) -> Option<MachineCode> {
            match self.inc_name {
            DirectiveName::Long |
            DirectiveName::FourByte |
            DirectiveName::Word => {
                let data = self.parameters.iter()
                                                        .map(|x| { get_u64_from_str(x).unwrap() as u32} )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::EightByte |
            DirectiveName::DWord => {
                let data = self.parameters.iter()
                                                        .map(|x| { get_u64_from_str(x).unwrap() } )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::TwoByte |
            DirectiveName::Half |
            DirectiveName::Short => {
                let data = self.parameters.iter()
                                                        .map(|x: &String| { get_u64_from_str(x).unwrap() as u16} )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::Byte => {
                let data = self.parameters.iter()
                                                        .map(|x: &String| { get_u64_from_str(x).unwrap() as u8} )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::Float => {
                let data = self.parameters.iter()
                                                        .map(|x: &String| { x.parse::<f32>().unwrap() } )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::Double => {
                let data = self.parameters.iter()
                                                        .map(|x: &String| { x.parse::<f64>().unwrap() } )
                                                        .flat_map(|x| x.to_le_bytes().to_vec())
                                                        .collect::<Vec<_>>();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::String | DirectiveName::ASCIIZ => {
                let mut data = self.parameters.iter()
                                        .flat_map(|x| { x.as_bytes().to_vec() } )
                                        .collect::<Vec<_>>();
                data.push(0);
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::Space | 
            DirectiveName::Zero => {
                let size = usize::from_str_radix(self.parameters[0].as_str(), 10).ok()?;
                let data = vec![0; size].to_vec();
                Some(MachineCode::new_bytes(data))
            }
            DirectiveName::End => None,
            DirectiveName::Align | DirectiveName::P2Align => {
                if self.parameters.len() < 2 {
                    return None;
                }
                
                let size = usize::from_str_radix(self.parameters[1].as_str(), 10).ok()?;
                if size == 0 {
                    return None;
                }
                
                let data = vec![0; size].to_vec();
                Some(MachineCode::new_bytes(data))
            }
            _ => None,
        }
    }

    pub(crate) fn get_checked_word_data(&self, context: &dyn ExpressionContextTrait) -> Result<MachineCode, AsmError> {
        if self.inc_name != DirectiveName::Word {
            return Err(AsmError::GeneralError(
                (file!(), line!()).into(),
                "Only .word literal data is supported in opted-in Zcmt text".to_string(),
            ));
        }
        let mut bytes = Vec::new();
        for expression in &self.parameters {
            let evaluated = expr_to_clrobj(expression, Some(context)).map_err(|error| {
                AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("Cannot resolve text word '{expression}': {error:?}"),
                )
            })?;
            let value = evaluated.conv_u64().and_then(|value| value.u64()).map_err(|error| {
                AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("Cannot resolve text word '{expression}': {error:?}"),
                )
            })?;
            let word = u32::try_from(value).map_err(|_| {
                AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("Text word '{expression}' exceeds 32 bits"),
                )
            })?;
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        Ok(MachineCode::new_bytes(bytes))
    }

    pub fn get_equ(&self) -> Option<(&String, &String)> {
        match self.inc_name {
            DirectiveName::Equ => {
                let name = self.parameters.iter().nth(0).unwrap();
                let value = self.parameters.iter().nth(1).unwrap();
                Some((name, value))
            }
            _ => None,
        }
    }

    /// get directive name, like .equ, .file, .align, etc.
    pub fn get_name(&self) -> &DirectiveName {
        &self.inc_name
    }

    pub fn get_parameters(&self) -> &[String] {
        &self.parameters
    }

    pub(crate) fn get_parameters_mut(&mut self) -> &mut [String] {
        &mut self.parameters
    }

    /// true when the directive defines raw data bytes and should stay in data-like sections.
    pub fn is_data_definition_directive(&self) -> bool {
        matches!(
            self.inc_name,
            DirectiveName::String
                | DirectiveName::ASCIIZ
                | DirectiveName::Byte
                | DirectiveName::TwoByte
                | DirectiveName::FourByte
                | DirectiveName::EightByte
                | DirectiveName::Short
                | DirectiveName::Long
                | DirectiveName::Quad
                | DirectiveName::Half
                | DirectiveName::Float
                | DirectiveName::Double
                | DirectiveName::DWord
                | DirectiveName::Word
                | DirectiveName::DtpRelWord
                | DirectiveName::DtpRelDWorld
                | DirectiveName::SLEB128
                | DirectiveName::ULEB128
                | DirectiveName::Zero
                | DirectiveName::Space
        )
    }

    /// check if it is .extern directive
    pub fn is_extern(&self) -> bool {
        self.inc_name == DirectiveName::Extern
    }

    /// get align value as u32 option
    pub fn get_align(&self) -> Option<u32> {
        match self.get_name() {
            DirectiveName::Align | DirectiveName::P2Align => get_u32_from_str(& self.parameters[0]).ok(),
            _ => None,
        }
    }

    /// get global label name, e.g. for .globl directive
    pub fn get_global_label(&self) -> Option<&String> {
        if self.inc_name == DirectiveName::Globl {
            Some(self.parameters.iter().nth(0).unwrap())
        }
        else {
            None
        }
    }

    /// set align value
    pub fn set_align(&mut self, v:u32) {
        match self.get_name() {
            DirectiveName::Align | DirectiveName::P2Align => self.parameters = vec![v.to_string()],
            _ => ()
        }
    }

    /// get external label name, e.g. for .extern directive
    pub fn get_extern_label(&self) -> Option<&String> {
        if self.is_extern() {
            Some(self.parameters.iter().nth(0).unwrap())
        }
        else {
            None
        }
    }

    /// record computed alignment padding byte count in parameters[1] while preserving alignment power in parameters[0]
    pub fn set_padding_data(&mut self, size:u32) {
        let align_power = self.parameters.first().cloned().unwrap_or_else(|| "0".to_string());
        self.parameters = vec![align_power, size.to_string()];
    }

    pub(crate) fn p2align_padding(&self, text: bool) -> Result<Vec<u8>, AsmError> {
        let size = self.get_directive_size()?;
        if !text {
            return Ok(vec![0; size]);
        }
        if size % 4 != 0 {
            return Err(AsmError::GeneralError((file!(), line!()).into(),
                ".p2align text padding requires whole 4-byte NOPs".to_string()));
        }
        Ok([0x13, 0, 0, 0].repeat(size / 4))
    }

    /// replace parameter with new value
    pub fn replace_parameter(&mut self, old_value:&str, new_value:&str) {
        match self.get_name() {
            DirectiveName::Size => {
                for i in 0..self.parameters.len() {
                    let param = self.parameters[i].trim().to_string();
                    self.parameters[i] = param.replace(old_value, new_value);
                }
            }
            _ => {
                for i in 0..self.parameters.len() {
                    let current = self.parameters[i].trim().to_string();
                    if current == old_value {
                        self.parameters[i] = new_value.to_string();
                    }
                }
            }
        }
    }

    /// true when the directive currently references the given parameter token.
    pub fn contains_parameter(&self, value:&str) -> bool {
        match self.get_name() {
            DirectiveName::Size => {
                self.parameters.iter().any(|param| param.trim().contains(value))
            }
            _ => {
                self.parameters.iter().any(|param| param.trim() == value)
            }
        }
    }
}

impl GenerateCode for Directive {
    fn generate_code_string(&self) -> String {
        let parameters = if self.inc_name.is_string_based() {
                    self.parameters.iter()
                                .map(|x| format!("\"{}\"", x))
                                .collect::<Vec<_>>()
                                .join(", ")
                } else {
                    self.parameters.join(", ")
                };

        let r = format!("{} {}", self.inc_name.generate_code_string(), parameters);
        r
    }
}

impl std::fmt::Debug for Directive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // format the parameters as a comma-separated string
        let parameters = if self.inc_name.is_string_based() {
                    self.parameters.iter().map(|x| format!("\"{}\"", generate_escape_string(x))).collect::<Vec<_>>().join(", ")
                } else {
                    self.parameters.join(", ")
                };
                
        write!(f, "{}({})", self.inc_name.generate_code_string(), parameters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r5asm::assembler::parse_asm_use_default_config;

    fn string_parameters(source: &str) -> Vec<String> {
        let program = parse_asm_use_default_config(&format!(".text\n    ret\n.data\n{source}\n")).unwrap();
        program
            .get_sections()
            .iter()
            .flat_map(|section| section.get_all_items())
            .filter_map(|item| item.get_directive())
            .filter(|directive| directive.get_name().is_string_based())
            .flat_map(|directive| directive.get_parameters().to_vec())
            .collect()
    }

    #[test]
    fn grammar_and_printer_agree_on_directive_names() {
        let grammar = include_str!("r5asm.pest");
        let spellings: Vec<&str> = grammar
            .lines()
            .filter(|line| line.contains("_directive_name = {") || line.starts_with("end_directive"))
            .flat_map(|line| line.split('"').skip(1).step_by(2))
            .collect();
        assert!(spellings.len() > 30, "{spellings:?}");
        for spelling in &spellings {
            let name = DirectiveName::from_str(spelling);
            let printed = name.generate_code_string();
            assert!(spellings.contains(&printed.as_str()), "{spelling} prints as {printed}");
            assert_eq!(DirectiveName::from_str(&printed), name);
        }
    }

    #[test]
    fn unsupported_directives_are_reported() {
        for source in [".comm buf, 8, 8", ".common buf, 8", ".dtprelword x", ".dtpreldword x"] {
            let error = parse_asm_use_default_config(&format!(".data\n{source}\n")).unwrap_err();
            assert!(matches!(error, AsmError::NotSupportedOperation(..)), "{source}: {error:?}");
            assert!(error.get_error_message().contains("not supported"), "{source}: {error:?}");
        }
    }

    #[test]
    fn variant_cc_is_accepted() {
        parse_asm_use_default_config(".text\n.variant_cc f\nf:\n    ret\n").unwrap();
    }

    #[test]
    fn asciz_emits_the_bytes_it_reserves() {
        let directive = Directive::new(".asciz", vec!["é".to_string()]).unwrap();
        let bytes = directive.get_machine_code().unwrap().to_vec();
        assert_eq!(bytes, "é\0".as_bytes());
        assert_eq!(directive.get_directive_size().unwrap(), bytes.len());
    }

    #[test]
    fn string_literals_are_taken_literally() {
        assert_eq!(string_parameters(r#".asciz """#), [""]);
        assert_eq!(string_parameters(r#".string "a{0}b""#), ["a{0}b"]);
        assert_eq!(string_parameters(r#".asciz "{}""#), ["{}"]);
        assert_eq!(string_parameters(r#".asciz "\{0}""#), ["{0}"]);
        assert_eq!(string_parameters(r#".asciz "\\{0}""#), [r"\{0}"]);
    }
}
