//! Fallout: New Vegas typed script-command parameters and the CT1 command table.
//!
//! CT1 is the version-1 format emitted by `tools/fnv-bake/src/cmdtable.rs`:
//!
//! * 16-byte header: `CT1\0`, u16 version, u16 command count, u32 parameter
//!   count, u32 string-table byte length;
//! * 28-byte command records;
//! * 12-byte parameter records;
//! * NUL-terminated UTF-8 string table.
//!
//! The loader is zero-copy and uses no allocation. The decoder uses a fixed
//! output array. It follows nv-rs `engine-typed/src/script_lines/params.rs`:
//! command parameter data begins with a signed 16-bit actual-parameter count;
//! strings have a signed 16-bit byte length; numeric operands are read by the
//! game's operand reader; reference parameters have an `r` marker followed by
//! a 1-based referenced-object index; and the scalar enum encodings are
//! signed 16-bit words (except Axis, which is one byte, and FormType, whose
//! low byte is written).
//!
//! Two engine boundaries deliberately remain explicit:
//!
//! * `ParamOperandEvaluator` must read/evaluate one complete engine operand
//!   from the remaining byte slice and report its consumed length. This is
//!   where local/global/reference-variable operands and nested `X` function
//!   operands are evaluated. `ImmediateOperandEvaluator` is only a small
//!   n/z-literal implementation for tests and diagnostics, not a replacement
//!   for CExpression or the executable's `READ_OPERAND`.
//! * `FormReferenceValidator` implements the executable's type-specific form
//!   acceptance/cast rules (nv-rs `reference_parameter`). This module resolves
//!   the 1-based script-reference index but cannot decide whether a live form
//!   satisfies Actor/Quest/Cell/etc. without the game's form store.
//!
//! The original `ParseParameters` does not itself enforce `ParamInfo.optional`;
//! the compiler uses that metadata. This decoder additionally checks that any
//! omitted parameters form an optional suffix, as requested by the baker/runtime
//! interface. It does not silently skip an absent required parameter.
use core::fmt;

use crate::expr::ExprFunctions;
use crate::vm::{CommandCall, ScriptLocals, ScriptReference};
pub const CT1_VERSION: u16 = 2; // c-108: v2 = byte +21 custom_parse (GPT 37-A); v1 still read
pub const CT1_HEADER_SIZE: usize = 16;
pub const CT1_COMMAND_RECORD_SIZE: usize = 28;
pub const CT1_PARAM_RECORD_SIZE: usize = 12;
pub const MAX_CT1_COMMANDS: usize = 640;
pub const MAX_PARAMS_PER_COMMAND: usize = 64;
pub const MAX_CT1_PARAMETERS: usize = MAX_CT1_COMMANDS * MAX_PARAMS_PER_COMMAND;
/// c-298: the exe command tables use at most 9 parameters (UseWeapon; probe example ct1_max_params);
/// 16 keeps headroom while DecodedParams (zeroed + moved per command call) stays 384 B instead of 1.5 KB.
/// A command with more still fails loudly with TooManyParameters.
pub const MAX_DECODED_PARAMS: usize = 16;

const TYPE_STRING: u32 = 0x00;
const TYPE_INTEGER: u32 = 0x01;
const TYPE_FLOAT: u32 = 0x02;
const TYPE_ACTOR_VALUE: u32 = 0x05;
const TYPE_AXIS: u32 = 0x08;
const TYPE_ANIMATION_GROUP: u32 = 0x0A;
const TYPE_SEX: u32 = 0x12;
const TYPE_INTEGER_OPERAND_ALT: u32 = 0x17;
const TYPE_CRIME_TYPE: u32 = 0x1C;
const TYPE_FORM_TYPE: u32 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ct1Error {
    Truncated,
    BadMagic,
    UnsupportedVersion(u16),
    TooManyCommands(u16),
    TooManyParameters(u32),
    SizeOverflow,
    LengthMismatch,
    OpcodeOutOfRange(u32),
    OpcodeOrder,
    InvalidConditionFlag(u8),
    NonZeroReservedBytes,
    InvalidStringOffset(u32),
    UnterminatedString(u32),
    InvalidUtf8(u32),
    InvalidParameterRange,
    TooManyParametersInCommand(u16),
}

impl fmt::Display for Ct1Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated CT1 data"),
            Self::BadMagic => f.write_str("invalid CT1 magic (expected CT1\\0)"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported CT1 version {v}"),
            Self::TooManyCommands(n) => write!(f, "CT1 command count {n} exceeds capacity"),
            Self::TooManyParameters(n) => write!(f, "CT1 parameter count {n} exceeds capacity"),
            Self::SizeOverflow => f.write_str("CT1 size arithmetic overflow"),
            Self::LengthMismatch => f.write_str("CT1 length does not match its header"),
            Self::OpcodeOutOfRange(v) => write!(f, "CT1 opcode 0x{v:X} does not fit u16"),
            Self::OpcodeOrder => f.write_str("CT1 command opcodes are not strictly increasing"),
            Self::InvalidConditionFlag(v) => write!(f, "invalid CT1 condition flag {v}"),
            Self::NonZeroReservedBytes => f.write_str("CT1 reserved command bytes are nonzero"),
            Self::InvalidStringOffset(v) => write!(f, "invalid CT1 string offset 0x{v:X}"),
            Self::UnterminatedString(v) => write!(f, "unterminated CT1 string at offset 0x{v:X}"),
            Self::InvalidUtf8(v) => write!(f, "CT1 string at offset 0x{v:X} is not UTF-8"),
            Self::InvalidParameterRange => f.write_str("CT1 command parameter range is outside the parameter table"),
            Self::TooManyParametersInCommand(n) => write!(f, "CT1 command has {n} parameters; per-command capacity exceeded"),
        }
    }
}

#[inline]
fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

#[inline]
fn read_i16(bytes: &[u8], at: usize) -> Option<i16> {
    read_u16(bytes, at).map(|v| v as i16)
}

#[inline]
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
fn read_string(strings: &[u8], offset: u32) -> Result<&str, Ct1Error> {
    let start = offset as usize;
    let tail = strings.get(start..).ok_or(Ct1Error::InvalidStringOffset(offset))?;
    let end = tail.iter().position(|b| *b == 0).ok_or(Ct1Error::UnterminatedString(offset))?;
    core::str::from_utf8(&tail[..end]).map_err(|_| Ct1Error::InvalidUtf8(offset))
}

