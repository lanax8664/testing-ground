//! c-294: INFO Begin/End result scripts against the persistent world state (shared by vita-house and PC harnesses).
//! Locals and references are built only when a dialogue result fires, never per frame.
pub fn run_info_result_script(
    state: &mut crate::host::GameState<'_, '_>,
    pack: &crate::qpack::Qpack<'_>,
    info_id: u32,
    begin: bool,
    speaker_ref: Option<u32>,
) -> Result<(), String> {
    let Some(info) = pack.info_scripts(info_id) else { return Ok(()); };
    let script = if begin { info.begin_script() } else { info.end_script() };
    let Some(script) = script else { return Ok(()); };

    let mut references = Vec::with_capacity(script.reference_count());
    for index in 0..script.reference_count() {
        references.push(script.reference_at(index)
            .ok_or_else(|| format!("INFO 0x{info_id:08X}: invalid reference {index}"))?);
    }
    let definitions = script.runtime_locals()
        .map_err(|error| format!("INFO 0x{info_id:08X}: locals: {error:?}"))?;
    let mut locals = crate::vm::ScriptLocals::from_definitions(&definitions)
        .map_err(|error| format!("INFO 0x{info_id:08X}: locals: {error:?}"))?;
    let mut commands = crate::vm::CommandRegistry::new();
    crate::host::register_script_commands(state.command_table(), &mut commands)
        .map_err(|error| format!("INFO 0x{info_id:08X}: command registry: {error:?}"))?;
    let program = crate::vm::ScriptProgram {
        form_id: script.form_id,
        code: script.code(),
        references: &references,
    };
    let mut vm = crate::vm::ScriptVm::new();
    state.set_active_event(0, None);
    // c-276: an INFO result script runs on the speaker (its implicit reference),
    // as in the original; without it every unqualified actor command failed.
    let context = crate::vm::ScriptRunContext {
        default_reference: speaker_ref.map(crate::vm::ScriptReference::from_scro),
    };
    vm.run_with_context(&program, &mut locals, state, &mut commands, context)
        .map(|_| ())
        .map_err(|error| format!("INFO 0x{info_id:08X}: VM: {error:?} at opcode {:#06x}", vm.last_opcode))
}
