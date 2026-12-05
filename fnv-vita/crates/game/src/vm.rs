//! Fallout: New Vegas compiled-script runner (SCDA statement layer).
//!
//! The default run path evaluates IF/ELSEIF and SET expressions with
//! `crate::expr::Evaluator`, dispatching expression functions through the same
//! command registry and host used by statement commands. An explicit
//! `run_with_expr_override` seam remains for isolated tests and diagnostics.
//!
//! The bytecode framing and reference indexing follow nv-rs for FalloutNV.exe
//! 1.4.0.525. Parameter blocks are preserved byte-for-byte; the cursor helpers
//! below decode only explicit primitive/length-delimited layouts. Each command
//! handler still owns the schema and order of its parameters.
//!
//! Storage is fixed-capacity. No allocation is performed by the VM itself.
use core::cell::{Cell, RefCell};
use core::str;
use crate::expr::{ExprFunctions, Evaluator};

pub const MAX_SCRIPT_LOCALS: usize = 128;
pub const MAX_SCRIPT_REFERENCES: usize = 512;
pub const MAX_LOCAL_NAME_BYTES: usize = 32;
pub const MAX_IF_DEPTH: usize = 32;
pub const MAX_COMMANDS: usize = 640;
pub const MAX_UNKNOWN_COMMANDS: usize = 640;
pub const MAX_SCRIPT_LINES: usize = 65_536;

pub const OP_BEGIN: u16 = 0x0010;
pub const OP_END: u16 = 0x0011;
pub const OP_SET: u16 = 0x0015;
pub const OP_IF: u16 = 0x0016;
pub const OP_ELSE: u16 = 0x0017;
pub const OP_ELSEIF: u16 = 0x0018;
pub const OP_ENDIF: u16 = 0x0019;
pub const OP_REF_PREFIX: u16 = 0x001c;
pub const OP_SCRIPT_NAME: u16 = 0x001d;
pub const OP_RETURN: u16 = 0x001e;
pub const FIRST_COMMAND_OPCODE: u16 = 0x1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmError {
    TruncatedStatementHeader,
    TruncatedReferencePrefix,
    NegativeStatementLength,
    StatementOutsideScript,
    InvalidReferenceIndex,
    ReferenceTableFull,
    InvalidBlockHeader,
    BlockOutsideScript,
    InvalidFlowPayload,
    IfStackOverflow,
    UnmatchedElse,
    UnmatchedEndIf,
    UnterminatedIf,
    InvalidSetPayload,
    InvalidSetType,
    InvalidCommandParameter,
    LocalNotFound,
    MissingGlobalReference,
    MissingCommandReference,
    DuplicateLocal,
    TooManyLocals,
    UnknownCommand,
    ExpressionUnsupported,
    ExpressionFailed(ExprFailureReason),
    HostRejected,
    ScriptLineLimit,
}
/// A compact, allocation-free explanation for an expression evaluation failure.
/// Values deliberately identify bytecode markers, table indices, variable IDs,
/// or command opcodes rather than retaining source strings or host error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprFailureReason {
    UnknownFunction { opcode: u16 },
    FunctionNotImplemented { opcode: u16 },
    FunctionRequiresReference { opcode: u16 },
    FunctionParameterFailure { opcode: u16 },
    FunctionExecutionFailed { opcode: u16 },
    LocalVariableNotFound { marker: u8, variable_id: u16 },
    ReferenceIndexInvalid { marker: u8, index: u16 },
    ReferenceVariableNotFound { marker: u8, reference_index: u16, variable_id: u32 },
    ReferenceHasNoForm { marker: u8, index: u16 },
    GlobalReadFailed { reference_index: u16 },
    FormIdNumericConversionFailed { reference_index: u16 },
    ReferencedVariableReadFailed { reference_index: u16, variable_id: u16 },
    DivisionByZero,
    IntegerDivisionFault,
    FloatToIntegerFailed { marker: u8 },
    IntegerLiteralOutOfRange,
    MalformedExpression,
    Unspecified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprError {
    Unsupported,
    Malformed,
    EvaluationFailed(ExprFailureReason),
}

/// The bytecode value/type metadata stored in each SLSD/SCVR pair.
#[derive(Debug, Clone, Copy)]
pub struct LocalDef {
    pub id: u32,
    pub initial_value: f64,
    pub is_integer: bool,
    pub name: [u8; MAX_LOCAL_NAME_BYTES],
    pub name_len: u8,
}

impl LocalDef {
    /// Build a local definition from the paired SLSD (24 bytes) and SCVR
    /// chunks. SLSD layout: uiID @ 0, fValue @ 8, bIsInteger @ 0x10.
    pub fn from_slsd_scvr(slsd: &[u8], scvr: &[u8]) -> Result<Self, VmError> {
        if slsd.len() < 0x18 { return Err(VmError::InvalidSetPayload); }
        let id = read_u32(slsd, 0).ok_or(VmError::InvalidSetPayload)?;
        let initial_value = read_f64(slsd, 8).ok_or(VmError::InvalidSetPayload)?;
        let is_integer = slsd[0x10] != 0;
        let raw_name = scvr.split(|b| *b == 0).next().unwrap_or(&[]);
        let mut name = [0u8; MAX_LOCAL_NAME_BYTES];
        let n = raw_name.len().min(MAX_LOCAL_NAME_BYTES);
        name[..n].copy_from_slice(&raw_name[..n]);
        Ok(Self { id, initial_value, is_integer, name, name_len: n as u8 })
    }

    pub fn name_bytes(&self) -> &[u8] { &self.name[..self.name_len as usize] }
    pub fn name_str(&self) -> Option<&str> { str::from_utf8(self.name_bytes()).ok() }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScriptLocal {
    pub id: u32,
    pub value: f64,
    pub is_integer: bool,
    pub name: [u8; MAX_LOCAL_NAME_BYTES],
    pub name_len: u8,
}
impl ScriptLocal {
    pub fn name_bytes(&self) -> &[u8] { &self.name[..self.name_len as usize] }
}

#[derive(Debug)]
pub struct ScriptLocals {
    entries: [ScriptLocal; MAX_SCRIPT_LOCALS],
    len: usize,
}
impl Default for ScriptLocals { fn default() -> Self { Self::new() } }
impl ScriptLocals {
    pub const fn new() -> Self {
        Self {
            entries: [ScriptLocal { id: 0, value: 0.0, is_integer: false, name: [0; MAX_LOCAL_NAME_BYTES], name_len: 0 }; MAX_SCRIPT_LOCALS],
            len: 0,
        }
    }
    pub fn from_definitions(defs: &[LocalDef]) -> Result<Self, VmError> {
        if defs.len() > MAX_SCRIPT_LOCALS { return Err(VmError::TooManyLocals); }
        let mut out = Self::new();
        for d in defs {
            // c-209: real quest scripts declare a local id twice; the original's lookup finds the first entry,
            // so the later duplicate is ignored (rejecting it stopped the whole quest runtime on the Vita)
            if out.find_index(d.id).is_some() { continue; }
            out.entries[out.len] = ScriptLocal { id: d.id, value: d.initial_value, is_integer: d.is_integer, name: d.name, name_len: d.name_len };
            out.len += 1;
        }
        Ok(out)
    }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    fn find_index(&self, id: u32) -> Option<usize> { self.entries[..self.len].iter().position(|v| v.id == id) }
    pub fn get(&self, id: u32) -> Option<&ScriptLocal> { self.find_index(id).map(|i| &self.entries[i]) }
    pub fn set(&mut self, id: u32, kind: u8, value: f64) -> Result<(), VmError> {
        let i = self.find_index(id).ok_or(VmError::LocalNotFound)?;
        let local = &mut self.entries[i];
        match kind {
            b'f' => local.value = value,
            b'l' | b's' => local.value = normalize_set_value(kind, value),
            _ => return Err(VmError::InvalidSetType),
        }
        Ok(())
    }
    pub fn as_slice(&self) -> &[ScriptLocal] { &self.entries[..self.len] }
}

/// An ordered SCRO/SCRV reference table entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScriptReference {
    pub form_id: Option<u32>,
    pub variable_id: Option<u32>,
}
impl ScriptReference {
    pub const fn from_scro(form_id: u32) -> Self { Self { form_id: Some(form_id), variable_id: None } }
    pub const fn from_scrv(variable_id: u32) -> Self { Self { form_id: None, variable_id: Some(variable_id) } }
}