/// Validated view over a CT1 blob. It borrows the caller's bytes and allocates
/// nothing; lookups are binary searches over the sorted command records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandTable<'a> {
    bytes: &'a [u8],
    command_count: usize,
    parameter_count: usize,
    command_records_at: usize,
    parameter_records_at: usize,
    strings_at: usize,
    strings_len: usize,
    version: u16,
}

impl<'a> CommandTable<'a> {
    /// Parse and validate a CT1 v1 byte slice without copying it.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Ct1Error> {
        if bytes.len() < CT1_HEADER_SIZE {
            return Err(Ct1Error::Truncated);
        }
        if bytes.get(0..4) != Some(&b"CT1\0"[..]) {
            return Err(Ct1Error::BadMagic);
        }
        let version = read_u16(bytes, 4).ok_or(Ct1Error::Truncated)?;
        if version != 1 && version != CT1_VERSION {
            return Err(Ct1Error::UnsupportedVersion(version));
        }
        let command_count_u16 = read_u16(bytes, 6).ok_or(Ct1Error::Truncated)?;
        let command_count = command_count_u16 as usize;
        if command_count > MAX_CT1_COMMANDS {
            return Err(Ct1Error::TooManyCommands(command_count_u16));
        }
        let parameter_count_u32 = read_u32(bytes, 8).ok_or(Ct1Error::Truncated)?;
        let parameter_count = parameter_count_u32 as usize;
        if parameter_count > MAX_CT1_PARAMETERS {
            return Err(Ct1Error::TooManyParameters(parameter_count_u32));
        }
        let strings_len = read_u32(bytes, 12).ok_or(Ct1Error::Truncated)? as usize;

        let command_records_at = CT1_HEADER_SIZE;
        let command_bytes = command_count.checked_mul(CT1_COMMAND_RECORD_SIZE).ok_or(Ct1Error::SizeOverflow)?;
        let parameter_records_at = command_records_at.checked_add(command_bytes).ok_or(Ct1Error::SizeOverflow)?;
        let parameter_bytes = parameter_count.checked_mul(CT1_PARAM_RECORD_SIZE).ok_or(Ct1Error::SizeOverflow)?;
        let strings_at = parameter_records_at.checked_add(parameter_bytes).ok_or(Ct1Error::SizeOverflow)?;
        let total_len = strings_at.checked_add(strings_len).ok_or(Ct1Error::SizeOverflow)?;
        if total_len != bytes.len() {
            return Err(if total_len > bytes.len() { Ct1Error::Truncated } else { Ct1Error::LengthMismatch });
        }
        let strings = &bytes[strings_at..total_len];

        let mut previous_opcode = None;
        for i in 0..command_count {
            let at = command_records_at + i * CT1_COMMAND_RECORD_SIZE;
            let opcode = read_u32(bytes, at).ok_or(Ct1Error::Truncated)?;
            if opcode > u16::MAX as u32 {
                return Err(Ct1Error::OpcodeOutOfRange(opcode));
            }
            if previous_opcode.map_or(false, |prev| opcode <= prev) {
                return Err(Ct1Error::OpcodeOrder);
            }
            previous_opcode = Some(opcode);

            let long_name = read_u32(bytes, at + 4).ok_or(Ct1Error::Truncated)?;
            let short_name = read_u32(bytes, at + 8).ok_or(Ct1Error::Truncated)?;
            let param_count = read_u16(bytes, at + 14).ok_or(Ct1Error::Truncated)?;
            let first_param = read_u32(bytes, at + 16).ok_or(Ct1Error::Truncated)?;
            let condition = *bytes.get(at + 20).ok_or(Ct1Error::Truncated)?;
            if condition > 1 {
                return Err(Ct1Error::InvalidConditionFlag(condition));
            }
            let custom = *bytes.get(at + 21).ok_or(Ct1Error::Truncated)?;
            if (version == 1 && custom != 0) || custom > 1 || bytes.get(at + 22..at + 24).ok_or(Ct1Error::Truncated)? != &[0, 0] {
                return Err(Ct1Error::NonZeroReservedBytes);
            }
            if param_count as usize > MAX_PARAMS_PER_COMMAND {
                return Err(Ct1Error::TooManyParametersInCommand(param_count));
            }
            let end_param = (first_param as usize).checked_add(param_count as usize).ok_or(Ct1Error::SizeOverflow)?;
            if end_param > parameter_count {
                return Err(Ct1Error::InvalidParameterRange);
            }
            let _ = read_string(strings, long_name)?;
            let _ = read_string(strings, short_name)?;
        }

        for i in 0..parameter_count {
            let at = parameter_records_at + i * CT1_PARAM_RECORD_SIZE;
            let type_name = read_u32(bytes, at).ok_or(Ct1Error::Truncated)?;
            let _ = read_u32(bytes, at + 4).ok_or(Ct1Error::Truncated)?;
            let _ = read_u32(bytes, at + 8).ok_or(Ct1Error::Truncated)?;
            let _ = read_string(strings, type_name)?;
        }

        Ok(Self {
            bytes,
            command_count,
            parameter_count,
            command_records_at,
            parameter_records_at,
            strings_at,
            strings_len,
            version,
        })
    }

    pub const fn len(&self) -> usize { self.command_count }
    pub const fn is_empty(&self) -> bool { self.command_count == 0 }
    pub const fn parameter_count(&self) -> usize { self.parameter_count }

    fn strings(&self) -> &'a [u8] {
        &self.bytes[self.strings_at..self.strings_at + self.strings_len]
    }

    /// Look up a command by its 16-bit SCDA opcode.
    pub fn lookup(&self, opcode: u16) -> Option<CommandInfo<'a>> {
        let mut lo = 0usize;
        let mut hi = self.command_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.command_records_at + mid * CT1_COMMAND_RECORD_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&(opcode as u32)) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return self.command_at(mid),
            }
        }
        None
    }

    /// Return a command by its ordinal position in the CT1 table.
    pub fn command_at(&self, index: usize) -> Option<CommandInfo<'a>> {
        if index >= self.command_count { return None; }
        let at = self.command_records_at + index * CT1_COMMAND_RECORD_SIZE;
        let opcode = read_u32(self.bytes, at)? as u16;
        let long_name = read_string(self.strings(), read_u32(self.bytes, at + 4)?).ok()?;
        let short_name = read_string(self.strings(), read_u32(self.bytes, at + 8)?).ok()?;
        let needs_reference = read_u16(self.bytes, at + 12)? != 0;
        let param_count = read_u16(self.bytes, at + 14)? as usize;
        let first_param = read_u32(self.bytes, at + 16)? as usize;
        let is_condition = *self.bytes.get(at + 20)? != 0;
        let custom_parse = self.version >= 2 && *self.bytes.get(at + 21)? != 0;
        let flags = read_u32(self.bytes, at + 24)?;
        Some(CommandInfo {
            opcode,
            name: long_name,
            short_name,
            needs_reference,
            is_condition,
            flags,
            params: ParamList {
                bytes: self.bytes,
                records_at: self.parameter_records_at,
                strings: self.strings(),
                first: first_param,
                len: param_count,
                custom_parse,
            },
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CommandInfo<'a> {
    pub opcode: u16,
    pub name: &'a str,
    pub short_name: &'a str,
    pub needs_reference: bool,
    pub is_condition: bool,
    pub flags: u32,
    pub params: ParamList<'a>,
}

#[derive(Debug, Clone, Copy)]
pub struct ParamList<'a> {
    bytes: &'a [u8],
    records_at: usize,
    strings: &'a [u8],
    first: usize,
    len: usize,
    /// The exe's CommandInfo.parse is not the default parser (ShowMessage, ShowWarning,
    /// EssentialDeathReload): its compiled data continues after the ParamInfo list.
    custom_parse: bool,
}

