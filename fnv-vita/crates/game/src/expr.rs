//! Bounded Fallout: New Vegas CExpression evaluator for the script VM.
//!
//! Semantic reference: nv-rs `engine-typed/src/scripts/expression.rs`, especially
//! `CExpression::Eval` (FalloutNV.exe 1.4.0.525, 0x00593DB0), and its tokenizer
//! `next_token` (0x00593870). The expression supplied here is already postfix
//! (RPN). The 64-entry operator stack in the reference belongs to its separate
//! infix-to-postfix compiler; Eval itself uses a 32-entry operand stack.
//!
//! The original stores an integer/double type bit beside each operand. Integer
//! +, -, *, / and % stay integer when both inputs are integer; mixed arithmetic
//! promotes to double (with the original's special integer conversion for %).
//! Comparisons and logical operators return an integer 0 or 1. This port uses
//! fixed storage and does not allocate while evaluating.
//!
//! FPU caveat: nv-rs also models the original thread's x87 precision-control
//! state. `ExprContext` does not expose that state, so this module defaults to
//! binary64 arithmetic. The rare x87 24-bit/extended-exponent edge behaviour is
//! not silently guessed; callers needing that exact mode must add the FPU-state
//! seam before treating those cases as verified.
use crate::vm::{ExprContext, ExprError, ExprFailureReason, ExprEval, ScriptReference};

pub const MAX_EXPRESSION_BYTES: usize = 0x200;
pub const OPERAND_STACK_CAPACITY: usize = 32;

/// The numeric kind retained on the original CExpression operand stack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExpressionValue {
    Integer(i32),
    Double(f64),
}
impl ExpressionValue {
    #[inline]
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Integer(v) => f64::from(v),
            Self::Double(v) => v,
        }
    }

    #[inline]
    fn is_truthy(self) -> bool {
        match self {
            Self::Integer(v) => v != 0,
            // Like the original `!= 0.0`, NaN is truthy.
            Self::Double(v) => v != 0.0,
        }
    }

    #[inline]
    fn is_integer(self) -> bool {
        matches!(self, Self::Integer(_))
    }
}

/// World/VM services used by CExpression operands.
///
/// `params` is the exact byte block after the function's 16-bit opcode and
/// 16-bit parameter-byte count. It includes the encoded parameter count when
/// that byte is present; the engine's command parser owns its interpretation.
///
/// `is_known_function` and `log_unknown_function_once` let the later VM
/// adapter connect this evaluator to CommandRegistry without changing
/// `vm::ExprEval`. They are required so an adapter cannot accidentally execute
/// an unregistered opcode or omit the once-only diagnostic path.
pub trait ExprFunctions {
    fn global_value(&mut self, form_id: u32) -> Result<f64, ExprError>;

    fn referenced_variable(
        &mut self,
        reference: ScriptReference,
        variable_id: u16,
    ) -> Result<f64, ExprError>;

    fn call(
        &mut self,
        func_id: u16,
        params: &[u8],
        target: Option<ScriptReference>,
        ctx: &ExprContext<'_>,
    ) -> Result<f64, ExprError>;

    /// Return false for an opcode absent from the expression-command registry.
    fn is_known_function(&self, func_id: u16) -> bool;

    /// The adapter must deduplicate diagnostics by opcode (once per VM/session).
    fn log_unknown_function_once(&mut self, func_id: u16);

    /// `PutNumericIDInDouble`: the FormID occupies the low 32 bits of the
    /// double's representation; it is not an integer-to-double conversion.
    fn form_id_as_numeric(&mut self, form_id: u32) -> Result<f64, ExprError> {
        Ok(f64::from_bits(u64::from(form_id)))
    }
}

/// Selectable floating arithmetic. The default matches the binary64 path in
/// the source translation. `Float24` emulates its ordinary 24-bit rounding
/// cases; the source's exceptional x87 extended-exponent cases fail closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithmeticPrecision {
    Binary64,
    Float24,
}

pub struct Evaluator<'f, F: ExprFunctions + ?Sized> {
    pub functions: &'f mut F,
    precision: ArithmeticPrecision,
}
impl<'f, F: ExprFunctions + ?Sized> Evaluator<'f, F> {
    pub fn new(functions: &'f mut F) -> Self {
        Self {
            functions,
            precision: ArithmeticPrecision::Binary64,
        }
    }

    pub fn with_precision(
        functions: &'f mut F,
        precision: ArithmeticPrecision,
    ) -> Self {
        Self {
            functions,
            precision,
        }
    }

    pub fn precision(&self) -> ArithmeticPrecision {
        self.precision
    }

    fn call_function(
        &mut self,
        function_id: u16,
        params: &[u8],
        target: Option<ScriptReference>,
        context: &ExprContext<'_>,
    ) -> Result<ExpressionValue, ExprError> {
        if !self.functions.is_known_function(function_id) {
            self.functions.log_unknown_function_once(function_id);
            return Err(ExprError::EvaluationFailed(ExprFailureReason::UnknownFunction {
                opcode: function_id,
            }));
        }
        self.functions
            .call(function_id, params, target, context)
            .map(ExpressionValue::Double)
    }