pub struct ScriptReferences {
    entries: [ScriptReference; MAX_SCRIPT_REFERENCES],
    len: usize,
}
impl Default for ScriptReferences { fn default() -> Self { Self::new() } }
impl ScriptReferences {
    pub const fn new() -> Self { Self { entries: [ScriptReference { form_id: None, variable_id: None }; MAX_SCRIPT_REFERENCES], len: 0 } }
    pub fn push_scro(&mut self, form_id: u32) -> Result<(), VmError> { self.push(ScriptReference::from_scro(form_id)) }
    pub fn push_scrv(&mut self, variable_id: u32) -> Result<(), VmError> { self.push(ScriptReference::from_scrv(variable_id)) }
    fn push(&mut self, entry: ScriptReference) -> Result<(), VmError> {
        if self.len >= MAX_SCRIPT_REFERENCES { return Err(VmError::ReferenceTableFull); }
        self.entries[self.len] = entry;
        self.len += 1;
        Ok(())
    }
    pub fn as_slice(&self) -> &[ScriptReference] { &self.entries[..self.len] }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
}

pub struct ScriptProgram<'a> {
    pub form_id: u32,
    pub code: &'a [u8],
    pub references: &'a [ScriptReference],
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScriptRunContext { pub default_reference: Option<ScriptReference> }

#[derive(Debug, Clone, Copy)]
pub struct ExprContext<'a> {
    pub script_form_id: u32,
    pub line_reference: Option<ScriptReference>,
    pub references: &'a [ScriptReference],
    pub locals: &'a ScriptLocals,
}

/// Existing evaluator seam retained for tests, diagnostics and future overrides.
pub trait ExprEval {
    fn evaluate(&mut self, expression: &[u8], context: &ExprContext<'_>) -> Result<f64, ExprError>;
}
#[derive(Default)]
pub struct UnsupportedExprEval;
impl ExprEval for UnsupportedExprEval {
    fn evaluate(&mut self, _expression: &[u8], _context: &ExprContext<'_>) -> Result<f64, ExprError> { Err(ExprError::Unsupported) }
}

#[derive(Debug, Clone, Copy)]
pub struct Statement<'a> {
    pub opcode: u16,
    pub payload: &'a [u8],
    pub target: Option<ScriptReference>,
    pub start: usize,
    pub payload_start: usize,
    pub next: usize,
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}
fn read_i16(bytes: &[u8], at: usize) -> Option<i16> { read_u16(bytes, at).map(|v| v as i16) }
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn read_f64(bytes: &[u8], at: usize) -> Option<f64> {
    let b = bytes.get(at..at.checked_add(8)?)?;
    Some(f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

pub fn parse_statement<'a>(code: &'a [u8], at: usize, references: &[ScriptReference]) -> Result<Statement<'a>, VmError> {
    parse_statement_with_skip(code, at, references, false)
}
fn parse_statement_with_skip<'a>(code: &'a [u8], at: usize, references: &[ScriptReference], skip_reference: bool) -> Result<Statement<'a>, VmError> {
    let start = at;
    let mut p = at;
    let mut opcode = read_u16(code, p).ok_or(VmError::TruncatedStatementHeader)?;
    p += 2;
    let mut target = None;
    if opcode == OP_REF_PREFIX {
        let reference_index = read_i16(code, p).ok_or(VmError::TruncatedReferencePrefix)?;
        p += 2;
        if !skip_reference {
            if reference_index < 1 { return Err(VmError::InvalidReferenceIndex); }
            target = Some(*references.get(reference_index as usize - 1).ok_or(VmError::InvalidReferenceIndex)?);
        }
        opcode = read_u16(code, p).ok_or(VmError::TruncatedReferencePrefix)?;
        p += 2;
    }
    let signed_len = read_i16(code, p).ok_or(VmError::TruncatedStatementHeader)?;
    p += 2;
    if signed_len < 0 { return Err(VmError::NegativeStatementLength); }
    let payload_len = signed_len as usize;
    let next = p.checked_add(payload_len).ok_or(VmError::StatementOutsideScript)?;
    let payload = code.get(p..next).ok_or(VmError::StatementOutsideScript)?;
    Ok(Statement { opcode, payload, target, start, payload_start: p, next })
}

/// Cursor over a command's raw parameter bytes. The command handler chooses
/// which accessor to call next; no guessed, global parameter schema is applied.
#[derive(Debug, Clone, Copy)]
pub struct CommandParameterReader<'a> {
    bytes: &'a [u8],
    cursor: usize,
}
impl<'a> CommandParameterReader<'a> {
    pub const fn new(bytes: &'a [u8]) -> Self { Self { bytes, cursor: 0 } }
    pub fn raw(&self) -> &'a [u8] { self.bytes }
    pub fn position(&self) -> usize { self.cursor }
    pub fn remaining(&self) -> usize { self.bytes.len().saturating_sub(self.cursor) }
    fn take(&mut self, count: usize) -> Result<&'a [u8], VmError> {
        let end = self.cursor.checked_add(count).ok_or(VmError::InvalidCommandParameter)?;
        let value = self.bytes.get(self.cursor..end).ok_or(VmError::InvalidCommandParameter)?;
        self.cursor = end;
        Ok(value)
    }
    pub fn read_next_u16(&mut self) -> Result<u16, VmError> {
        let b = self.take(2)?; Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn read_next_numeric_i32(&mut self) -> Result<i32, VmError> {
        let b = self.take(4)?; Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn read_next_numeric_f64(&mut self) -> Result<f64, VmError> {
        let b = self.take(8)?; Ok(f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }
    /// Read an expression-operand numeric token (`n` + i32 or `z` + f64).
    pub fn read_next_numeric(&mut self) -> Result<f64, VmError> {
        let marker = *self.take(1)?.first().ok_or(VmError::InvalidCommandParameter)?;
        match marker {
            b'n' => Ok(f64::from(self.read_next_numeric_i32()?)),
            b'z' => self.read_next_numeric_f64(),
            _ => Err(VmError::InvalidCommandParameter),
        }
    }
    /// Read a raw 32-bit FormID. Resolution remains the command/host's job.
    pub fn read_next_form(&mut self) -> Result<u32, VmError> {
        let b = self.take(4)?; Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// Read a u16 byte-length-prefixed string; bytes are returned unchanged.
    pub fn read_next_string(&mut self) -> Result<&'a [u8], VmError> {
        let len = usize::from(self.read_next_u16()?); self.take(len)
    }
    /// Read a signed-i16 byte-length-prefixed compiled expression. This exposes
    /// the bounded bytes; the command-specific handler chooses how to evaluate it.
    pub fn read_next_expression(&mut self) -> Result<&'a [u8], VmError> {
        let b = self.take(2)?;
        let len = i16::from_le_bytes([b[0], b[1]]);
        if len < 0 { return Err(VmError::InvalidCommandParameter); }
        self.take(len as usize)
    }
}

pub struct CommandCall<'a> {
    pub opcode: u16,
    pub name: &'static str,
    /// Complete framed command parameter block, as stored in the SCDA line.
    pub payload: &'a [u8],
    /// Typed cursor over `payload`; the command implementation chooses reads.
    pub params: CommandParameterReader<'a>,
    pub target: Option<ScriptReference>,
    pub script_form_id: u32,
    pub line_number: u32,
    pub references: &'a [ScriptReference],
    pub locals: &'a mut ScriptLocals,
}
impl<'a> CommandCall<'a> {
    pub fn read_next_u16(&mut self) -> Result<u16, VmError> { self.params.read_next_u16() }
    pub fn read_next_numeric(&mut self) -> Result<f64, VmError> { self.params.read_next_numeric() }
    pub fn read_next_numeric_i32(&mut self) -> Result<i32, VmError> { self.params.read_next_numeric_i32() }
    pub fn read_next_numeric_f64(&mut self) -> Result<f64, VmError> { self.params.read_next_numeric_f64() }
    pub fn read_next_form(&mut self) -> Result<u32, VmError> { self.params.read_next_form() }
    pub fn read_next_string(&mut self) -> Result<&'a [u8], VmError> { self.params.read_next_string() }
    pub fn read_next_expression(&mut self) -> Result<&'a [u8], VmError> { self.params.read_next_expression() }
}

/// Read-only caller context for a function invoked inside CExpression. It has
/// the same parameter cursor as statement commands but does not alias mutable
/// script locals while ExprContext is borrowing them immutably.
pub struct ExpressionCommandCall<'a> {
    pub opcode: u16,
    pub name: &'static str,
    pub payload: &'a [u8],
    pub params: CommandParameterReader<'a>,
    pub target: Option<ScriptReference>,
    pub script_form_id: u32,
    pub line_number: u32,
    pub references: &'a [ScriptReference],
    pub locals: &'a ScriptLocals,
}
impl<'a> ExpressionCommandCall<'a> {
    pub fn read_next_u16(&mut self) -> Result<u16, VmError> { self.params.read_next_u16() }
    pub fn read_next_numeric(&mut self) -> Result<f64, VmError> { self.params.read_next_numeric() }
    pub fn read_next_numeric_i32(&mut self) -> Result<i32, VmError> { self.params.read_next_numeric_i32() }
    pub fn read_next_numeric_f64(&mut self) -> Result<f64, VmError> { self.params.read_next_numeric_f64() }
    pub fn read_next_form(&mut self) -> Result<u32, VmError> { self.params.read_next_form() }
    pub fn read_next_string(&mut self) -> Result<&'a [u8], VmError> { self.params.read_next_string() }
    pub fn read_next_expression(&mut self) -> Result<&'a [u8], VmError> { self.params.read_next_expression() }
}