impl<'a> ParamList<'a> {
    pub const fn custom_parse(&self) -> bool { self.custom_parse }
    pub const fn len(&self) -> usize { self.len }
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    pub fn get(&self, index: usize) -> Option<ParamInfo<'a>> {
        if index >= self.len { return None; }
        let global_index = self.first.checked_add(index)?;
        let at = self.records_at.checked_add(global_index.checked_mul(CT1_PARAM_RECORD_SIZE)?)?;
        let type_name_offset = read_u32(self.bytes, at)?;
        let type_id = read_u32(self.bytes, at + 4)?;
        let optional_raw = read_u32(self.bytes, at + 8)?;
        let type_name = read_string(self.strings, type_name_offset).ok()?;
        Some(ParamInfo { type_name, type_id, optional_raw, optional: optional_raw & 0xFF != 0 })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamInfo<'a> {
    pub type_name: &'a str,
    pub type_id: u32,
    pub optional_raw: u32,
    pub optional: bool,
}

/// Runtime data supplied to the engine operand evaluator.
#[derive(Debug, Clone, Copy)]
pub struct ParamEvalContext<'a> {
    pub script_form_id: u32,
    pub line_reference: Option<ScriptReference>,
    pub references: &'a [ScriptReference],
    pub locals: &'a ScriptLocals,
}

/// Reads one complete vanilla script operand (nv-rs `scripts::value::read_operand`).
/// `remaining` begins at the operand marker. The returned byte count must be
/// positive and no greater than `remaining.len()`.
pub trait ParamOperandEvaluator {
    fn evaluate_operand(
        &mut self,
        remaining: &[u8],
        context: &ParamEvalContext<'_>,
        runtime: &mut dyn OperandRuntime,
    ) -> Result<(f64, usize), ParamError>;
}

/// Form acceptance is delegated to the form store. Implementations should
/// mirror nv-rs `reference_parameter` for the supplied ParamInfo type id,
/// including the executable's casts and special cases. Return false when the
/// executable would leave the output slot empty / reject the parameter.
pub trait FormReferenceValidator {
    /// Validate the referenced form for this ParamInfo type. `context` is
    /// supplied because SCRV entries resolve through the current script
    /// locals before they identify a form. Implementations may also consult
    /// the runtime form store to mirror the executable's casts/type checks.
    fn accepts(
        &mut self,
        parameter_type: u32,
        reference: ScriptReference,
        context: &ParamEvalContext<'_>,
    ) -> bool;
}
/// Shared runtime services required by the engine's script operand reader.
/// The blanket implementation keeps the expression and form-validation APIs
/// composable without duplicating either set of methods.
pub trait OperandRuntime: ExprFunctions + FormReferenceValidator {}
impl<T: ExprFunctions + FormReferenceValidator + ?Sized> OperandRuntime for T {}

/// Small evaluator useful for literal-only tests. The game's operand reader
/// supports many more forms (locals, globals, reference variables and X calls).
#[derive(Debug, Default, Clone, Copy)]
pub struct ImmediateOperandEvaluator;