    fn read_function_call<'a>(
        &mut self,
        bytes: &'a [u8],
        cursor: &mut usize,
        target: Option<ScriptReference>,
        context: &ExprContext<'_>,
    ) -> Result<ExpressionValue, ExprError> {
        let function_id = read_u16(bytes, *cursor)?;
        *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
        // The second word is the signed parameter-byte count. In the source
        // tokenizer, the whole X token is exactly 5 + this count bytes.
        let param_len = read_i16(bytes, *cursor)?;
        *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
        if param_len < 0 {
            return Err(ExprError::Malformed);
        }
        let end = (*cursor)
            .checked_add(param_len as usize)
            .ok_or(ExprError::Malformed)?;
        let params = bytes.get(*cursor..end).ok_or(ExprError::Malformed)?;
        *cursor = end;
        self.call_function(function_id, params, target, context)
    }

    fn read_operand(
        &mut self,
        bytes: &[u8],
        cursor: &mut usize,
        context: &ExprContext<'_>,
    ) -> Result<ExpressionValue, ExprError> {
        let marker = *bytes.get(*cursor).ok_or(ExprError::Malformed)?;
        *cursor = (*cursor).checked_add(1).ok_or(ExprError::Malformed)?;
    
        match marker {
            b'n' => {
                let value = read_i32(bytes, *cursor)?;
                *cursor = (*cursor).checked_add(4).ok_or(ExprError::Malformed)?;
                Ok(ExpressionValue::Integer(value))
            }
            b'z' => {
                let value = read_f64(bytes, *cursor)?;
                *cursor = (*cursor).checked_add(8).ok_or(ExprError::Malformed)?;
                Ok(ExpressionValue::Double(value))
            }
            b'f' | b'l' | b's' => {
                let id = read_u16(bytes, *cursor)?;
                *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
                let local = context
                    .locals
                    .get(u32::from(id))
                    .ok_or(ExprError::EvaluationFailed(ExprFailureReason::LocalVariableNotFound {
                        marker,
                        variable_id: id,
                    }))?;
                if marker == b'f' {
                    Ok(ExpressionValue::Double(local.value))
                } else {
                    Ok(ExpressionValue::Integer(float_to_i32_trunc(local.value, marker)?))
                }
            }
            b'G' | b'Z' => {
                let index = read_u16(bytes, *cursor)?;
                *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
                let reference = reference_at(context, index, marker)?;
                let form_id = reference.form_id.ok_or(ExprError::EvaluationFailed(
                    ExprFailureReason::ReferenceHasNoForm { marker, index },
                ))?;
                if marker == b'G' {
                    self.functions
                        .global_value(form_id)
                        .map(ExpressionValue::Double)
                        .map_err(|_| ExprError::EvaluationFailed(ExprFailureReason::GlobalReadFailed {
                            reference_index: index,
                        }))
                } else {
                    self.functions
                        .form_id_as_numeric(form_id)
                        .map(ExpressionValue::Double)
                        .map_err(|_| ExprError::EvaluationFailed(
                            ExprFailureReason::FormIdNumericConversionFailed {
                                reference_index: index,
                            },
                        ))
                }
            }
            b'r' => {
                let index = read_u16(bytes, *cursor)?;
                *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
                let reference = reference_at(context, index, marker)?;
                if reference.form_id.is_none() {
                    return Err(ExprError::EvaluationFailed(ExprFailureReason::ReferenceHasNoForm {
                        marker,
                        index,
                    }));
                }
                let submarker = *bytes.get(*cursor).ok_or(ExprError::Malformed)?;
                *cursor = (*cursor).checked_add(1).ok_or(ExprError::Malformed)?;
    
                match submarker {
                    b'X' => {
                        let opcode = read_u16(bytes, *cursor)?;
                        if opcode < 0x1000 {
                            return Err(ExprError::Malformed);
                        }
                        self.read_function_call(bytes, cursor, Some(reference), context)
                    }
                    b'f' | b'l' | b's' => {
                        let variable_id = read_u16(bytes, *cursor)?;
                        *cursor = (*cursor).checked_add(2).ok_or(ExprError::Malformed)?;
                        let value = self
                            .functions
                            .referenced_variable(reference, variable_id)
                            .map_err(|_| ExprError::EvaluationFailed(
                                ExprFailureReason::ReferencedVariableReadFailed {
                                    reference_index: index,
                                    variable_id,
                                },
                            ))?;
                        if submarker == b'f' {
                            Ok(ExpressionValue::Double(value))
                        } else {
                            Ok(ExpressionValue::Integer(float_to_i32_trunc(value, submarker)?))
                        }
                    }
                    _ => Err(ExprError::Malformed),
                }
            }
            b'X' => {
                let opcode = read_u16(bytes, *cursor)?;
                if opcode < 0x1000 {
                    return Err(ExprError::Malformed);
                }
                let target = context.line_reference
                    .map(|reference| resolve_reference(context, reference, b'X', 0)).transpose()?;
                self.read_function_call(bytes, cursor, target, context)
            }
            _ => Err(ExprError::Unsupported),
        }
    }

    fn apply_operator(
        &self,
        operator: Operator,
        left: Option<ExpressionValue>,
        right: ExpressionValue,
    ) -> Result<ExpressionValue, ExprError> {
        if operator == Operator::Negate {
            return match right {
                ExpressionValue::Integer(v) => {
                    Ok(ExpressionValue::Integer(v.wrapping_neg()))
                }
                ExpressionValue::Double(v) => Ok(ExpressionValue::Double(-v)),
            };
        }

        let left = left.ok_or(ExprError::Malformed)?;
        let both_integer = left.is_integer() && right.is_integer();

        match operator {
            Operator::And => Ok(ExpressionValue::Integer(if left.is_truthy() && right.is_truthy() {
                1
            } else {
                0
            })),
            Operator::Or => Ok(ExpressionValue::Integer(if left.is_truthy() || right.is_truthy() {
                1
            } else {
                0
            })),
            Operator::LessEqual
            | Operator::Less
            | Operator::GreaterEqual
            | Operator::Greater
            | Operator::Equal
            | Operator::NotEqual => {
                let result = if both_integer {
                    let (l, r) = (as_i32(left)?, as_i32(right)?);
                    match operator {
                        Operator::LessEqual => l <= r,
                        Operator::Less => l < r,
                        Operator::GreaterEqual => l >= r,
                        Operator::Greater => l > r,
                        Operator::Equal => l == r,
                        Operator::NotEqual => l != r,
                        _ => return Err(ExprError::Unsupported),
                    }
                } else {
                    let (l, r) = (left.as_f64(), right.as_f64());
                    match operator {
                        Operator::LessEqual => l <= r,
                        Operator::Less => l < r,
                        Operator::GreaterEqual => l >= r,
                        Operator::Greater => l > r,
                        Operator::Equal => l == r,
                        Operator::NotEqual => l != r,
                        _ => return Err(ExprError::Unsupported),
                    }
                };
                Ok(ExpressionValue::Integer(if result { 1 } else { 0 }))
            }
            Operator::Subtract | Operator::Add | Operator::Multiply => {
                if both_integer {
                    let (l, r) = (as_i32(left)?, as_i32(right)?);
                    let result = match operator {
                        Operator::Subtract => l.wrapping_sub(r),
                        Operator::Add => l.wrapping_add(r),
                        Operator::Multiply => l.wrapping_mul(r),
                        _ => return Err(ExprError::Unsupported),
                    };
                    return Ok(ExpressionValue::Integer(result));
                }
                let (l, r) = (left.as_f64(), right.as_f64());
                let result = match operator {
                    Operator::Subtract => l - r,
                    Operator::Add => l + r,
                    Operator::Multiply => l * r,
                    _ => return Err(ExprError::Unsupported),
                };
                Ok(ExpressionValue::Double(self.round_arithmetic(result)?))
            }
            Operator::Divide | Operator::Modulo => {
                // The original checks the typed right operand's truth value
                // before either integer IDIV or floating division.
                if !right.is_truthy() {
                    return Err(ExprError::EvaluationFailed(ExprFailureReason::DivisionByZero));
                }
                if operator == Operator::Divide {
                    if both_integer {
                        let (l, r) = (as_i32(left)?, as_i32(right)?);
                        return integer_division(l, r).map(|(q, _)| {
                            ExpressionValue::Integer(q)
                        });
                    }
                    let result = left.as_f64() / right.as_f64();
                    return Ok(ExpressionValue::Double(self.round_arithmetic(result)?));
                }

                // The reference returns an integer result only for int/int.
                // For mixed or double inputs it applies the CRT's floating-to-
                // integer conversion to each double and stores the remainder
                // as a double-typed operand.
                if both_integer {
                    let (l, r) = (as_i32(left)?, as_i32(right)?);
                    return integer_division(l, r).map(|(_, rem)| {
                        ExpressionValue::Integer(rem)
                    });
                }
                let dividend = match left {
                    ExpressionValue::Integer(v) => v,
                    ExpressionValue::Double(v) => float_to_i32_truncate(v)?,
                };
                let divisor = match right {
                    ExpressionValue::Integer(v) => v,
                    ExpressionValue::Double(v) => float_to_i32_truncate(v)?,
                };
                integer_division(dividend, divisor)
                    .map(|(_, rem)| ExpressionValue::Double(f64::from(rem)))
            }
            Operator::Negate => unreachable!(),
        }
    }

    fn round_arithmetic(&self, value: f64) -> Result<f64, ExprError> {
        match self.precision {
            ArithmeticPrecision::Binary64 => Ok(value),
            ArithmeticPrecision::Float24 => round_to_float24(value),
        }
    }

    fn evaluate_inner(
        &mut self,
        expression: &[u8],
        context: &ExprContext<'_>,
    ) -> Result<ExpressionValue, ExprError> {
        if expression.is_empty() || expression.len() > MAX_EXPRESSION_BYTES {
            return Err(ExprError::Malformed);
        }

        let mut stack = [None; OPERAND_STACK_CAPACITY];
        let mut stack_len = 0usize;
        let mut cursor = 0usize;

        while cursor < expression.len() {
            skip_separators(expression, &mut cursor);
            if cursor >= expression.len() {
                break;
            }
            // next_token treats NUL as the end of the stream, not as ordinary
            // whitespace. Permit only terminal NUL padding in this bounded
            // slice; embedded bytes after it are malformed.
            if expression[cursor] == 0 {
                if expression[cursor..].iter().any(|byte| *byte != 0) {
                    return Err(ExprError::Malformed);
                }
                break;
            }

            if let Some((operator, width)) = operator_at(expression, cursor)? {
                cursor = cursor.checked_add(width).ok_or(ExprError::Malformed)?;
                if operator == Operator::Negate {
                    let right = pop(&mut stack, &mut stack_len)?;
                    let value = self.apply_operator(operator, None, right)?;
                    push(&mut stack, &mut stack_len, value)?;
                } else {
                    let right = pop(&mut stack, &mut stack_len)?;
                    let left = pop(&mut stack, &mut stack_len)?;
                    let value = self.apply_operator(operator, Some(left), right)?;
                    push(&mut stack, &mut stack_len, value)?;
                }
                continue;
            }

            let first = expression[cursor];
            let value = match first {
                // c-097: like the exe's next_token, X is a call only when the following u16 is a script function (>= 0x1000)
                b'X' if expression.get(cursor + 1..cursor + 3).map_or(false, |w| u16::from_le_bytes([w[0], w[1]]) >= 0x1000) => {
                    self.read_operand(expression, &mut cursor, context)?
                }
                b'n' | b'z' | b'f' | b'l' | b's' | b'G' | b'Z' | b'r' => {
                    self.read_operand(expression, &mut cursor, context)?
                }
                _ => {
                    let token_start = cursor;
                    while cursor < expression.len() {
                        let byte = expression[cursor];
                        if byte < 0x21 || operator_at(expression, cursor)?.is_some() {
                            break;
                        }
                        cursor += 1;
                    }
                    if cursor == token_start {
                        return Err(ExprError::Malformed);
                    }
                    parse_numeric_token(&expression[token_start..cursor])?
                }
            };
            push(&mut stack, &mut stack_len, value)?;
        }

        if stack_len != 1 {
            return Err(ExprError::Malformed);
        }
        stack[0].ok_or(ExprError::Malformed)
    }
}