/// Host boundary for world state and engine-specific effects. The getters have
/// rejecting defaults so existing hosts keep compiling but cannot silently
/// supply invented values.
pub trait ScriptHost {
    fn event_matches(&mut self, event_id: u16, target: Option<ScriptReference>) -> bool;
    fn set_global(&mut self, global_form_id: u32, value: f64) -> Result<(), VmError>;
    fn set_reference_variable(&mut self, target: ScriptReference, variable_id: u32, value: f64) -> Result<(), VmError>;
    fn execute_command(&mut self, call: &mut CommandCall<'_>) -> Result<(), VmError>;
    /// Optional host-specific statement dispatch before the ordinary command
    /// handler. Returning `None` preserves the original `execute_command` path.
    /// This keeps the VM generic while allowing hosts to add small command
    /// families without duplicating their main dispatcher.
    fn execute_command_extension(
        &mut self,
        _call: &mut CommandCall<'_>,
    ) -> Option<Result<(), VmError>> {
        None
    }
    fn log_unknown_command_once(&mut self, opcode: u16);
    /// c-294: `Begin MenuMode <type>`: true when that menu is the open one (no type = any menu).
    fn menu_mode_matches(&mut self, _menu_type: u32) -> bool { true }
    fn get_global_value(&mut self, _global_form_id: u32) -> Result<f64, VmError> { Err(VmError::HostRejected) }
    fn get_reference_variable(&mut self, _target: ScriptReference, _variable_id: u16) -> Result<f64, VmError> { Err(VmError::HostRejected) }
    fn execute_expression_command(&mut self, _call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> { Err(VmError::HostRejected) }
    /// Dispatch a CT1 command whose condition flag is clear, but only from a
    /// SET right-hand-side expression. Existing hosts retain their old policy.
    fn execute_set_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        self.execute_expression_command(call)
    }
}

pub type CommandHandler = fn(&mut dyn ScriptHost, &mut CommandCall<'_>) -> Result<(), VmError>;
pub type ExpressionCommandHandler = fn(&mut dyn ScriptHost, &mut ExpressionCommandCall<'_>) -> Result<f64, VmError>;
pub fn host_command_handler(
    host: &mut dyn ScriptHost,
    call: &mut CommandCall<'_>,
) -> Result<(), VmError> {
    match host.execute_command_extension(call) {
        Some(result) => result,
        None => host.execute_command(call),
    }
}
pub fn host_expression_command_handler(host: &mut dyn ScriptHost, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> { host.execute_expression_command(call) }

#[derive(Clone, Copy)]
struct CommandEntry {
    opcode: u16,
    name: &'static str,
    requires_reference: bool,
    handler: CommandHandler,
    expression_handler: Option<ExpressionCommandHandler>,
    set_expression: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError { Full, Duplicate, InvalidOpcode }
pub struct CommandRegistry {
    entries: [Option<CommandEntry>; MAX_COMMANDS],
    len: usize,
    unknown_function_ids: RefCell<[u16; MAX_UNKNOWN_COMMANDS]>,
    unknown_function_count: Cell<usize>,
}
impl Default for CommandRegistry { fn default() -> Self { Self::new() } }
impl CommandRegistry {
    pub const fn new() -> Self {
        Self { entries: [None; MAX_COMMANDS], len: 0, unknown_function_ids: RefCell::new([0; MAX_UNKNOWN_COMMANDS]), unknown_function_count: Cell::new(0) }
    }
    fn register_full(&mut self, opcode: u16, name: &'static str, requires_reference: bool, handler: CommandHandler, expression_handler: Option<ExpressionCommandHandler>, set_expression: bool) -> Result<(), RegistryError> {
        if opcode < FIRST_COMMAND_OPCODE { return Err(RegistryError::InvalidOpcode); }
        if self.entries[..self.len].iter().flatten().any(|e| e.opcode == opcode) { return Err(RegistryError::Duplicate); }
        if self.len >= MAX_COMMANDS { return Err(RegistryError::Full); }
        self.entries[self.len] = Some(CommandEntry { opcode, name, requires_reference, handler, expression_handler, set_expression });
        self.len += 1;
        Ok(())
    }
    pub fn register(&mut self, opcode: u16, name: &'static str, requires_reference: bool, handler: CommandHandler) -> Result<(), RegistryError> {
        self.register_full(opcode, name, requires_reference, handler, None, false)
    }
    pub fn register_host_command(&mut self, opcode: u16, name: &'static str, requires_reference: bool) -> Result<(), RegistryError> {
        self.register(opcode, name, requires_reference, host_command_handler)
    }
    /// Register the same opcode for normal statement calls and expression calls.
    pub fn register_host_expression_command(&mut self, opcode: u16, name: &'static str, requires_reference: bool) -> Result<(), RegistryError> {
        self.register_full(opcode, name, requires_reference, host_command_handler, Some(host_expression_command_handler), false)
    }
    /// Register a CT1 non-condition command that is valid in a SET expression.
    pub fn register_host_set_expression_command(&mut self, opcode: u16, name: &'static str, requires_reference: bool) -> Result<(), RegistryError> {
        self.register_full(opcode, name, requires_reference, host_command_handler, None, true)
    }
    /// Register an expression-only callback alongside the normal host command path.
    pub fn register_expression_handler(&mut self, opcode: u16, name: &'static str, requires_reference: bool, handler: ExpressionCommandHandler) -> Result<(), RegistryError> {
        self.register_full(opcode, name, requires_reference, host_command_handler, Some(handler), false)
    }
    pub fn register_with_handlers(&mut self, opcode: u16, name: &'static str, requires_reference: bool, command_handler: CommandHandler, expression_handler: ExpressionCommandHandler) -> Result<(), RegistryError> {
        self.register_full(opcode, name, requires_reference, command_handler, Some(expression_handler), false)
    }
    fn get(&self, opcode: u16) -> Option<CommandEntry> {
        self.entries[..self.len].iter().flatten().find(|e| e.opcode == opcode).copied()
    }
    fn log_unknown_function_once(&self, host: &mut dyn ScriptHost, opcode: u16) {
        let count = self.unknown_function_count.get();
        if count >= MAX_UNKNOWN_COMMANDS { return; }
        if self.unknown_function_ids.borrow()[..count].contains(&opcode) { return; }
        self.unknown_function_ids.borrow_mut()[count] = opcode;
        self.unknown_function_count.set(count + 1);
        host.log_unknown_command_once(opcode);
    }
    pub fn clear_unknown_function_log_cache(&mut self) { self.unknown_function_count.set(0); }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
}
struct VmExpressionAdapter<'a> {
    commands: &'a CommandRegistry,
    host: &'a mut dyn ScriptHost,
    line_number: u32,
    set_context: bool,
}
impl<'a> ExprFunctions for VmExpressionAdapter<'a> {
    fn global_value(&mut self, form_id: u32) -> Result<f64, ExprError> {
        self.host.get_global_value(form_id).map_err(|_| {
            ExprError::EvaluationFailed(ExprFailureReason::GlobalReadFailed { reference_index: 0 })
        })
    }
    fn referenced_variable(&mut self, reference: ScriptReference, variable_id: u16) -> Result<f64, ExprError> {
        self.host.get_reference_variable(reference, variable_id).map_err(|_| {
            ExprError::EvaluationFailed(ExprFailureReason::ReferencedVariableReadFailed {
                reference_index: 0,
                variable_id,
            })
        })
    }
    fn call(&mut self, func_id: u16, params: &[u8], target: Option<ScriptReference>, ctx: &ExprContext<'_>) -> Result<f64, ExprError> {
        let entry = self.commands.get(func_id).ok_or(ExprError::EvaluationFailed(
            ExprFailureReason::FunctionNotImplemented { opcode: func_id },
        ))?;
        let handler = entry.expression_handler;
        if handler.is_none() && (!self.set_context || !entry.set_expression) {
            return Err(ExprError::EvaluationFailed(ExprFailureReason::FunctionNotImplemented { opcode: func_id }));
        }
        if entry.requires_reference && target.is_none() {
            return Err(ExprError::EvaluationFailed(
                ExprFailureReason::FunctionRequiresReference { opcode: func_id },
            ));
        }
        let mut call = ExpressionCommandCall {
            opcode: func_id,
            name: entry.name,
            payload: params,
            params: CommandParameterReader::new(params),
            target,
            script_form_id: ctx.script_form_id,
            line_number: self.line_number,
            references: ctx.references,
            locals: ctx.locals,
        };
        let result = match handler {
            Some(handler) => handler(self.host, &mut call),
            None => self.host.execute_set_expression_command(&mut call),
        };
        result.map_err(|error| {
            let reason = match error {
                VmError::UnknownCommand => ExprFailureReason::FunctionNotImplemented { opcode: func_id },
                VmError::MissingCommandReference => ExprFailureReason::FunctionRequiresReference { opcode: func_id },
                VmError::InvalidCommandParameter => ExprFailureReason::FunctionParameterFailure { opcode: func_id },
                _ => ExprFailureReason::FunctionExecutionFailed { opcode: func_id },
            };
            ExprError::EvaluationFailed(reason)
        })
    }
    fn is_known_function(&self, func_id: u16) -> bool {
        self.commands.get(func_id).map_or(false, |entry| {
            entry.expression_handler.is_some() || (self.set_context && entry.set_expression)
        })
    }
    fn log_unknown_function_once(&mut self, func_id: u16) {
        self.commands.log_unknown_function_once(self.host, func_id);
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct IfFrame { open: bool, branch_taken: bool }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunReport { pub lines_parsed: u32, pub bytes_consumed: usize, pub returned: bool }

pub struct ScriptVm {
    if_stack: [IfFrame; MAX_IF_DEPTH],
    if_depth: usize,
    skip_remaining: u32,
    unknown_ids: [u16; MAX_UNKNOWN_COMMANDS],
    unknown_count: usize,
    /// c-294: opcode of the statement run last (names the failing command in error logs).
    pub last_opcode: u16,
}
impl Default for ScriptVm { fn default() -> Self { Self::new() } }

enum ExpressionMode<'a> { Integrated, Override(&'a mut dyn ExprEval) }

impl ScriptVm {
    pub const fn new() -> Self {
        Self { if_stack: [IfFrame { open: false, branch_taken: false }; MAX_IF_DEPTH], if_depth: 0, skip_remaining: 0, unknown_ids: [0; MAX_UNKNOWN_COMMANDS], unknown_count: 0, last_opcode: 0 }
    }
    pub fn clear_unknown_log_cache(&mut self) { self.unknown_count = 0; }
    fn log_unknown_once(&mut self, host: &mut dyn ScriptHost, opcode: u16) {
        if self.unknown_ids[..self.unknown_count].contains(&opcode) { return; }
        if self.unknown_count < MAX_UNKNOWN_COMMANDS {
            self.unknown_ids[self.unknown_count] = opcode;
            self.unknown_count += 1;
            host.log_unknown_command_once(opcode);
        }
    }
    fn expression_value(mode: &mut ExpressionMode<'_>, program: &ScriptProgram<'_>, locals: &ScriptLocals, host: &mut dyn ScriptHost, commands: &CommandRegistry, target: Option<ScriptReference>, line_number: u32, bytes: &[u8], set_context: bool) -> Result<f64, VmError> {
        let context = ExprContext { script_form_id: program.form_id, line_reference: target, references: program.references, locals };
        let result = match mode {
            ExpressionMode::Override(expr) => expr.evaluate(bytes, &context),
            ExpressionMode::Integrated => {
                let mut adapter = VmExpressionAdapter { commands, host, line_number, set_context };
                let mut evaluator = Evaluator::new(&mut adapter);
                evaluator.evaluate(bytes, &context)
            }
        };
        result.map_err(|e| {
            #[cfg(not(target_os = "vita"))]
            if std::env::var_os("FNV_EXPR_DEBUG").is_some() { // c-117: PC diagnostic only
                eprintln!("[FNV_EXPR_DEBUG] script={:08X} line={line_number} err={e:?} bytes={bytes:02X?}", program.form_id);
            }
            e
        }).map_err(|e| match e {
            ExprError::Unsupported => VmError::ExpressionUnsupported,
            ExprError::Malformed => VmError::ExpressionFailed(ExprFailureReason::MalformedExpression),
            ExprError::EvaluationFailed(reason) => VmError::ExpressionFailed(reason),
        })
    }

    /// Execute a script using the integrated CExpression evaluator and the same
    /// host/registry for command and expression-function dispatch.
    pub fn run(&mut self, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, commands: &CommandRegistry) -> Result<RunReport, VmError> {
        self.run_with_context(program, locals, host, commands, ScriptRunContext::default())
    }
    pub fn run_with_context(&mut self, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, commands: &CommandRegistry, run_context: ScriptRunContext) -> Result<RunReport, VmError> {
        let mut mode = ExpressionMode::Integrated;
        self.run_inner(program, locals, host, commands, run_context, &mut mode)
    }
    /// Explicit evaluator override retained for hand-built VM tests and tools.
    pub fn run_with_expr_override(&mut self, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, expressions: &mut dyn ExprEval, commands: &CommandRegistry) -> Result<RunReport, VmError> {
        self.run_with_context_and_expr_override(program, locals, host, expressions, commands, ScriptRunContext::default())
    }
    pub fn run_with_context_and_expr_override(&mut self, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, expressions: &mut dyn ExprEval, commands: &CommandRegistry, run_context: ScriptRunContext) -> Result<RunReport, VmError> {
        let mut mode = ExpressionMode::Override(expressions);
        self.run_inner(program, locals, host, commands, run_context, &mut mode)
    }
    fn run_inner(&mut self, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, commands: &CommandRegistry, run_context: ScriptRunContext, mode: &mut ExpressionMode<'_>) -> Result<RunReport, VmError> {
        self.if_depth = 0;
        self.if_stack[0] = IfFrame::default();
        self.skip_remaining = 0;
        let mut pc = 0usize;
        let mut line_number = 0u32;
        let mut returned = false;
        while pc < program.code.len() {
            if line_number as usize >= MAX_SCRIPT_LINES { return Err(VmError::ScriptLineLimit); }
            let skipping = self.skip_remaining != 0;
            let statement = parse_statement_with_skip(program.code, pc, program.references, skipping)?;
            line_number = line_number.saturating_add(1);
            pc = statement.next;
            let effective_target = statement.target.or(run_context.default_reference);
            if skipping { self.skip_remaining -= 1; continue; }
            self.last_opcode = statement.opcode;
            match statement.opcode {
                OP_BEGIN => {
                    if statement.payload.len() < 6 { return Err(VmError::InvalidBlockHeader); } // c-094: real BEGIN = u16 event + u32 span + optional u16 param count + typed params (VCG01: 13 bytes)
                    let event_raw = read_i16(statement.payload, 0).ok_or(VmError::InvalidBlockHeader)?;
                    if !(0..0x26).contains(&event_raw) { return Err(VmError::InvalidBlockHeader); }
                    let event_id = event_raw as u16;
                    let span = read_u32(statement.payload, 2).ok_or(VmError::InvalidBlockHeader)? as usize;
                    // c-294: MenuMode (event 1) with a menu-type argument: u16 count at 6, then type byte + i32.
                    let menu_type = if event_id == 1 && statement.payload.len() >= 13 && read_i16(statement.payload, 6).unwrap_or(0) >= 1 {
                        read_u32(statement.payload, 9)
                    } else { None };
                    // c-296: a reference argument (`Begin OnTriggerEnter player`: type byte b'r' + u16 1-based
                    // SCRO index) is the actor the event must come from; no argument = any actor.
                    let block_ref = if event_id != 1 && statement.payload.len() >= 11 && read_i16(statement.payload, 6).unwrap_or(0) >= 1 && statement.payload[8] == b'r' {
                        read_i16(statement.payload, 9).and_then(|index| program.references.get((index as usize).wrapping_sub(1))).copied()
                    } else { None };
                    let _ = effective_target;
                    let matches = host.event_matches(event_id, block_ref)
                        && menu_type.map_or(true, |menu| host.menu_mode_matches(menu));
                    if !matches {
                        pc = pc.checked_add(span).ok_or(VmError::BlockOutsideScript)?;
                        if pc > program.code.len() { return Err(VmError::BlockOutsideScript); }
                    }
                }
                OP_END | OP_SCRIPT_NAME => { if !statement.payload.is_empty() { return Err(VmError::InvalidFlowPayload); } }
                OP_RETURN => {
                    if !statement.payload.is_empty() { return Err(VmError::InvalidFlowPayload); }
                    returned = true;
                    // RETURN terminates this script run. Its enclosing IF frames
                    // are no longer live, even when the compiled stream carries
                    // the structural ENDIF after the RETURN instruction.
                    self.if_depth = 0;
                    self.if_stack[0] = IfFrame::default();
                    self.skip_remaining = 0;
                    break;
                }
                OP_IF | OP_ELSEIF => {
                    let (skip_lines, expr_bytes) = parse_condition_payload(statement.payload)?;
                    if statement.opcode == OP_IF {
                        // The executable keeps a base level at depth zero.
                        // A new IF nests only when the current level is nonzero.
                        if self.if_stack[self.if_depth].open || self.if_stack[self.if_depth].branch_taken {
                            if self.if_depth + 1 >= MAX_IF_DEPTH { return Err(VmError::IfStackOverflow); }
                            self.if_depth += 1;
                        }
                        self.if_stack[self.if_depth] = IfFrame { open: true, branch_taken: false };
                    }
                    let frame_index = self.if_depth;
                    if self.if_stack[frame_index].branch_taken {
                        self.skip_remaining = self.skip_remaining.wrapping_add(skip_lines);
                    } else {
                        let value = Self::expression_value(mode, program, locals, host, commands, effective_target, line_number, expr_bytes, false)?;
                        if value != 0.0 { self.if_stack[frame_index].branch_taken = true; } else { self.skip_remaining = self.skip_remaining.wrapping_add(skip_lines); }
                    }
                }
                OP_ELSE => {
                    let skip_lines = parse_else_payload(statement.payload)?;
                    let frame = &mut self.if_stack[self.if_depth];
                    if frame.branch_taken { self.skip_remaining = self.skip_remaining.wrapping_add(skip_lines); } else { frame.branch_taken = true; }
                }
                OP_ENDIF => {
                    if !statement.payload.is_empty() { return Err(VmError::InvalidFlowPayload); }
                    self.if_stack[self.if_depth] = IfFrame::default();
                    if self.if_depth != 0 { self.if_depth -= 1; }
                }
                OP_SET => Self::execute_set(mode, program, locals, host, commands, statement, effective_target, line_number)?,
                opcode if opcode >= FIRST_COMMAND_OPCODE => {
                    let Some(entry) = commands.get(opcode) else { self.log_unknown_once(host, opcode); return Err(VmError::UnknownCommand); };
                    if entry.requires_reference && effective_target.is_none() { return Err(VmError::MissingCommandReference); }
                    let mut call = CommandCall { opcode, name: entry.name, payload: statement.payload, params: CommandParameterReader::new(statement.payload), target: effective_target, script_form_id: program.form_id, line_number, references: program.references, locals };
                    (entry.handler)(host, &mut call)?;
                }
                _ => return Err(VmError::InvalidFlowPayload),
            }
        }
        Ok(RunReport { lines_parsed: line_number, bytes_consumed: pc, returned })
    }
    fn execute_set(mode: &mut ExpressionMode<'_>, program: &ScriptProgram<'_>, locals: &mut ScriptLocals, host: &mut dyn ScriptHost, commands: &CommandRegistry, statement: Statement<'_>, line_reference: Option<ScriptReference>, line_number: u32) -> Result<(), VmError> {
        let bytes = statement.payload;
        let mut p = 0usize;
        let mut kind = *bytes.get(p).ok_or(VmError::InvalidSetPayload)?;
        p += 1;
        let mut target_ref = None;
        if kind == b'G' || kind == b'r' {
            let ref_index = read_i16(bytes, p).ok_or(VmError::InvalidSetPayload)?;
            p += 2;
            if ref_index < 1 { return Err(VmError::InvalidReferenceIndex); }
            target_ref = Some(*program.references.get(ref_index as usize - 1).ok_or(VmError::InvalidReferenceIndex)?);
            if kind == b'r' { kind = *bytes.get(p).ok_or(VmError::InvalidSetPayload)?; p += 1; }
        }
        let variable_id = if kind == b'G' { None } else {
            let id = read_i16(bytes, p).ok_or(VmError::InvalidSetPayload)?;
            p += 2;
            if id < 0 { return Err(VmError::InvalidSetPayload); }
            Some(id as u32)
        };
        let expression_len = read_i16(bytes, p).ok_or(VmError::InvalidSetPayload)?;
        p += 2;
        if expression_len < 0 { return Err(VmError::InvalidSetPayload); }
        let end = p.checked_add(expression_len as usize).ok_or(VmError::InvalidSetPayload)?;
        let expression = bytes.get(p..end).ok_or(VmError::InvalidSetPayload)?;
        if end != bytes.len() { return Err(VmError::InvalidSetPayload); }
        match kind { b'f' | b'l' | b's' | b'G' => {}, _ => return Err(VmError::InvalidSetType) }
        let value = Self::expression_value(mode, program, locals, host, commands, line_reference, line_number, expression, true)?;
        match kind {
            b'f' | b'l' | b's' => {
                if let Some(target) = target_ref {
                    host.set_reference_variable(target, variable_id.ok_or(VmError::InvalidSetPayload)?, normalize_set_value(kind, value))?;
                } else { locals.set(variable_id.ok_or(VmError::InvalidSetPayload)?, kind, value)?; }
            }
            b'G' => { let global = target_ref.and_then(|r| r.form_id).ok_or(VmError::MissingGlobalReference)?; host.set_global(global, value)?; }
            _ => return Err(VmError::InvalidSetType),
        }
        Ok(())
    }
}
#[inline]
fn cvttsd2si_i32(value: f64) -> i32 {
    let truncated = value.trunc();
    if !truncated.is_finite()
        || truncated < i32::MIN as f64
        || truncated >= i32::MAX as f64 + 1.0
    {
        i32::MIN
    } else {
        truncated as i32
    }
}
fn normalize_set_value(kind: u8, value: f64) -> f64 { match kind { b'l' | b's' => f64::from(cvttsd2si_i32(value)), _ => value } }
fn parse_condition_payload(payload: &[u8]) -> Result<(u32, &[u8]), VmError> {
    let count = read_i16(payload, 0).ok_or(VmError::InvalidFlowPayload)?;
    let size = read_i16(payload, 2).ok_or(VmError::InvalidFlowPayload)?;
    if size < 0 { return Err(VmError::InvalidFlowPayload); }
    let end = 4usize.checked_add(size as usize).ok_or(VmError::InvalidFlowPayload)?;
    if end != payload.len() { return Err(VmError::InvalidFlowPayload); }
    Ok((count as i32 as u32, &payload[4..end]))
}
fn parse_else_payload(payload: &[u8]) -> Result<u32, VmError> {
    if payload.len() != 2 { return Err(VmError::InvalidFlowPayload); }
    let count = read_i16(payload, 0).ok_or(VmError::InvalidFlowPayload)?;
    Ok(count as i32 as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestHost {
        events: Vec<u16>,
        commands: Vec<(u16, usize, Option<u32>)>,
        globals: Vec<(u32, f64)>,
        ref_vars: Vec<(u32, u32, f64)>,
        unknown: Vec<u16>,
        event_accept: bool,
        expression_result: f64,
        expression_calls: Vec<u16>,
        expression_targets: Vec<Option<u32>>,
        expression_param_blocks: Vec<Vec<u8>>,
        command_expression_params: Vec<Vec<u8>>,
        global_reads: Vec<u32>,
        reference_reads: Vec<(u32, u16)>,
    }

    impl ScriptHost for TestHost {
        fn event_matches(&mut self, event_id: u16, _target: Option<ScriptReference>) -> bool {
            self.events.push(event_id);
            self.event_accept
        }
        fn set_global(&mut self, id: u32, value: f64) -> Result<(), VmError> {
            self.globals.push((id, value)); Ok(())
        }
        fn set_reference_variable(&mut self, target: ScriptReference, id: u32, value: f64) -> Result<(), VmError> {
            self.ref_vars.push((target.form_id.unwrap_or(0), id, value)); Ok(())
        }
        fn execute_command(&mut self, call: &mut CommandCall<'_>) -> Result<(), VmError> {
            if call.opcode == 0x1030 {
                let expression = call.read_next_expression()?;
                self.command_expression_params.push(expression.to_vec());
            }
            self.commands.push((call.opcode, call.payload.len(), call.target.and_then(|r| r.form_id)));
            Ok(())
        }
        fn execute_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
            self.expression_calls.push(call.opcode);
            self.expression_targets.push(call.target.and_then(|r| r.form_id));
            self.expression_param_blocks.push(call.payload.to_vec());
            Ok(self.expression_result)
        }
        fn get_global_value(&mut self, form_id: u32) -> Result<f64, VmError> {
            self.global_reads.push(form_id);
            Ok(10.5)
        }
        fn get_reference_variable(&mut self, target: ScriptReference, variable_id: u16) -> Result<f64, VmError> {
            self.reference_reads.push((target.form_id.unwrap_or(0), variable_id));
            Ok(2.5)
        }
        fn log_unknown_command_once(&mut self, opcode: u16) { self.unknown.push(opcode); }
    }

    /// Test-only expression evaluator: a one-byte truth literal, or an
    /// eight-byte f64 literal. It is not the game's CExpression encoding.
    struct TestExpr;
    impl ExprEval for TestExpr {
        fn evaluate(&mut self, bytes: &[u8], _ctx: &ExprContext<'_>) -> Result<f64, ExprError> {
            match bytes.len() {
                1 => Ok(if bytes[0] == 0 { 0.0 } else { 1.0 }),
                8 => read_f64(bytes, 0).ok_or(ExprError::Malformed),
                _ => Err(ExprError::Malformed),
            }
        }
    }

    fn word(out: &mut Vec<u8>, v: u16) { out.extend_from_slice(&v.to_le_bytes()); }
    fn signed(out: &mut Vec<u8>, v: i16) { out.extend_from_slice(&v.to_le_bytes()); }
    fn line(out: &mut Vec<u8>, opcode: u16, payload: &[u8]) {
        word(out, opcode);
        signed(out, payload.len() as i16);
        out.extend_from_slice(payload);
    }
    fn command_registry(opcodes: &[u16]) -> CommandRegistry {
        let mut r = CommandRegistry::new();
        for op in opcodes { r.register_host_command(*op, "test-command", false).unwrap(); }
        r
    }
    fn run(code: &[u8], locals: &mut ScriptLocals, refs: &[ScriptReference], host: &mut TestHost, commands: &mut CommandRegistry, vm: &mut ScriptVm) -> Result<RunReport, VmError> {
        let p = ScriptProgram { form_id: 0x0100_0001, code, references: refs };
        vm.run_with_expr_override(&p, locals, host, &mut TestExpr, commands)
    }

    #[test]
    fn reference_prefix_is_consumed_as_part_of_command_line() {
        let refs = [ScriptReference::from_scro(0x0100_1234)];
        let mut code = Vec::new();
        word(&mut code, OP_REF_PREFIX);
        signed(&mut code, 1); // c-079: 1-based (first SCRO)
        word(&mut code, 0x1021);
        signed(&mut code, 2);
        code.extend_from_slice(&[0xaa, 0xbb]);
        let parsed = parse_statement(&code, 0, &refs).unwrap();
        assert_eq!(parsed.opcode, 0x1021);
        assert_eq!(parsed.payload, &[0xaa, 0xbb]);
        assert_eq!(parsed.target, Some(refs[0]));
        assert_eq!(parsed.next, code.len());

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &refs, &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1021, 2, Some(0x0100_1234))]);
    }

    #[test]
    fn unmatched_begin_skips_its_byte_span_including_end_marker() {
        let mut code = Vec::new();
        let mut begin = Vec::new();
        word(&mut begin, 4); // event id
        begin.extend_from_slice(&8u32.to_le_bytes()); // two complete 4-byte lines
        line(&mut code, OP_BEGIN, &begin);
        line(&mut code, 0x1021, &[]);
        line(&mut code, OP_END, &[]);
        line(&mut code, 0x1022, &[]);

        let mut registry = command_registry(&[0x1021, 0x1022]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost { event_accept: false, ..TestHost::default() };
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.events, [4]);
        assert_eq!(host.commands, [(0x1022, 0, None)]);
    }

    #[test]
    fn false_if_skips_body_then_else_runs() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 1); // skip the next logical line
        signed(&mut condition, 1); // one-byte expression
        condition.push(0); // false
        line(&mut code, OP_IF, &condition);
        line(&mut code, 0x1021, &[]); // skipped
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 0);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1022, &[]); // executed
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021, 0x1022]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1022, 0, None)]);
    }

    #[test]
    fn taken_if_skips_else_body_using_else_line_count() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, 1);
        condition.push(1);
        line(&mut code, OP_IF, &condition);
        line(&mut code, 0x1021, &[]); // executed
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 1); // skip one line
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1022, &[]); // skipped
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021, 0x1022]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1021, 0, None)]);
    }
    #[test]
    fn false_outer_if_skips_nested_if_begin_end_else_and_return_by_count() {
        let mut code = Vec::new();
        let mut outer_condition = Vec::new();
        signed(&mut outer_condition, 7); // seven following logical lines are skipped
        signed(&mut outer_condition, 1);
        outer_condition.push(0);
        line(&mut code, OP_IF, &outer_condition);

        let mut inner_condition = Vec::new();
        signed(&mut inner_condition, 0);
        signed(&mut inner_condition, 1);
        inner_condition.push(1);
        line(&mut code, OP_IF, &inner_condition); // skipped nested IF
        let mut begin = Vec::new();
        word(&mut begin, 0);
        begin.extend_from_slice(&0u32.to_le_bytes());
        line(&mut code, OP_BEGIN, &begin); // skipped BEGIN still counts as one line
        line(&mut code, OP_RETURN, &[]); // RETURN in a skipped span does not terminate the run
        line(&mut code, OP_END, &[]); // END is another skipped line
        let mut inner_else = Vec::new();
        signed(&mut inner_else, 0);
        line(&mut code, OP_ELSE, &inner_else);
        line(&mut code, 0x1022, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let mut outer_else = Vec::new();
        signed(&mut outer_else, 0);
        line(&mut code, OP_ELSE, &outer_else);
        line(&mut code, 0x1023, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1022, 0x1023]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let report = run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(!report.returned);
        assert_eq!(host.commands, [(0x1023, 0, None)]);
    }
    #[test]
    fn skipped_reference_prefix_is_not_resolved() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 1);
        signed(&mut condition, 1);
        condition.push(0);
        line(&mut code, OP_IF, &condition);

        let skipped_at = code.len();
        word(&mut code, OP_REF_PREFIX);
        signed(&mut code, 99); // invalid table index, ignored while the line is skipped
        word(&mut code, 0x1021);
        signed(&mut code, 0);
        assert!(matches!(parse_statement(&code, skipped_at, &[]), Err(VmError::InvalidReferenceIndex)));

        let mut else_payload = Vec::new();
        signed(&mut else_payload, 0);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1022, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021, 0x1022]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1022, 0, None)]);
    }
    #[test]
    fn unmatched_else_elseif_and_endif_use_the_base_level() {
        let mut code = Vec::new();
        let mut elseif = Vec::new();
        signed(&mut elseif, 0);
        signed(&mut elseif, 1);
        elseif.push(1);
        line(&mut code, OP_ELSEIF, &elseif);
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 0);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, OP_ENDIF, &[]);
        line(&mut code, 0x1021, &[]);

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1021, 0, None)]);
        assert_eq!(vm.if_depth, 0);
    }
    #[test]
    fn if_frame_survives_end_and_a_following_begin() {
        let mut code = Vec::new();
        let mut begin = Vec::new();
        word(&mut begin, 0);
        begin.extend_from_slice(&0u32.to_le_bytes());
        line(&mut code, OP_BEGIN, &begin);
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, 1);
        condition.push(1);
        line(&mut code, OP_IF, &condition);
        line(&mut code, OP_END, &[]);
        line(&mut code, OP_BEGIN, &begin);
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 0);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, OP_ENDIF, &[]);
        line(&mut code, 0x1021, &[]);
        line(&mut code, OP_END, &[]);

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost { event_accept: true, ..TestHost::default() };
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.events, [0, 0]);
        assert_eq!(host.commands, [(0x1021, 0, None)]);
    }
    #[test]
    fn open_if_at_end_of_script_is_not_a_vm_error() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, 1);
        condition.push(1);
        line(&mut code, OP_IF, &condition);
        let mut registry = CommandRegistry::new();
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let report = run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(!report.returned);
        assert!(vm.if_stack[0].open);
    }
    #[test]
    fn set_writes_typed_local_using_expr_seam() {
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&7u32.to_le_bytes());
        slsd[8..16].copy_from_slice(&2.5f64.to_le_bytes());
        slsd[0x10] = 0;
        let def = LocalDef::from_slsd_scvr(&slsd, b"fValue\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[def]).unwrap();
        let mut code = Vec::new();
        let mut payload = vec![b'f'];
        signed(&mut payload, 7);
        signed(&mut payload, 8);
        payload.extend_from_slice(&42.25f64.to_le_bytes());
        line(&mut code, OP_SET, &payload);

        let mut registry = CommandRegistry::new();
        let mut vm = ScriptVm::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(locals.get(7).unwrap().value, 42.25);
        assert_eq!(locals.get(7).unwrap().name_bytes(), b"fValue");
    }

    #[test]
    fn return_stops_before_following_line() {
        let mut code = Vec::new();
        line(&mut code, OP_RETURN, &[]);
        line(&mut code, 0x1021, &[]);
        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let report = run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(report.returned);
        assert_eq!(host.commands.len(), 0);
        assert_eq!(report.bytes_consumed, 4);
    }
    #[test]
    fn return_inside_if_unwinds_frame_before_compiled_endif() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 0); // no body lines are skipped for the true branch
        signed(&mut condition, 1); // one-byte expression
        condition.push(1); // true
        line(&mut code, OP_IF, &condition);
        line(&mut code, OP_RETURN, &[]);
        line(&mut code, OP_ENDIF, &[]); // structural tail is not executed

        let mut registry = CommandRegistry::new();
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let report = run(
            &code,
            &mut locals,
            &[],
            &mut host,
            &mut registry,
            &mut vm,
        )
        .unwrap();

        assert!(report.returned);
        assert_eq!(report.bytes_consumed, 13); // IF + RETURN; not the ENDIF tail
        assert_eq!(vm.if_depth, 0);
        assert_eq!(vm.skip_remaining, 0);
        assert!(host.commands.is_empty());
    }
    #[test]
    fn return_inside_nested_ifs_across_begin_stops_run() {
        let mut code = Vec::new();
        let mut begin = Vec::new();
        word(&mut begin, 0);
        begin.extend_from_slice(&0u32.to_le_bytes());
        line(&mut code, OP_BEGIN, &begin);
        let mut outer_condition = Vec::new();
        signed(&mut outer_condition, 0);
        signed(&mut outer_condition, 1);
        outer_condition.push(1);
        line(&mut code, OP_IF, &outer_condition);
        line(&mut code, OP_BEGIN, &begin);
        let mut inner_condition = Vec::new();
        signed(&mut inner_condition, 0);
        signed(&mut inner_condition, 1);
        inner_condition.push(1);
        line(&mut code, OP_IF, &inner_condition);
        line(&mut code, OP_RETURN, &[]);
        line(&mut code, OP_ENDIF, &[]);
        line(&mut code, OP_END, &[]);
        line(&mut code, OP_ENDIF, &[]);
        line(&mut code, OP_END, &[]);
        line(&mut code, 0x1021, &[]);

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost { event_accept: true, ..TestHost::default() };
        let report = run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(report.returned);
        assert_eq!(report.bytes_consumed, 42); // outer BEGIN + IF + inner BEGIN + IF + RETURN
        assert_eq!(vm.if_depth, 0);
        assert_eq!(vm.skip_remaining, 0);
        assert_eq!(host.events, [0, 0]);
        assert!(host.commands.is_empty());
    }
    #[test]
    fn negative_if_jump_count_uses_sign_extended_wrapping_skip() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, -1);
        signed(&mut condition, 1);
        condition.push(0);
        line(&mut code, OP_IF, &condition);
        line(&mut code, 0x1021, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(host.commands.is_empty());
        assert_eq!(vm.skip_remaining, u32::MAX - 2);
    }
    #[test]
    fn negative_else_jump_count_uses_sign_extended_wrapping_skip() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, 1);
        condition.push(1);
        line(&mut code, OP_IF, &condition);
        let mut else_payload = Vec::new();
        signed(&mut else_payload, -1);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1021, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert!(host.commands.is_empty());
        assert_eq!(vm.skip_remaining, u32::MAX - 2);
    }
    #[test]
    fn unsupported_expression_fails_closed() {
        let mut code = Vec::new();
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, 1);
        condition.push(1);
        line(&mut code, OP_IF, &condition);
        let p = ScriptProgram { form_id: 1, code: &code, references: &[] };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let mut expr = UnsupportedExprEval;
        assert_eq!(vm.run_with_expr_override(&p, &mut locals, &mut host, &mut expr, &mut CommandRegistry::new()), Err(VmError::ExpressionUnsupported));
    }

    #[test]
    fn unknown_command_is_logged_once_and_fails_closed() {
        let mut code = Vec::new();
        line(&mut code, 0x1777, &[]);
        let p = ScriptProgram { form_id: 1, code: &code, references: &[] };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let mut expr = TestExpr;
        let mut registry = CommandRegistry::new();
        assert_eq!(vm.run_with_expr_override(&p, &mut locals, &mut host, &mut expr, &mut registry), Err(VmError::UnknownCommand));
        assert_eq!(vm.run_with_expr_override(&p, &mut locals, &mut host, &mut expr, &mut registry), Err(VmError::UnknownCommand));
        assert_eq!(host.unknown, [0x1777]);
    }

    #[test]
    fn rejects_truncated_and_negative_lengths() {
        assert_eq!(parse_statement(&[0x10, 0], 0, &[]).err(), Some(VmError::TruncatedStatementHeader));
        assert_eq!(parse_statement(&[0x21, 0x10, 0xff, 0xff], 0, &[]).err(), Some(VmError::NegativeStatementLength));
    }

    #[test]
    fn elseif_can_take_branch_after_false_if() {
        let mut code = Vec::new();
        let mut first = Vec::new();
        signed(&mut first, 1);
        signed(&mut first, 1);
        first.push(0);
        line(&mut code, OP_IF, &first);
        line(&mut code, 0x1021, &[]); // skipped by the false IF
        let mut elseif = Vec::new();
        signed(&mut elseif, 1);
        signed(&mut elseif, 1);
        elseif.push(1);
        line(&mut code, OP_ELSEIF, &elseif);
        line(&mut code, 0x1022, &[]); // selected branch
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 1);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1023, &[]); // skipped by taken ELSEIF
        line(&mut code, OP_ENDIF, &[]);

        let mut registry = command_registry(&[0x1021, 0x1022, 0x1023]);
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        run(&code, &mut locals, &[], &mut host, &mut registry, &mut vm).unwrap();
        assert_eq!(host.commands, [(0x1022, 0, None)]);
    }

    #[test]
    fn set_global_and_referenced_script_variable_resolve_scro_entries() {
        let refs = [ScriptReference::from_scro(0x0100_4000)];
        let mut code = Vec::new();

        // set G 0 to 11.5
        let mut global = vec![b'G'];
        signed(&mut global, 1); // c-079: 1-based
        signed(&mut global, 8);
        global.extend_from_slice(&11.5f64.to_le_bytes());
        line(&mut code, OP_SET, &global);

        // set r 0 f 3 to 9.25
        let mut referenced = vec![b'r'];
        signed(&mut referenced, 1); // c-079: 1-based
        referenced.push(b'f');
        signed(&mut referenced, 3);
        signed(&mut referenced, 8);
        referenced.extend_from_slice(&9.25f64.to_le_bytes());
        line(&mut code, OP_SET, &referenced);

        let p = ScriptProgram { form_id: 1, code: &code, references: &refs };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let mut expr = TestExpr;
        vm.run_with_expr_override(&p, &mut locals, &mut host, &mut expr, &mut CommandRegistry::new()).unwrap();
        assert_eq!(host.globals, [(0x0100_4000, 11.5)]);
        assert_eq!(host.ref_vars, [(0x0100_4000, 3, 9.25)]);
    }

    #[test]
    fn default_run_reference_is_used_when_line_has_no_prefix() {
        let mut code = Vec::new();
        line(&mut code, 0x1021, &[]);
        let mut registry = {
            let mut r = CommandRegistry::new();
            r.register_host_command(0x1021, "requires-target", true).unwrap();
            r
        };
        let p = ScriptProgram { form_id: 1, code: &code, references: &[] };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut host = TestHost::default();
        let mut expr = TestExpr;
        let context = ScriptRunContext { default_reference: Some(ScriptReference::from_scro(0x0100_2222)) };
        vm.run_with_context_and_expr_override(&p, &mut locals, &mut host, &mut expr, &mut registry, context).unwrap();
        assert_eq!(host.commands, [(0x1021, 0, Some(0x0100_2222))]);
    }
    #[test]
    fn set_does_not_change_the_slsd_integer_declaration_flag() {
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&12u32.to_le_bytes());
        slsd[8..16].copy_from_slice(&3.0f64.to_le_bytes());
        slsd[0x10] = 1;
        let def = LocalDef::from_slsd_scvr(&slsd, b"iValue\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[def]).unwrap();
        locals.set(12, b'f', 4.75).unwrap();
        assert!(locals.get(12).unwrap().is_integer);
        assert_eq!(locals.get(12).unwrap().value, 4.75);
        locals.set(12, b's', 9.9).unwrap();
        assert!(locals.get(12).unwrap().is_integer);
        assert_eq!(locals.get(12).unwrap().value, 9.0);
    }

    #[test]
    fn integer_set_conversion_matches_cvttsd2si_indefinite_edges() {
        assert_eq!(cvttsd2si_i32(2_147_483_647.9), i32::MAX);
        assert_eq!(cvttsd2si_i32(-2_147_483_648.9), i32::MIN);
        assert_eq!(cvttsd2si_i32(2_147_483_648.0), i32::MIN);
        assert_eq!(cvttsd2si_i32(-2_147_483_649.0), i32::MIN);
        assert_eq!(cvttsd2si_i32(f64::NAN), i32::MIN);
        assert_eq!(cvttsd2si_i32(f64::INFINITY), i32::MIN);
        assert_eq!(cvttsd2si_i32(f64::NEG_INFINITY), i32::MIN);
        assert_eq!(normalize_set_value(b'l', 2_147_483_648.0), f64::from(i32::MIN));
        assert_eq!(normalize_set_value(b's', f64::NAN), f64::from(i32::MIN));
        assert_eq!(normalize_set_value(b'f', 4.75), 4.75);
    }

    #[test]
    fn script_locals_set_uses_the_same_integer_conversion() {
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&12u32.to_le_bytes());
        slsd[0x10] = 1;
        let def = LocalDef::from_slsd_scvr(&slsd, b"iValue\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[def]).unwrap();
        locals.set(12, b'l', 2_147_483_648.0).unwrap();
        assert_eq!(locals.get(12).unwrap().value, f64::from(i32::MIN));
        locals.set(12, b's', 5.99).unwrap();
        assert_eq!(locals.get(12).unwrap().value, 5.0);
    }

    fn expression_call(function_id: u16, params: &[u8]) -> Vec<u8> {
        let mut out = vec![b'X'];
        word(&mut out, function_id);
        signed(&mut out, params.len() as i16);
        out.extend_from_slice(params);
        out
    }

    #[test]
    fn integrated_if_dispatches_registered_expression_function() {
        let mut registry = CommandRegistry::new();
        registry.register_host_expression_command(0x100e, "GetStage", true).unwrap();
        registry.register_host_command(0x1021, "yes-branch", false).unwrap();
        registry.register_host_command(0x1022, "no-branch", false).unwrap();
        let mut host = TestHost { expression_result: 1.0, ..TestHost::default() };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut code = Vec::new();
        let function_params = [0xaa, 0xbb];
        let expr = expression_call(0x100e, &function_params);
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, expr.len() as i16);
        condition.extend_from_slice(&expr);
        let refs = [ScriptReference::from_scro(0x0100_1234)];
        word(&mut code, OP_REF_PREFIX);
        signed(&mut code, 1);
        word(&mut code, OP_IF);
        signed(&mut code, condition.len() as i16);
        code.extend_from_slice(&condition);
        line(&mut code, 0x1021, &[]);
        let mut else_payload = Vec::new();
        signed(&mut else_payload, 1);
        line(&mut code, OP_ELSE, &else_payload);
        line(&mut code, 0x1022, &[]);
        line(&mut code, OP_ENDIF, &[]);

        let program = ScriptProgram { form_id: 0x0100_0001, code: &code, references: &refs };
        vm.run(&program, &mut locals, &mut host, &mut registry).unwrap();
        assert_eq!(host.commands, [(0x1021, 0, None)]);
        assert_eq!(host.expression_calls, [0x100e]);
        assert_eq!(host.expression_targets, [Some(0x0100_1234)]);
        assert_eq!(host.expression_param_blocks, [function_params.to_vec()]);
    }

    #[test]
    fn integrated_set_rhs_dispatches_expression_function() {
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&7u32.to_le_bytes());
        slsd[8..16].copy_from_slice(&2.5f64.to_le_bytes());
        let def = LocalDef::from_slsd_scvr(&slsd, b"fValue\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[def]).unwrap();
        let mut registry = CommandRegistry::new();
        registry.register_host_expression_command(0x100e, "GetStage", false).unwrap();
        let mut host = TestHost { expression_result: 37.25, ..TestHost::default() };
        let mut vm = ScriptVm::new();
        let expr = expression_call(0x100e, &[]);
        let mut payload = vec![b'f'];
        signed(&mut payload, 7);
        signed(&mut payload, expr.len() as i16);
        payload.extend_from_slice(&expr);
        let mut code = Vec::new();
        line(&mut code, OP_SET, &payload);
        let program = ScriptProgram { form_id: 1, code: &code, references: &[] };
        vm.run(&program, &mut locals, &mut host, &mut registry).unwrap();
        assert_eq!(locals.get(7).unwrap().value, 37.25);
        assert_eq!(host.expression_calls, [0x100e]);
        assert_eq!(host.expression_targets, [None]);
    }

    #[test]
    fn statement_command_can_read_a_bounded_expression_parameter() {
        let expression = [b'n', 42, 0, 0, 0];
        let mut payload = Vec::new();
        signed(&mut payload, expression.len() as i16);
        payload.extend_from_slice(&expression);
        let mut code = Vec::new();
        line(&mut code, 0x1030, &payload);
        let program = ScriptProgram { form_id: 1, code: &code, references: &[] };
        let mut registry = CommandRegistry::new();
        registry.register_host_command(0x1030, "ReadExpressionParam", false).unwrap();
        let mut host = TestHost::default();
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        vm.run(&program, &mut locals, &mut host, &mut registry).unwrap();
        assert_eq!(host.command_expression_params, [expression.to_vec()]);
    }

    #[test]
    fn unknown_expression_function_is_logged_once_by_registry() {
        let expr = expression_call(0x1777, &[]);
        let mut condition = Vec::new();
        signed(&mut condition, 0);
        signed(&mut condition, expr.len() as i16);
        condition.extend_from_slice(&expr);
        let mut code = Vec::new();
        line(&mut code, OP_IF, &condition);
        let program = ScriptProgram { form_id: 1, code: &code, references: &[] };
        let mut registry = CommandRegistry::new();
        let mut host = TestHost::default();
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        assert!(matches!(vm.run(&program, &mut locals, &mut host, &mut registry), Err(VmError::ExpressionFailed(_))));
        assert!(matches!(vm.run(&program, &mut locals, &mut host, &mut registry), Err(VmError::ExpressionFailed(_))));
        assert_eq!(host.unknown, [0x1777]);
    }


    #[test]
    fn integrated_expression_adapter_reads_globals_and_referenced_script_variables() {
        let refs = [ScriptReference::from_scro(0x0100_4000)];
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&7u32.to_le_bytes());
        let def = LocalDef::from_slsd_scvr(&slsd, b"fValue\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[def]).unwrap();
        let mut registry = CommandRegistry::new();
        let mut host = TestHost::default();
        let mut vm = ScriptVm::new();
        let mut expression = vec![b'G'];
        word(&mut expression, 1);
        expression.push(b' ');
        expression.push(b'r');
        word(&mut expression, 1);
        expression.push(b'f');
        word(&mut expression, 6);
        expression.push(b'+');
        let mut set = vec![b'f'];
        signed(&mut set, 7);
        signed(&mut set, expression.len() as i16);
        set.extend_from_slice(&expression);
        let mut code = Vec::new();
        line(&mut code, OP_SET, &set);
        let program = ScriptProgram { form_id: 1, code: &code, references: &refs };
        vm.run(&program, &mut locals, &mut host, &mut registry).unwrap();
        assert_eq!(locals.get(7).unwrap().value, 13.0);
        assert_eq!(host.global_reads, [0x0100_4000]);
        assert_eq!(host.reference_reads, [(0x0100_4000, 6)]);
    }
}