impl ParamOperandEvaluator for ImmediateOperandEvaluator {
    fn evaluate_operand(
        &mut self,
        remaining: &[u8],
        _context: &ParamEvalContext<'_>,
        _runtime: &mut dyn OperandRuntime,
    ) -> Result<(f64, usize), ParamError> {
        let marker = *remaining.first().ok_or(ParamError::Truncated)?;
        match marker {
            b'n' => {
                let raw = remaining.get(1..5).ok_or(ParamError::Truncated)?;
                let value = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                Ok((f64::from(value), 5))
            }
            b'z' => {
                let raw = remaining.get(1..9).ok_or(ParamError::Truncated)?;
                let value = f64::from_le_bytes([raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]]);
                Ok((value, 9))
            }
            _ => Err(ParamError::OperandNeedsEngineEvaluator(marker)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Param<'a> {
    Empty,
    String(&'a [u8]),
    Integer(i32),
    Float(f32),
    FormReference { type_id: u32, reference: ScriptReference },
    ActorValue(i32),
    Axis(u8),
    AnimationGroup(i32),
    Sex(i32),
    CrimeType(i32),
    /// Other scalar ParamInfo values stored by the executable as sign-extended
    /// 16-bit values (e.g. MiscStat, EquipType, ObjectOrFormList, CriticalStage).
    Code16 { type_id: u32, value: i32 },
    /// FormType is a signed word whose low byte is written to the output slot.
    FormType(u8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodedParams<'a> {
    values: [Param<'a>; MAX_DECODED_PARAMS],
    len: usize,
    actual_count: usize,
    trailing: &'a [u8],
}

impl<'a> DecodedParams<'a> {
    pub const fn len(&self) -> usize { self.len }
    pub const fn is_empty(&self) -> bool { self.len == 0 }
    pub const fn actual_count(&self) -> usize { self.actual_count }
    /// Data after the ParamInfo list for custom-parse commands. ShowMessage (37-A, exe 005B3CD0 /
    /// 005B4960): u16 count + that many script operands + u32 display time (never read at runtime).
    pub const fn trailing(&self) -> &'a [u8] { self.trailing }
    pub fn get(&self, index: usize) -> Option<Param<'a>> {
        if index < self.len { Some(self.values[index]) } else { None }
    }
    pub fn as_slice(&self) -> &[Param<'a>] { &self.values[..self.len] }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamError {
    Truncated,
    NegativeParameterCount,
    ParameterCountExceedsSchema { actual: usize, declared: usize },
    MissingRequiredParameter { index: usize },
    TooManyParameters(usize),
    TrailingBytes,
    NegativeStringLength,
    InvalidReferenceMarker(u8),
    InvalidReferenceIndex(i16),
    ReferenceRejected { type_id: u32, index: i16 },
    UnknownParameterType(u32),
    OperandNeedsEngineEvaluator(u8),
    OperandEvaluationFailed,
    InvalidOperandConsumption,
    CommandNotFound(u16),
    InvalidSchema,
}
/// Stable aggregate key for a decoder failure. `parameter_type` is populated
/// from the error itself or, for indexed failures, the corresponding CT1 schema
/// entry. It stays `None` when the byte stream does not identify a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamErrorKey {
    pub variant: &'static str,
    pub parameter_type: Option<u32>,
}
impl ParamError {
    /// Stable variant label for diagnostic reports; Debug remains available for payloads.
    pub const fn variant_name(&self) -> &'static str {
        match self {
            Self::Truncated => "Truncated",
            Self::NegativeParameterCount => "NegativeParameterCount",
            Self::ParameterCountExceedsSchema { .. } => "ParameterCountExceedsSchema",
            Self::MissingRequiredParameter { .. } => "MissingRequiredParameter",
            Self::TooManyParameters(_) => "TooManyParameters",
            Self::TrailingBytes => "TrailingBytes",
            Self::NegativeStringLength => "NegativeStringLength",
            Self::InvalidReferenceMarker(_) => "InvalidReferenceMarker",
            Self::InvalidReferenceIndex(_) => "InvalidReferenceIndex",
            Self::ReferenceRejected { .. } => "ReferenceRejected",
            Self::UnknownParameterType(_) => "UnknownParameterType",
            Self::OperandNeedsEngineEvaluator(_) => "OperandNeedsEngineEvaluator",
            Self::OperandEvaluationFailed => "OperandEvaluationFailed",
            Self::InvalidOperandConsumption => "InvalidOperandConsumption",
            Self::CommandNotFound(_) => "CommandNotFound",
            Self::InvalidSchema => "InvalidSchema",
        }
    }
    /// ParamInfo type carried directly by the variants that identify one.
    pub const fn parameter_type(&self) -> Option<u32> {
        match self {
            Self::ReferenceRejected { type_id, .. } | Self::UnknownParameterType(type_id) => Some(*type_id),
            _ => None,
        }
    }
    /// Zero-based schema position when the decoder reports a missing argument.
    pub const fn parameter_index(&self) -> Option<usize> {
        match self {
            Self::MissingRequiredParameter { index } => Some(*index),
            _ => None,
        }
    }
    /// Preserve the original ParamError variant and its best-known ParamInfo type.
    pub const fn diagnostic_key(&self, schema_parameter_type: Option<u32>) -> ParamErrorKey {
        let parameter_type = match self.parameter_type() {
            Some(type_id) => Some(type_id),
            None => schema_parameter_type,
        };
        ParamErrorKey { variant: self.variant_name(), parameter_type }
    }
}
impl fmt::Display for ParamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated command parameter block"),
            Self::NegativeParameterCount => f.write_str("negative command parameter count"),
            Self::ParameterCountExceedsSchema { actual, declared } => write!(f, "command parameter count {actual} exceeds command schema count {declared}"),
            Self::MissingRequiredParameter { index } => write!(f, "required command parameter {index} is absent"),
            Self::TooManyParameters(n) => write!(f, "command has {n} parameters; fixed decoder capacity exceeded"),
            Self::TrailingBytes => f.write_str("trailing bytes after decoded command parameters"),
            Self::NegativeStringLength => f.write_str("negative string parameter length"),
            Self::InvalidReferenceMarker(v) => write!(f, "expected reference marker 'r', found 0x{v:02X}"),
            Self::InvalidReferenceIndex(v) => write!(f, "invalid 1-based script reference index {v}"),
            Self::ReferenceRejected { type_id, index } => write!(f, "reference index {index} rejected for parameter type 0x{type_id:X}"),
            Self::UnknownParameterType(v) => write!(f, "unsupported/unknown ParamInfo type id 0x{v:X}"),
            Self::OperandNeedsEngineEvaluator(v) => write!(f, "operand marker 0x{v:02X} requires the engine operand evaluator"),
            Self::OperandEvaluationFailed => f.write_str("engine operand evaluation failed"),
            Self::InvalidOperandConsumption => f.write_str("operand evaluator returned an invalid consumed-byte count"),
            Self::CommandNotFound(v) => write!(f, "opcode 0x{v:04X} is absent from CT1"),
            Self::InvalidSchema => f.write_str("invalid command parameter schema"),
        }
    }
}

#[inline]
fn read_i16_at(bytes: &[u8], at: usize) -> Result<i16, ParamError> {
    read_i16(bytes, at).ok_or(ParamError::Truncated)
}

#[inline]
fn take<'a>(bytes: &'a [u8], cursor: &mut usize, count: usize) -> Result<&'a [u8], ParamError> {
    let end = cursor.checked_add(count).ok_or(ParamError::Truncated)?;
    let value = bytes.get(*cursor..end).ok_or(ParamError::Truncated)?;
    *cursor = end;
    Ok(value)
}

/// Equivalent integer conversion for the executable's `ftol2_sse` path:
/// truncate toward zero; NaN and out-of-range values produce INT_MIN as
/// `cvttsd2si` does.
#[inline]
fn ftol2_sse(value: f64) -> i32 {
    if !value.is_finite() || value < i32::MIN as f64 || value >= (i32::MAX as f64) + 1.0 {
        i32::MIN
    } else {
        value.trunc() as i32
    }
}

/// Parameter ids for which nv-rs has a concrete `reference_parameter` case.
/// Other ids fail closed (including ids present in some vanilla command tables
/// whose executable parser reports "parameter type not implemented").
#[inline]
fn is_supported_reference_type(type_id: u32) -> bool {
    matches!(
        type_id,
        0x03 | 0x04 | 0x06 | 0x07 | 0x09 | 0x0B | 0x0C | 0x0D | 0x0E | 0x0F
            | 0x10 | 0x11 | 0x13 | 0x14 | 0x15 | 0x18 | 0x19 | 0x1A | 0x1B | 0x1D
            | 0x1E | 0x1F | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x28
            | 0x2A | 0x2B | 0x2F | 0x31 | 0x32 | 0x35 | 0x36 | 0x38 | 0x39 | 0x3A
            | 0x3B | 0x3C | 0x3D | 0x3E | 0x3F | 0x40 | 0x41 | 0x42 | 0x43 | 0x44
            | 0x45
    )
}