/// Read exactly one engine operand, returning its typed value and byte count.
/// This shares CExpression's marker decoding and function-call semantics.
pub fn read_single_operand<F: ExprFunctions + ?Sized>(
    bytes: &[u8],
    context: &ExprContext<'_>,
    functions: &mut F,
) -> Result<(ExpressionValue, usize), ExprError> {
    let mut evaluator = Evaluator::new(functions);
    let mut cursor = 0usize;
    let value = evaluator.read_operand(bytes, &mut cursor, context)?;
    Ok((value, cursor))
}

impl<F: ExprFunctions + ?Sized> ExprEval for Evaluator<'_, F> {
    fn evaluate(
        &mut self,
        expression: &[u8],
        context: &ExprContext<'_>,
    ) -> Result<f64, ExprError> {
        self.evaluate_inner(expression, context)
            .map(ExpressionValue::as_f64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    And,
    Or,
    LessEqual,
    Less,
    GreaterEqual,
    Greater,
    Equal,
    NotEqual,
    Subtract,
    Add,
    Multiply,
    Divide,
    Modulo,
    Negate,
}

/// Return an operator at `at`, if the next bytes are one of the GECK
/// CExpression operator spellings. Parentheses are intentionally excluded:
/// ToPostfix removes them before Eval receives the stream.
fn operator_at(bytes: &[u8], at: usize) -> Result<Option<(Operator, usize)>, ExprError> {
    let Some(&first) = bytes.get(at) else {
        return Ok(None);
    };
    let second = bytes.get(at + 1).copied();
    let result = match (first, second) {
        (b'&', Some(b'&')) => Some((Operator::And, 2)),
        (b'|', Some(b'|')) => Some((Operator::Or, 2)),
        (b'<', Some(b'=')) => Some((Operator::LessEqual, 2)),
        (b'>', Some(b'=')) => Some((Operator::GreaterEqual, 2)),
        (b'=', Some(b'=')) => Some((Operator::Equal, 2)),
        (b'!', Some(b'=')) => Some((Operator::NotEqual, 2)),
        (b'<', _) => Some((Operator::Less, 1)),
        (b'>', _) => Some((Operator::Greater, 1)),
        (b'-', _) => Some((Operator::Subtract, 1)),
        (b'+', _) => Some((Operator::Add, 1)),
        (b'*', _) => Some((Operator::Multiply, 1)),
        (b'/', _) => Some((Operator::Divide, 1)),
        (b'%', _) => Some((Operator::Modulo, 1)),
        (b'~', _) => Some((Operator::Negate, 1)),
        (b'&', _) | (b'|', _) | (b'=', _) | (b'!', _) => {
            return Err(ExprError::Unsupported);
        }
        _ => None,
    };
    Ok(result)
}

fn parse_numeric_token(token: &[u8]) -> Result<ExpressionValue, ExprError> {
    let text = core::str::from_utf8(token).map_err(|_| ExprError::Unsupported)?;
    if is_signed_decimal_integer(text) {
        return text
            .parse::<i32>()
            .map(ExpressionValue::Integer)
            .map_err(|_| ExprError::EvaluationFailed(ExprFailureReason::IntegerLiteralOutOfRange));
    }
    text.parse::<f64>()
        .map(ExpressionValue::Double)
        .map_err(|_| ExprError::Unsupported)
}

fn is_signed_decimal_integer(text: &str) -> bool {
    let digits = text
        .strip_prefix('+')
        .or_else(|| text.strip_prefix('-'))
        .unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn skip_separators(bytes: &[u8], cursor: &mut usize) {
    while *cursor < bytes.len() && bytes[*cursor] != 0 && bytes[*cursor] < 0x21 {
        *cursor += 1;
    }
}

fn push(
    stack: &mut [Option<ExpressionValue>; OPERAND_STACK_CAPACITY],
    len: &mut usize,
    value: ExpressionValue,
) -> Result<(), ExprError> {
    if *len >= OPERAND_STACK_CAPACITY {
        return Err(ExprError::Malformed);
    }
    stack[*len] = Some(value);
    *len += 1;
    Ok(())
}

fn pop(
    stack: &mut [Option<ExpressionValue>; OPERAND_STACK_CAPACITY],
    len: &mut usize,
) -> Result<ExpressionValue, ExprError> {
    if *len == 0 {
        return Err(ExprError::Malformed);
    }
    *len -= 1;
    stack[*len].take().ok_or(ExprError::Malformed)
}

fn as_i32(value: ExpressionValue) -> Result<i32, ExprError> {
    match value {
        ExpressionValue::Integer(v) => Ok(v),
        ExpressionValue::Double(_) => Err(ExprError::Malformed),
    }
}

fn integer_division(dividend: i32, divisor: i32) -> Result<(i32, i32), ExprError> {
    match (dividend.checked_div(divisor), dividend.checked_rem(divisor)) {
        (Some(quotient), Some(remainder)) => Ok((quotient, remainder)),
        // The original raises a processor divide exception for zero and
        // INT_MIN / -1. This port converts that fatal condition to a closed
        // evaluator error rather than panicking/crashing the Vita process.
        _ => Err(ExprError::EvaluationFailed(ExprFailureReason::IntegerDivisionFault)),
    }
}
fn float_to_i32_trunc(value: f64, marker: u8) -> Result<i32, ExprError> {
    if !value.is_finite() || value < i32::MIN as f64 || value >= (i32::MAX as f64) + 1.0 {
        return Err(ExprError::EvaluationFailed(ExprFailureReason::FloatToIntegerFailed { marker }));
    }
    Ok(value.trunc() as i32)
}

/// CRT `_ftol2_sse` under the usual round-to-nearest-even control mode. The
/// source reads the active x87 rounding mode; vm::ExprContext carries no such
/// setting, so the uncommon non-default modes are not claimed here.
/// c-080: the exe converts with the MSVC CRT `_ftol2_sse` (nv-rs `to_int`: 0x00EC62C0) — truncation toward
/// zero to a 64-bit long, then the low 32 bits (`signed(low_word(long))`). GPT's first version rounded to
/// nearest-even (7.5 % 2 gave 0 instead of 1). Out of the i64 range the SSE conversion yields
/// 0x8000_0000_0000_0000, whose low word is 0; NaN/inf fail closed here.
fn float_to_i32_truncate(value: f64) -> Result<i32, ExprError> {
    if !value.is_finite() { return Err(ExprError::EvaluationFailed(ExprFailureReason::FloatToIntegerFailed { marker: b'%' })); }
    let long: i64 = if value.abs() < 9.223_372_036_854_775e18 { value.trunc() as i64 } else { i64::MIN };
    Ok(long as i32)
}

fn round_to_float24(value: f64) -> Result<f64, ExprError> {
    if !value.is_finite() {
        return Ok(value);
    }
    // These are the branches for which nv-rs takes an exact x87 step rather
    // than the ordinary binary64-then-24-bit rounding shortcut. Zero is in
    // this range too; without the original extended-precision operands we do
    // not assume whether a tiny operation underflowed before this point.
    if value.abs() < f64::from_bits(0x0170_0000_0000_0000)
        || value.to_bits() & 0x1fff_ffff == 0x1000_0000
    {
        return Err(ExprError::Unsupported);
    }
    let bits = value.to_bits();
    let exponent = (bits >> 52) & 0x7ff;
    if exponent == 0 || exponent == 0x7ff {
        return Ok(value);
    }
    const DROPPED: u64 = (1 << 29) - 1;
    const HALF: u64 = 1 << 28;
    let rest = bits & DROPPED;
    let kept = bits >> 29;
    let round_up = rest > HALF || (rest == HALF && kept & 1 != 0);
    let increment = if round_up { 1u64 } else { 0u64 };
    Ok(f64::from_bits((kept + increment) << 29))
}

fn reference_at(
    context: &ExprContext<'_>,
    index: u16,
    marker: u8,
) -> Result<ScriptReference, ExprError> {
    // Script::GetReferencedObject is 1-based.
    if index == 0 {
        return Err(ExprError::EvaluationFailed(ExprFailureReason::ReferenceIndexInvalid {
            marker,
            index,
        }));
    }
    let reference = context
        .references
        .get(usize::from(index) - 1)
        .copied()
        .ok_or(ExprError::EvaluationFailed(ExprFailureReason::ReferenceIndexInvalid {
            marker,
            index,
        }))?;
    resolve_reference(context, reference, marker, index)
}
// c-190 (53-B2): a SCRV reference (reference held in a local variable) resolves to the form id stored in that local
fn resolve_reference(
    context: &ExprContext<'_>,
    reference: ScriptReference,
    marker: u8,
    index: u16,
) -> Result<ScriptReference, ExprError> {
    if let Some(form_id) = reference.form_id {
        return Ok(ScriptReference::from_scro(form_id));
    }
    let variable_id = reference.variable_id.ok_or(ExprError::EvaluationFailed(
        ExprFailureReason::ReferenceHasNoForm { marker, index },
    ))?;
    let local = context.locals.get(variable_id).ok_or(ExprError::EvaluationFailed(
        ExprFailureReason::ReferenceVariableNotFound {
            marker,
            reference_index: index,
            variable_id,
        },
    ))?;
    Ok(ScriptReference::from_scro(local.value.to_bits() as u32))
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, ExprError> {
    let end = at.checked_add(2).ok_or(ExprError::Malformed)?;
    let b = bytes.get(at..end).ok_or(ExprError::Malformed)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn read_i16(bytes: &[u8], at: usize) -> Result<i16, ExprError> {
    read_u16(bytes, at).map(|value| value as i16)
}

fn read_i32(bytes: &[u8], at: usize) -> Result<i32, ExprError> {
    let end = at.checked_add(4).ok_or(ExprError::Malformed)?;
    let b = bytes.get(at..end).ok_or(ExprError::Malformed)?;
    Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_f64(bytes: &[u8], at: usize) -> Result<f64, ExprError> {
    let end = at.checked_add(8).ok_or(ExprError::Malformed)?;
    let b = bytes.get(at..end).ok_or(ExprError::Malformed)?;
    Ok(f64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::{LocalDef, ScriptLocals, ScriptReference};

    #[derive(Default)]
    struct FakeFunctions {
        global: Option<(u32, f64)>,
        reference_variable: Option<(u32, u16, f64)>,
        function_result: Option<(u16, Option<u32>, Vec<u8>, f64)>,
        unknown: Vec<u16>,
    }

    impl ExprFunctions for FakeFunctions {
        fn global_value(&mut self, form_id: u32) -> Result<f64, ExprError> {
            self.global
                .filter(|(id, _)| *id == form_id)
                .map(|(_, value)| value)
                .ok_or(ExprError::EvaluationFailed(ExprFailureReason::Unspecified))
        }

        fn referenced_variable(
            &mut self,
            reference: ScriptReference,
            variable_id: u16,
        ) -> Result<f64, ExprError> {
            self.reference_variable
                .filter(|(form_id, id, _)| {
                    Some(*form_id) == reference.form_id && *id == variable_id
                })
                .map(|(_, _, value)| value)
                .ok_or(ExprError::EvaluationFailed(ExprFailureReason::Unspecified))
        }

        fn call(
            &mut self,
            func_id: u16,
            params: &[u8],
            target: Option<ScriptReference>,
            _ctx: &ExprContext<'_>,
        ) -> Result<f64, ExprError> {
            match self.function_result.as_ref() {
                Some((id, target_id, p, value))
                    if *id == func_id
                        && *target_id == target.and_then(|r| r.form_id)
                        && p.as_slice() == params => Ok(*value),
                _ => Err(ExprError::EvaluationFailed(ExprFailureReason::Unspecified)),
            }
        }

        fn is_known_function(&self, func_id: u16) -> bool {
            self.function_result
                .as_ref()
                .map(|(id, _, _, _)| *id == func_id)
                .unwrap_or(false)
        }

        fn log_unknown_function_once(&mut self, func_id: u16) {
            if !self.unknown.contains(&func_id) {
                self.unknown.push(func_id);
            }
        }
    }

    fn make_context<'a>(
        locals: &'a ScriptLocals,
        references: &'a [ScriptReference],
    ) -> ExprContext<'a> {
        ExprContext {
            script_form_id: 0x0100_0001,
            line_reference: None,
            references,
            locals,
        }
    }

    fn i16_bytes(value: i16, out: &mut Vec<u8>) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn u16_bytes(value: u16, out: &mut Vec<u8>) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn int(value: i32, out: &mut Vec<u8>) {
        out.push(b'n');
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn float(value: f64, out: &mut Vec<u8>) {
        out.push(b'z');
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn op(value: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(value);
        out.push(b' ');
    }

    fn evaluator_value(
        bytes: &[u8],
        functions: &mut FakeFunctions,
        context: &ExprContext<'_>,
    ) -> Result<f64, ExprError> {
        let mut evaluator = Evaluator::new(functions);
        evaluator.evaluate(bytes, context)
    }

    #[test]
    fn reads_integer_and_double_immediates_and_ascii_numeric_tokens() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        let mut encoded = Vec::new();
        int(-17, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(-17.0));

        let mut encoded = Vec::new();
        float(2.75, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(2.75));

        assert_eq!(evaluator_value(b"42", &mut functions, &ctx), Ok(42.0));
        assert_eq!(evaluator_value(b"3.125", &mut functions, &ctx), Ok(3.125));
    }

    #[test]
    fn reads_typed_local_variables() {
        let mut int_def = [0u8; 0x18];
        int_def[0..4].copy_from_slice(&7u32.to_le_bytes());
        int_def[8..16].copy_from_slice(&(-3.0f64).to_le_bytes());
        int_def[0x10] = 1;
        let mut float_def = [0u8; 0x18];
        float_def[0..4].copy_from_slice(&9u32.to_le_bytes());
        float_def[8..16].copy_from_slice(&(4.25f64).to_le_bytes());
        let locals = ScriptLocals::from_definitions(&[
            LocalDef::from_slsd_scvr(&int_def, b"i\0").unwrap(),
            LocalDef::from_slsd_scvr(&float_def, b"f\0").unwrap(),
        ])
        .unwrap();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        let mut encoded = vec![b's'];
        u16_bytes(7, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(-3.0));
        let mut encoded = vec![b'f'];
        u16_bytes(9, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(4.25));
        let mut encoded = vec![b'l'];
        u16_bytes(7, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(-3.0));
    }

    #[test]
    fn reads_global_form_id_and_reference_variable() {
        let locals = ScriptLocals::new();
        let refs = [ScriptReference::from_scro(0x0100_1234)];
        let ctx = make_context(&locals, &refs);
        let mut functions = FakeFunctions {
            global: Some((0x0100_1234, 17.5)),
            reference_variable: Some((0x0100_1234, 6, 8.0)),
            ..FakeFunctions::default()
        };

        let mut encoded = vec![b'G'];
        u16_bytes(1, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(17.5));

        let mut encoded = vec![b'Z'];
        u16_bytes(1, &mut encoded);
        assert_eq!(
            evaluator_value(&encoded, &mut functions, &ctx),
            Ok(f64::from_bits(0x0100_1234))
        );

        let mut encoded = vec![b'r'];
        u16_bytes(1, &mut encoded);
        encoded.push(b'f');
        u16_bytes(6, &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(8.0));
    }

    #[test]
    fn standalone_and_referenced_function_calls_use_bounded_parameter_blocks() {
        let locals = ScriptLocals::new();
        let refs = [ScriptReference::from_scro(0x0100_1234)];
        let ctx = ExprContext {
            line_reference: Some(refs[0]),
            ..make_context(&locals, &refs)
        };
        let mut functions = FakeFunctions {
            function_result: Some((0x100e, Some(0x0100_1234), vec![1, 0, 0xaa], 6.5)),
            ..FakeFunctions::default()
        };

        // X + function ID + byte count + parameter bytes.
        let mut encoded = vec![b'X'];
        u16_bytes(0x100e, &mut encoded);
        i16_bytes(3, &mut encoded);
        encoded.extend_from_slice(&[1, 0, 0xaa]);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(6.5));

        // r + 1-based SCRO index + X + the same call block.
        let mut encoded = vec![b'r'];
        u16_bytes(1, &mut encoded);
        encoded.push(b'X');
        u16_bytes(0x100e, &mut encoded);
        i16_bytes(3, &mut encoded);
        encoded.extend_from_slice(&[1, 0, 0xaa]);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(6.5));
    }

    #[test]
    fn all_binary_operator_spellings_and_unary_negation_are_evaluated() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        let cases: &[(&[u8], f64)] = &[
            (b"+", 10.0),
            (b"-", 4.0),
            (b"*", 21.0),
            (b"/", 2.0),
            (b"%", 1.0),
            (b"<=", 0.0),
            (b"<", 0.0),
            (b">=", 1.0),
            (b">", 1.0),
            (b"==", 0.0),
            (b"!=", 1.0),
            (b"&&", 1.0),
            (b"||", 1.0),
        ];
        for (operator, expected) in cases {
            let mut encoded = Vec::new();
            int(7, &mut encoded);
            op(b" ", &mut encoded);
            int(3, &mut encoded);
            op(operator, &mut encoded);
            assert_eq!(
                evaluator_value(&encoded, &mut functions, &ctx),
                Ok(*expected),
                "operator {:?}",
                core::str::from_utf8(operator).unwrap()
            );
        }

        let mut encoded = Vec::new();
        int(7, &mut encoded);
        op(b"~", &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(-7.0));
    }

    #[test]
    fn compiled_postfix_order_preserves_precedence_and_parentheses() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        // 1 + (2 * 3) -> `1 2 3 * +`.
        let mut encoded = Vec::new();
        int(1, &mut encoded);
        op(b" ", &mut encoded);
        int(2, &mut encoded);
        op(b" ", &mut encoded);
        int(3, &mut encoded);
        op(b"*", &mut encoded);
        op(b"+", &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(7.0));

        // (1 + 2) * 3 -> `1 2 + 3 *`.
        let mut encoded = Vec::new();
        int(1, &mut encoded);
        op(b" ", &mut encoded);
        int(2, &mut encoded);
        op(b"+", &mut encoded);
        op(b" ", &mut encoded);
        int(3, &mut encoded);
        op(b"*", &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(9.0));
    }

    #[test]
    fn mixed_integer_double_arithmetic_promotes_and_modulo_returns_double() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        let mut encoded = Vec::new();
        int(3, &mut encoded);
        op(b" ", &mut encoded);
        float(2.5, &mut encoded);
        op(b"+", &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(5.5));

        let mut encoded = Vec::new();
        float(7.5, &mut encoded);
        op(b" ", &mut encoded);
        int(2, &mut encoded);
        op(b"%", &mut encoded);
        assert_eq!(evaluator_value(&encoded, &mut functions, &ctx), Ok(1.0));
    }

    #[test]
    fn unknown_function_is_logged_once_and_fails_closed() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();
        let mut evaluator = Evaluator::new(&mut functions);
        let mut encoded = vec![b'X'];
        u16_bytes(0x1777, &mut encoded);
        i16_bytes(0, &mut encoded);
        let expected = Err(ExprError::EvaluationFailed(ExprFailureReason::UnknownFunction {
            opcode: 0x1777,
        }));
        assert_eq!(evaluator.evaluate(&encoded, &ctx), expected);
        assert_eq!(evaluator.evaluate(&encoded, &ctx), expected);
        drop(evaluator);
        assert_eq!(functions.unknown, [0x1777]);
    }
    #[test]
    fn operand_failure_reasons_retain_marker_and_reference_identity() {
        let locals = ScriptLocals::new();
        let no_references = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();
        let mut evaluator = Evaluator::new(&mut functions);

        let missing_local = [b'f', 0x34, 0x12];
        assert_eq!(
            evaluator.evaluate(&missing_local, &no_references),
            Err(ExprError::EvaluationFailed(ExprFailureReason::LocalVariableNotFound {
                marker: b'f',
                variable_id: 0x1234,
            }))
        );
        let bad_reference = [b'G', 0, 0];
        assert_eq!(
            evaluator.evaluate(&bad_reference, &no_references),
            Err(ExprError::EvaluationFailed(ExprFailureReason::ReferenceIndexInvalid {
                marker: b'G',
                index: 0,
            }))
        );
        let references = [ScriptReference::from_scrv(0x1234)];
        let unresolved_scrv = make_context(&locals, &references);
        let missing_scrv_local = [b'G', 1, 0];
        assert_eq!(
            evaluator.evaluate(&missing_scrv_local, &unresolved_scrv),
            Err(ExprError::EvaluationFailed(ExprFailureReason::ReferenceVariableNotFound {
                marker: b'G',
                reference_index: 1,
                variable_id: 0x1234,
            }))
        );
    }
    #[test]
    fn malformed_truncated_and_stack_overflow_inputs_fail_closed() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();
        let cases: &[&[u8]] = &[
            b"",
            b"n\x01\x02",
            b"z\x00\x00",
            b"f\x01",
            b"G\x01",
            b"r\x01\x00",
            b"X\x0e",
            b"1 +",
            b"&",
            b"1 2",
            b"+",
        ];
        for bytes in cases {
            assert!(
                evaluator_value(bytes, &mut functions, &ctx).is_err(),
                "accepted malformed stream: {:?}",
                bytes
            );
        }

        let mut too_many = Vec::new();
        for n in 0..=OPERAND_STACK_CAPACITY {
            int(n as i32, &mut too_many);
            too_many.push(b' ');
        }
        assert_eq!(
            evaluator_value(&too_many, &mut functions, &ctx),
            Err(ExprError::Malformed)
        );

        assert_eq!(
            evaluator_value(&[b'1'; MAX_EXPRESSION_BYTES + 1], &mut functions, &ctx),
            Err(ExprError::Malformed)
        );
    }

    #[test]
    fn integer_divide_by_zero_and_signed_overflow_fail_without_panicking() {
        let locals = ScriptLocals::new();
        let ctx = make_context(&locals, &[]);
        let mut functions = FakeFunctions::default();

        let mut divide_zero = Vec::new();
        int(5, &mut divide_zero);
        op(b" ", &mut divide_zero);
        int(0, &mut divide_zero);
        op(b"/", &mut divide_zero);
        assert_eq!(
            evaluator_value(&divide_zero, &mut functions, &ctx),
            Err(ExprError::EvaluationFailed(ExprFailureReason::DivisionByZero))
        );

        let mut overflow = Vec::new();
        int(i32::MIN, &mut overflow);
        op(b" ", &mut overflow);
        int(-1, &mut overflow);
        op(b"/", &mut overflow);
        assert_eq!(
            evaluator_value(&overflow, &mut functions, &ctx),
            Err(ExprError::EvaluationFailed(crate::vm::ExprFailureReason::IntegerDivisionFault))
        );
    }
}
