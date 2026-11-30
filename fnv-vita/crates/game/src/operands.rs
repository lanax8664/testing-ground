//! Runtime reader for Fallout's compiled script parameter operands.
//!
//! Marker decoding is shared with `expr.rs` / CExpression; operand semantics
//! follow nv-rs `engine-typed/src/scripts/value.rs::read_operand`.


use crate::vm::ExprError;
use crate::params::{OperandRuntime, ParamError, ParamEvalContext, ParamOperandEvaluator};
use crate::vm::ExprContext;

#[derive(Debug, Default, Clone, Copy)]
pub struct ScriptOperandEvaluator;

impl ParamOperandEvaluator for ScriptOperandEvaluator {
    fn evaluate_operand(
        &mut self,
        remaining: &[u8],
        context: &ParamEvalContext<'_>,
        runtime: &mut dyn OperandRuntime,
    ) -> Result<(f64, usize), ParamError> {
        let marker = *remaining.first().ok_or(ParamError::Truncated)?;
        let expression_context = ExprContext {
            script_form_id: context.script_form_id,
            line_reference: context.line_reference,
            references: context.references,
            locals: context.locals,
        };
        let (value, consumed) = crate::expr::read_single_operand(
            remaining,
            &expression_context,
            runtime,
        )
        .map_err(|error| match error {
            ExprError::Unsupported => ParamError::OperandNeedsEngineEvaluator(marker),
            ExprError::Malformed | ExprError::EvaluationFailed(_) => ParamError::OperandEvaluationFailed,
        })?;
        Ok((value.as_f64(), consumed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::ExprFunctions;
    use crate::vm::{LocalDef, ScriptLocals, ScriptReference};

    #[derive(Default)]
    struct TestRuntime {
        calls: usize,
        last_target: Option<u32>,
        last_params: Vec<u8>,
    }

    impl ExprFunctions for TestRuntime {
        fn global_value(&mut self, form_id: u32) -> Result<f64, ExprError> {
            match form_id {
                0x0100_0001 => Ok(12.5),
                0x0100_0002 => Ok(25.0),
                _ => Err(ExprError::EvaluationFailed(crate::vm::ExprFailureReason::Unspecified)),
            }
        }
        fn referenced_variable(
            &mut self,
            reference: ScriptReference,
            variable_id: u16,
        ) -> Result<f64, ExprError> {
            if reference.form_id == Some(0x0100_0002) {
                Ok(100.0 + f64::from(variable_id))
            } else {
                Err(ExprError::EvaluationFailed(crate::vm::ExprFailureReason::Unspecified))
            }
        }
        fn call(
            &mut self,
            func_id: u16,
            params: &[u8],
            target: Option<ScriptReference>,
            _context: &ExprContext<'_>,
        ) -> Result<f64, ExprError> {
            if func_id != 0x1234 {
                return Err(ExprError::EvaluationFailed(crate::vm::ExprFailureReason::Unspecified));
            }
            self.calls += 1;
            self.last_target = target.and_then(|reference| reference.form_id);
            self.last_params.clear();
            self.last_params.extend_from_slice(params);
            Ok(77.25)
        }
        fn is_known_function(&self, func_id: u16) -> bool { func_id == 0x1234 }
        fn log_unknown_function_once(&mut self, _func_id: u16) {}
    }

    impl crate::params::FormReferenceValidator for TestRuntime {
        fn accepts(
            &mut self,
            _parameter_type: u32,
            reference: ScriptReference,
            _context: &ParamEvalContext<'_>,
        ) -> bool {
            reference.form_id.is_some()
        }
    }

    fn local(id: u32, value: f64) -> LocalDef {
        let mut slsd = [0u8; 0x18];
        slsd[0..4].copy_from_slice(&id.to_le_bytes());
        slsd[8..16].copy_from_slice(&value.to_le_bytes());
        LocalDef::from_slsd_scvr(&slsd, b"operand\0").unwrap()
    }

    fn locals() -> ScriptLocals {
        ScriptLocals::from_definitions(&[
            local(7, 42.75),
            local(8, f64::from_bits(u64::from(0x0100_0002u32))),
        ]).unwrap()
    }

    fn context<'a>(
        references: &'a [ScriptReference],
        locals: &'a ScriptLocals,
        line_reference: Option<ScriptReference>,
    ) -> ParamEvalContext<'a> {
        ParamEvalContext {
            script_form_id: 0x0100_00fe,
            line_reference,
            references,
            locals,
        }
    }

    fn read(
        bytes: &[u8],
        context: &ParamEvalContext<'_>,
        runtime: &mut dyn OperandRuntime,
    ) -> Result<(f64, usize), ParamError> {
        ScriptOperandEvaluator.evaluate_operand(bytes, context, runtime)
    }

    #[test]
    fn reads_literals_and_script_locals() {
        let locals = locals();
        let ctx = context(&[], &locals, None);
        let mut runtime = TestRuntime::default();
        let mut integer = vec![b'n'];
        integer.extend_from_slice(&(-12i32).to_le_bytes());
        assert_eq!(read(&integer, &ctx, &mut runtime), Ok((-12.0, 5)));
        let mut float = vec![b'z'];
        float.extend_from_slice(&3.5f64.to_le_bytes());
        assert_eq!(read(&float, &ctx, &mut runtime), Ok((3.5, 9)));
        assert_eq!(read(&[b'f', 7, 0], &ctx, &mut runtime), Ok((42.75, 3)));
        assert_eq!(read(&[b'l', 7, 0], &ctx, &mut runtime), Ok((42.0, 3)));
        assert_eq!(read(&[b's', 7, 0], &ctx, &mut runtime), Ok((42.0, 3)));
    }

    #[test]
    fn reads_globals_numeric_form_ids_and_reference_variables() {
        let locals = locals();
        let references = [
            ScriptReference::from_scro(0x0100_0001),
            ScriptReference::from_scrv(8),
        ];
        let ctx = context(&references, &locals, None);
        let mut runtime = TestRuntime::default();
        assert_eq!(read(&[b'G', 1, 0], &ctx, &mut runtime), Ok((12.5, 3)));
        let (numeric_id, consumed) = read(&[b'Z', 1, 0], &ctx, &mut runtime).unwrap();
        assert_eq!(consumed, 3);
        assert_eq!(numeric_id.to_bits() as u32, 0x0100_0001);
        assert_eq!(read(&[b'r', 2, 0, b'f', 5, 0], &ctx, &mut runtime), Ok((105.0, 6)));
    }

    #[test]
    fn nested_x_calls_use_the_line_or_explicit_reference_target() {
        let locals = locals();
        let references = [ScriptReference::from_scrv(8)];
        let line = Some(ScriptReference::from_scrv(8));
        let ctx = context(&references, &locals, line);
        let mut runtime = TestRuntime::default();
        let x = [b'X', 0x34, 0x12, 2, 0, 0xaa, 0xbb];
        assert_eq!(read(&x, &ctx, &mut runtime), Ok((77.25, 7)));
        assert_eq!(runtime.calls, 1);
        assert_eq!(runtime.last_target, Some(0x0100_0002));
        assert_eq!(runtime.last_params, vec![0xaa, 0xbb]);

        let rx = [b'r', 1, 0, b'X', 0x34, 0x12, 2, 0, 0xcc, 0xdd];
        assert_eq!(read(&rx, &ctx, &mut runtime), Ok((77.25, 10)));
        assert_eq!(runtime.calls, 2);
        assert_eq!(runtime.last_target, Some(0x0100_0002));
        assert_eq!(runtime.last_params, vec![0xcc, 0xdd]);
    }
}