/// Decode one command's complete parameter block using its CT1 metadata.
///
/// `payload` is `CommandCall::payload` (not the whole SCDA line). Parameter
/// values borrowing it, such as strings, remain valid for the same lifetime.
/// The 16-bit count and all fixed-width fields are little-endian. A reference
/// operand is identified by its explicit `r` marker and resolved through the
/// 1-based script-reference list; the form validator remains responsible for
/// the executable's parameter-type-specific acceptance rules.
pub fn decode_parameters<'a>(
    schema: ParamList<'_>,
    payload: &'a [u8],
    context: &ParamEvalContext<'_>,
    evaluator: &mut dyn ParamOperandEvaluator,
    runtime: &mut dyn OperandRuntime,
) -> Result<DecodedParams<'a>, ParamError> {
    let declared_count = schema.len();
    if declared_count > MAX_DECODED_PARAMS {
        return Err(ParamError::TooManyParameters(declared_count));
    }

    // The executable reads a signed 16-bit count. Empty input is only valid
    // for a zero-parameter command; a parameterized command always has a count.
    let (actual_count, mut cursor) = if payload.is_empty() {
        if !schema.is_empty() {
            return Err(ParamError::Truncated);
        }
        (0usize, 0usize)
    } else {
        if payload.len() < 2 {
            return Err(ParamError::Truncated);
        }
        let count = read_i16_at(payload, 0)?;
        if count < 0 {
            return Err(ParamError::NegativeParameterCount);
        }
        (count as usize, 2usize)
    };

    if actual_count > declared_count {
        return Err(ParamError::ParameterCountExceedsSchema {
            actual: actual_count,
            declared: declared_count,
        });
    }
    let mut out = DecodedParams {
        values: [Param::Empty; MAX_DECODED_PARAMS],
        len: actual_count,
        actual_count,
        trailing: &[],
    };

    for index in 0..actual_count {
        let info = schema.get(index).ok_or(ParamError::InvalidSchema)?;
        let next_marker = payload.get(cursor).copied();

        // The compiled stream carries an explicit `r` for referenced forms.
        // Keep the known vanilla reference ids (which must have an `r`) but
        // also let an explicit `r` reach FormReferenceValidator for a reference
        // type id not represented by the local fast-path list. Known scalar
        // types are excluded so string bytes / scalar data cannot be mistaken
        // for a reference merely because their first byte happens to be 'r'.
        let known_scalar_type = matches!(
            info.type_id,
            TYPE_STRING
                | TYPE_INTEGER
                | TYPE_FLOAT
                | TYPE_ACTOR_VALUE
                | TYPE_AXIS
                | TYPE_ANIMATION_GROUP
                | TYPE_SEX
                | TYPE_INTEGER_OPERAND_ALT
                | TYPE_CRIME_TYPE
                | TYPE_FORM_TYPE
                | 0x29
                | 0x33
                | 0x34
                | 0x37
        );
        let is_reference = is_supported_reference_type(info.type_id)
            || (next_marker == Some(b'r') && !known_scalar_type);

        let value = if is_reference {
            let marker = *payload.get(cursor).ok_or(ParamError::Truncated)?;
            cursor += 1;
            if marker != b'r' {
                return Err(ParamError::InvalidReferenceMarker(marker));
            }

            // Fallout's compiled operand reader consumes this as a signed
            // word, then uses it as a 1-based index into the script references.
            let reference_index = read_i16_at(payload, cursor)?;
            cursor += 2;
            if reference_index < 1 {
                return Err(ParamError::InvalidReferenceIndex(reference_index));
            }
            let reference = *context
                .references
                .get(reference_index as usize - 1)
                .ok_or(ParamError::InvalidReferenceIndex(reference_index))?;
            // SCRV entries contain a local-variable id. The engine interprets
            // that local's double as a numeric FormID (low 32 bits), rather
            // than passing the SCRV table entry to the form-type validator.
            let reference = if let Some(form_id) = reference.form_id {
                ScriptReference::from_scro(form_id)
            } else if let Some(variable_id) = reference.variable_id {
                let local = context.locals.get(variable_id)
                    .ok_or(ParamError::InvalidReferenceIndex(reference_index))?;
                ScriptReference::from_scro(local.value.to_bits() as u32)
            } else {
                return Err(ParamError::InvalidReferenceIndex(reference_index));
            };
            if !runtime.accepts(info.type_id, reference, context) {
                return Err(ParamError::ReferenceRejected {
                    type_id: info.type_id,
                    index: reference_index,
                });
            }
            Param::FormReference {
                type_id: info.type_id,
                reference,
            }
        } else {
            match info.type_id {
                TYPE_STRING => {
                    let length = read_i16_at(payload, cursor)?;
                    cursor = cursor.checked_add(2).ok_or(ParamError::Truncated)?;
                    if length < 0 {
                        return Err(ParamError::NegativeStringLength);
                    }
                    Param::String(take(payload, &mut cursor, length as usize)?)
                }
                TYPE_INTEGER | TYPE_INTEGER_OPERAND_ALT => {
                    let (number, consumed) = evaluator.evaluate_operand(
                        payload.get(cursor..).ok_or(ParamError::Truncated)?,
                        context, runtime,
                    )?;
                    if consumed == 0 || consumed > payload.len().saturating_sub(cursor) {
                        return Err(ParamError::InvalidOperandConsumption);
                    }
                    cursor += consumed;
                    Param::Integer(ftol2_sse(number))
                }
                TYPE_FLOAT => {
                    let (number, consumed) = evaluator.evaluate_operand(
                        payload.get(cursor..).ok_or(ParamError::Truncated)?,
                        context, runtime,
                    )?;
                    if consumed == 0 || consumed > payload.len().saturating_sub(cursor) {
                        return Err(ParamError::InvalidOperandConsumption);
                    }
                    cursor += consumed;
                    Param::Float(number as f32)
                }
                TYPE_ACTOR_VALUE => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::ActorValue(i32::from(raw))
                }
                TYPE_AXIS => {
                    let raw = *payload.get(cursor).ok_or(ParamError::Truncated)?;
                    cursor += 1;
                    Param::Axis(raw)
                }
                TYPE_ANIMATION_GROUP => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::AnimationGroup(i32::from(raw))
                }
                TYPE_SEX => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::Sex(i32::from(raw))
                }
                TYPE_CRIME_TYPE => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::CrimeType(i32::from(raw))
                }
                TYPE_FORM_TYPE => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::FormType(raw as u8)
                }
                0x29 | 0x33 | 0x34 | 0x37 => {
                    let raw = read_i16_at(payload, cursor)?;
                    cursor += 2;
                    Param::Code16 {
                        type_id: info.type_id,
                        value: i32::from(raw),
                    }
                }
                type_id => return Err(ParamError::UnknownParameterType(type_id)),
            }
        };

        out.values[index] = value;
    }

    if schema.custom_parse() {
        out.trailing = &payload[cursor..];
    }
    Ok(out)
}

// Regression test for the exact compiled command line supplied with request
// 35-C. The four-byte line header is outside CommandCall::payload; the decoder
// receives only the five bytes following it.
#[cfg(test)]
mod decode_parameters_layout_regression {
    use super::*;

    #[derive(Debug, Clone, Copy)]
    struct AcceptReference;

    impl FormReferenceValidator for AcceptReference {
        fn accepts(
            &mut self,
            _parameter_type: u32,
            _reference: ScriptReference,
            _context: &ParamEvalContext<'_>,
        ) -> bool {
            true
        }
    }
    impl ExprFunctions for AcceptReference {
        fn global_value(&mut self, _form_id: u32) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn referenced_variable(&mut self, _reference: ScriptReference, _variable_id: u16) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn call(&mut self, _func_id: u16, _params: &[u8], _target: Option<ScriptReference>, _ctx: &crate::vm::ExprContext<'_>) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn is_known_function(&self, _func_id: u16) -> bool { false }
        fn log_unknown_function_once(&mut self, _func_id: u16) {}
    }

    fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    // One CT1 command with a Quest parameter (type id 0x07).
    fn stop_quest_ct1() -> Vec<u8> {
        let strings = b"StopQuest\0Stop\0Quest\0";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"CT1\0");
        put_u16(&mut bytes, CT1_VERSION);
        put_u16(&mut bytes, 1); // command count
        put_u32(&mut bytes, 1); // parameter count
        put_u32(&mut bytes, strings.len() as u32);

        // Command record: opcode 0x1037, one parameter, no line reference.
        put_u32(&mut bytes, 0x1037);
        put_u32(&mut bytes, 0); // "StopQuest"
        put_u32(&mut bytes, 10); // "Stop"
        put_u16(&mut bytes, 0); // needs_reference
        put_u16(&mut bytes, 1); // parameter count
        put_u32(&mut bytes, 0); // first parameter
        bytes.push(0); // not condition-capable
        bytes.extend_from_slice(&[0, 0, 0]);
        put_u32(&mut bytes, 0);

        // Param record: type name "Quest", type id 7, required.
        put_u32(&mut bytes, 15);
        put_u32(&mut bytes, 0x07);
        put_u32(&mut bytes, 0);
        bytes.extend_from_slice(strings);
        bytes
    }

    #[test]
    fn decodes_exact_one_reference_command_payload() {
        // 37 10 05 00 | 01 00 72 04 00
        let compiled_line = [
            0x37, 0x10, 0x05, 0x00, // opcode 0x1037, payload length 5
            0x01, 0x00, // u16 actual parameter count = 1
            0x72, // 'r'
            0x04, 0x00, // 1-based SCRO index = 4
        ];
        assert_eq!(u16::from_le_bytes([compiled_line[0], compiled_line[1]]), 0x1037);
        assert_eq!(u16::from_le_bytes([compiled_line[2], compiled_line[3]]) as usize, 5);

        let table_bytes = stop_quest_ct1();
        let table = CommandTable::parse(&table_bytes).unwrap();
        let command = table.lookup(0x1037).unwrap();

        let references = [
            ScriptReference::from_scro(0x0100_0001),
            ScriptReference::from_scro(0x0100_0002),
            ScriptReference::from_scro(0x0100_0003),
            ScriptReference::from_scro(0x0100_0004),
        ];
        let locals = ScriptLocals::new();
        let context = ParamEvalContext {
            script_form_id: 0x0100_0001,
            line_reference: None,
            references: &references,
            locals: &locals,
        };
        let mut evaluator = ImmediateOperandEvaluator;
        let mut validator = AcceptReference;

        let decoded = decode_parameters(
            command.params,
            &compiled_line[4..],
            &context,
            &mut evaluator,
            &mut validator,
        )
        .unwrap();

        assert_eq!(decoded.actual_count(), 1);
        assert_eq!(
            decoded.get(0),
            Some(Param::FormReference {
                type_id: 0x07,
                reference: references[3],
            }),
        );
    }
}

/// Convenience adapter for the VM's statement-command callback. It performs
/// the CT1 opcode lookup and decodes `call.payload` using the call's references,
/// locals, script id and effective line reference.
pub fn decode_command_call<'a>(
    table: &CommandTable<'_>,
    call: &CommandCall<'a>,
    evaluator: &mut dyn ParamOperandEvaluator,
    runtime: &mut dyn OperandRuntime,
) -> Result<DecodedParams<'a>, ParamError> {
    let command = table.lookup(call.opcode).ok_or(ParamError::CommandNotFound(call.opcode))?;
    let context = ParamEvalContext {
        script_form_id: call.script_form_id,
        line_reference: call.target,
        references: call.references,
        locals: &*call.locals,
    };
    decode_parameters(command.params, call.payload, &context, evaluator, runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy)]
    struct TestReferenceValidator;
    impl FormReferenceValidator for TestReferenceValidator {
        fn accepts(
            &mut self,
            _parameter_type: u32,
            _reference: ScriptReference,
            _context: &ParamEvalContext<'_>,
        ) -> bool {
            true
        }
    }
    impl ExprFunctions for TestReferenceValidator {
        fn global_value(&mut self, _form_id: u32) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn referenced_variable(&mut self, _reference: ScriptReference, _variable_id: u16) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn call(&mut self, _func_id: u16, _params: &[u8], _target: Option<ScriptReference>, _ctx: &crate::vm::ExprContext<'_>) -> Result<f64, crate::vm::ExprError> {
            Err(crate::vm::ExprError::Unsupported)
        }
        fn is_known_function(&self, _func_id: u16) -> bool { false }
        fn log_unknown_function_once(&mut self, _func_id: u16) {}
    }
    #[derive(Debug, Default)]
    struct CountingEvaluator { calls: usize }
    impl ParamOperandEvaluator for CountingEvaluator {
        fn evaluate_operand(
            &mut self,
            remaining: &[u8],
            context: &ParamEvalContext<'_>,
            runtime: &mut dyn OperandRuntime,
        ) -> Result<(f64, usize), ParamError> {
            self.calls += 1;
            ImmediateOperandEvaluator.evaluate_operand(remaining, context, runtime)
        }
    }

    fn put_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
    fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }

    /// One synthetic CT1 command. Each parameter tuple is `(type_id, optional_raw)`.
    /// All command, parameter and type names are embedded in this hand-made blob.
    fn synthetic_ct1(parameters: &[(u32, u32)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let long_name = 0u32;
        strings.extend_from_slice(b"TestCommand\0");
        let short_name = strings.len() as u32;
        strings.extend_from_slice(b"Test\0");
        let mut type_offsets = Vec::new();
        for i in 0..parameters.len() {
            type_offsets.push(strings.len() as u32);
            strings.extend_from_slice(format!("Type{i}").as_bytes());
            strings.push(0);
        }

        let mut out = Vec::new();
        out.extend_from_slice(b"CT1\0");
        put_u16(&mut out, CT1_VERSION);
        put_u16(&mut out, 1);
        put_u32(&mut out, parameters.len() as u32);
        put_u32(&mut out, strings.len() as u32);

        // 28-byte CommandInfo record.
        put_u32(&mut out, 0x1000);
        put_u32(&mut out, long_name);
        put_u32(&mut out, short_name);
        put_u16(&mut out, 0); // needs_ref
        put_u16(&mut out, parameters.len() as u16);
        put_u32(&mut out, 0); // first_param
        out.push(1); // condition-capable
        out.extend_from_slice(&[0, 0, 0]);
        put_u32(&mut out, 0x1234_5678);

        // 12-byte ParamInfo records.
        for (i, (type_id, optional_raw)) in parameters.iter().enumerate() {
            put_u32(&mut out, type_offsets[i]);
            put_u32(&mut out, *type_id);
            put_u32(&mut out, *optional_raw);
        }
        out.extend_from_slice(&strings);
        out
    }

    fn context<'a>(references: &'a [ScriptReference], locals: &'a ScriptLocals) -> ParamEvalContext<'a> {
        ParamEvalContext { script_form_id: 0x0100_0001, line_reference: None, references, locals }
    }

    #[test]
    fn ct1_loader_is_zero_copy_and_lookup_exposes_metadata() {
        let bytes = synthetic_ct1(&[(TYPE_INTEGER, 0), (TYPE_FLOAT, 1)]);
        let table = CommandTable::parse(&bytes).unwrap();
        assert_eq!(table.len(), 1);
        let command = table.lookup(0x1000).unwrap();
        assert_eq!(command.name, "TestCommand");
        assert_eq!(command.short_name, "Test");
        assert!(!command.needs_reference);
        assert!(command.is_condition);
        assert_eq!(command.flags, 0x1234_5678);
        assert_eq!(command.params.len(), 2);
        assert_eq!(command.params.get(0).unwrap().type_id, TYPE_INTEGER);
        assert!(!command.params.get(0).unwrap().optional);
        assert!(command.params.get(1).unwrap().optional);
        assert!(table.lookup(0x1001).is_none());
    }

    #[test]
    fn decodes_integer_float_reference_and_string() {
        let bytes = synthetic_ct1(&[
            (TYPE_INTEGER, 0),
            (TYPE_FLOAT, 0),
            (0x04, 0), // ObjectRef
            (TYPE_STRING, 0),
        ]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;

        let refs = [ScriptReference::from_scro(0x0100_1234)];
        let locals = ScriptLocals::new();
        let ctx = context(&refs, &locals);
        let mut payload = Vec::new();
        put_u16(&mut payload, 4); // actual parameter count
        payload.push(b'n');
        payload.extend_from_slice(&(-42i32).to_le_bytes());
        payload.push(b'z');
        payload.extend_from_slice(&3.25f64.to_le_bytes());
        payload.push(b'r');
        put_u16(&mut payload, 1); // 1-based SCRO index
        put_u16(&mut payload, 3); // string byte length
        payload.extend_from_slice(b"abc");

        let mut eval = CountingEvaluator::default();
        let mut validator = TestReferenceValidator;
        let decoded = decode_parameters(schema, &payload, &ctx, &mut eval, &mut validator).unwrap();
        assert_eq!(decoded.len(), 4);
        assert_eq!(decoded.get(0), Some(Param::Integer(-42)));
        assert_eq!(decoded.get(1), Some(Param::Float(3.25)));
        assert_eq!(decoded.get(2), Some(Param::FormReference { type_id: 0x04, reference: refs[0] }));
        assert_eq!(decoded.get(3), Some(Param::String(b"abc")));
        assert_eq!(eval.calls, 2);
    }

    #[test]
    fn decodes_actor_value_axis_sex_animation_group_and_crime_type() {
        let bytes = synthetic_ct1(&[
            (TYPE_ACTOR_VALUE, 0),
            (TYPE_AXIS, 0),
            (TYPE_SEX, 0),
            (TYPE_ANIMATION_GROUP, 0),
            (TYPE_CRIME_TYPE, 0),
        ]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;
        let locals = ScriptLocals::new();
        let ctx = context(&[], &locals);
        let mut payload = Vec::new();
        put_u16(&mut payload, 5);
        put_u16(&mut payload, 11); // ActorValue
        payload.push(2); // Axis
        put_u16(&mut payload, 1); // Sex
        put_u16(&mut payload, 0x1234); // Animation group
        put_u16(&mut payload, 4); // Crime type

        let mut eval = ImmediateOperandEvaluator;
        let mut validator = TestReferenceValidator;
        let decoded = decode_parameters(schema, &payload, &ctx, &mut eval, &mut validator).unwrap();
        assert_eq!(decoded.get(0), Some(Param::ActorValue(11)));
        assert_eq!(decoded.get(1), Some(Param::Axis(2)));
        assert_eq!(decoded.get(2), Some(Param::Sex(1)));
        assert_eq!(decoded.get(3), Some(Param::AnimationGroup(0x1234)));
        assert_eq!(decoded.get(4), Some(Param::CrimeType(4)));
    }

    #[test]
    fn zero_byte_block_is_only_valid_for_a_zero_parameter_command() {
        let no_params = synthetic_ct1(&[]);
        let no_params_table = CommandTable::parse(&no_params).unwrap();
        let no_params_schema = no_params_table.lookup(0x1000).unwrap().params;
        let locals = ScriptLocals::new();
        let ctx = context(&[], &locals);
        let mut eval = ImmediateOperandEvaluator;
        let mut validator = TestReferenceValidator;
        let decoded = decode_parameters(no_params_schema, &[], &ctx, &mut eval, &mut validator).unwrap();
        assert_eq!(decoded.actual_count(), 0);

        let optional = synthetic_ct1(&[(TYPE_INTEGER, 1)]);
        let optional_table = CommandTable::parse(&optional).unwrap();
        let optional_schema = optional_table.lookup(0x1000).unwrap().params;
        assert_eq!(
            decode_parameters(optional_schema, &[], &ctx, &mut eval, &mut validator),
            Err(ParamError::Truncated),
        );
    }
    #[test]
    fn actual_count_may_omit_even_a_nonoptional_schema_entry() {
        let bytes = synthetic_ct1(&[(TYPE_STRING, 0), (TYPE_INTEGER, 1)]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;
        let locals = ScriptLocals::new();
        let ctx = context(&[], &locals);
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        put_u16(&mut payload, 2);
        payload.extend_from_slice(b"ok");
        let mut eval = ImmediateOperandEvaluator;
        let mut validator = TestReferenceValidator;
        let decoded = decode_parameters(schema, &payload, &ctx, &mut eval, &mut validator).unwrap();
        assert_eq!(decoded.actual_count(), 1);
        assert_eq!(decoded.get(0), Some(Param::String(b"ok")));
        assert_eq!(decoded.get(1), None);

        // The native parser reads the stream's count; it does not use the
        // editor/compiler-only optional bit as a runtime validity check.
        let required = synthetic_ct1(&[(TYPE_STRING, 0), (TYPE_INTEGER, 0)]);
        let required_schema = CommandTable::parse(&required).unwrap().lookup(0x1000).unwrap().params;
        let decoded = decode_parameters(
            required_schema,
            &payload,
            &ctx,
            &mut eval,
            &mut validator,
        )
        .unwrap();
        assert_eq!(decoded.actual_count(), 1);
        assert_eq!(decoded.get(0), Some(Param::String(b"ok")));
        assert_eq!(decoded.get(1), None);
    }

    #[test]
    fn unknown_type_fails_closed_with_the_numeric_id() {
        let bytes = synthetic_ct1(&[(0xDEAD, 0)]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;
        let locals = ScriptLocals::new();
        let ctx = context(&[], &locals);
        let payload = [1, 0, 0];
        let mut eval = ImmediateOperandEvaluator;
        let mut validator = TestReferenceValidator;
        assert_eq!(
            decode_parameters(schema, &payload, &ctx, &mut eval, &mut validator),
            Err(ParamError::UnknownParameterType(0xDEAD)),
        );
    }

    #[test]
    fn numeric_operands_are_delegated_to_the_evaluator() {
        let bytes = synthetic_ct1(&[(TYPE_INTEGER, 0)]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;
        let locals = ScriptLocals::new();
        let ctx = context(&[], &locals);
        let mut payload = vec![1, 0, b'n'];
        payload.extend_from_slice(&9i32.to_le_bytes());
        let mut eval = CountingEvaluator::default();
        let mut validator = TestReferenceValidator;
        let decoded = decode_parameters(schema, &payload, &ctx, &mut eval, &mut validator).unwrap();
        assert_eq!(eval.calls, 1);
        assert_eq!(decoded.get(0), Some(Param::Integer(9)));
    }
    #[test]
    fn rejects_bad_reference_index_but_ignores_unconsumed_tail() {
        let bytes = synthetic_ct1(&[(0x04, 0)]);
        let table = CommandTable::parse(&bytes).unwrap();
        let schema = table.lookup(0x1000).unwrap().params;
        let refs = [ScriptReference::from_scro(0x0100_1234)];
        let locals = ScriptLocals::new();
        let ctx = context(&refs, &locals);
        let mut eval = ImmediateOperandEvaluator;
        let mut validator = TestReferenceValidator;
        assert_eq!(
            decode_parameters(schema, &[1, 0, b'r', 0, 0], &ctx, &mut eval, &mut validator),
            Err(ParamError::InvalidReferenceIndex(0)),
        );
        let decoded = decode_parameters(
            schema,
            &[1, 0, b'r', 1, 0, 0xff],
            &ctx,
            &mut eval,
            &mut validator,
        )
        .unwrap();
        assert_eq!(
            decoded.get(0),
            Some(Param::FormReference {
                type_id: 0x04,
                reference: refs[0],
            }),
        );
    }

    #[test]
    fn ct1_rejects_bad_magic_version_and_record_range() {
        let good = synthetic_ct1(&[(TYPE_INTEGER, 0)]);
        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        assert_eq!(CommandTable::parse(&bad_magic), Err(Ct1Error::BadMagic));

        let mut bad_version = good.clone();
        bad_version[4..6].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(CommandTable::parse(&bad_version), Err(Ct1Error::UnsupportedVersion(3)));

        let mut bad_range = good;
        // First command's first_param @ byte offset 32: put it beyond the one-entry table.
        bad_range[32..36].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(CommandTable::parse(&bad_range), Err(Ct1Error::InvalidParameterRange));
    }
    #[test]
    fn parameter_error_keeps_variant_and_paraminfo_type() {
        let rejected = ParamError::ReferenceRejected { type_id: 0x07, index: 1 };
        assert_eq!(rejected.variant_name(), "ReferenceRejected");
        assert_eq!(rejected.parameter_type(), Some(0x07));
        assert_eq!(rejected.parameter_index(), None);
        assert_eq!(
            rejected.diagnostic_key(None),
            ParamErrorKey { variant: "ReferenceRejected", parameter_type: Some(0x07) },
        );
        let missing = ParamError::MissingRequiredParameter { index: 2 };
        assert_eq!(missing.variant_name(), "MissingRequiredParameter");
        assert_eq!(missing.parameter_index(), Some(2));
        assert_eq!(missing.parameter_type(), None);
        assert_eq!(
            missing.diagnostic_key(Some(0x07)),
            ParamErrorKey { variant: "MissingRequiredParameter", parameter_type: Some(0x07) },
        );
        assert_eq!(
            ParamError::Truncated.diagnostic_key(None),
            ParamErrorKey { variant: "Truncated", parameter_type: None },
        );
    }
}
