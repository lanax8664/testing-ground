//! c-296: reference (object) scripts with persistent locals — first user: trigger volumes.
//! A reference's script keeps its variables for the whole game (the original stores them in the
//! reference's ScriptEventList). They are mirrored into the host's script-variable table after
//! every run, so `Ref.var` reads/writes from other scripts see and change the same values.
//! Scripts come from the qpack script table (fnv-bake stores trigger scripts there keyed by
//! their SCPT form id, dial = quest = that id).

use crate::host::GameState;
use crate::qpack::Qpack;
use crate::vm::{CommandRegistry, ScriptLocals, ScriptProgram, ScriptReference, ScriptRunContext, ScriptVm};

/// Script block event ids (read from the compiled game scripts' BEGIN headers).
pub const EVENT_GAME_MODE: u16 = 0x00;
/// c-298: `Begin OnActivate` (VCG01VigorTesterSCRIPT header: 10 00 08 00 02 00 …).
pub const EVENT_ON_ACTIVATE: u16 = 0x02;
pub const EVENT_ON_TRIGGER: u16 = 0x18;
pub const EVENT_ON_TRIGGER_ENTER: u16 = 0x1a;
pub const EVENT_ON_TRIGGER_LEAVE: u16 = 0x1b;

struct RefScript {
    reference: u32,
    script_id: u32,
    locals: ScriptLocals,
}

#[derive(Default)]
pub struct ReferenceScripts {
    entries: Vec<RefScript>,
    registry: Option<CommandRegistry>,
}

impl ReferenceScripts {
    pub fn new() -> Self { Self::default() }

    /// Run `script_id` on `reference` for one event. `action` = the actor that caused it
    /// (IsActionRef; the block's `Begin OnTriggerEnter player` argument must match it).
    pub fn run_event(
        &mut self,
        state: &mut GameState<'_, '_>,
        pack: &Qpack<'_>,
        reference: u32,
        script_id: u32,
        event_id: u16,
        action: Option<u32>,
    ) -> Result<(), String> {
        let Some(view) = pack.info_scripts(script_id) else { return Ok(()) };
        let Some(script) = view.begin_script() else { return Ok(()) };
        let mut references = Vec::with_capacity(script.reference_count());
        for index in 0..script.reference_count() {
            references.push(script.reference_at(index)
                .ok_or_else(|| format!("SCPT {script_id:08X}: invalid reference {index}"))?);
        }
        let index = match self.entries.iter().position(|e| e.reference == reference && e.script_id == script_id) {
            Some(index) => index,
            None => {
                let definitions = script.runtime_locals().map_err(|e| format!("SCPT {script_id:08X}: locals: {e:?}"))?;
                let locals = ScriptLocals::from_definitions(&definitions).map_err(|e| format!("SCPT {script_id:08X}: locals: {e:?}"))?;
                self.entries.push(RefScript { reference, script_id, locals });
                self.entries.len() - 1
            }
        };
        if self.registry.is_none() {
            let mut registry = CommandRegistry::new();
            crate::host::register_script_commands(state.command_table(), &mut registry)
                .map_err(|e| format!("command registry: {e:?}"))?;
            self.registry = Some(registry);
        }
        let entry = &mut self.entries[index];
        // Values other scripts wrote (`Ref.var`) since the last run.
        let ids: Vec<(u32, bool)> = entry.locals.as_slice().iter().map(|l| (l.id, l.is_integer)).collect();
        for (id, is_integer) in &ids {
            if let Some(value) = state.reference_variable(reference, *id) {
                let _ = entry.locals.set(*id, if *is_integer { b'l' } else { b'f' }, value);
            }
        }
        if let Some(action) = action { state.set_action_ref(reference, action); }
        state.set_active_event(event_id, action);
        let program = ScriptProgram { form_id: script.form_id, code: script.code(), references: &references };
        let context = ScriptRunContext { default_reference: Some(ScriptReference::from_scro(reference)) };
        let mut vm = ScriptVm::new();
        let registry = self.registry.as_mut().expect("registry built above");
        let result = vm.run_with_context(&program, &mut entry.locals, state, registry, context);
        state.clear_active_event();
        for local in entry.locals.as_slice() {
            state.store_reference_variable(reference, local.id, local.value);
        }
        result.map(|_| ()).map_err(|e| format!("SCPT {script_id:08X} on {reference:08X} event {event_id:#04x}: {e:?} at opcode {:#06x}", vm.last_opcode))
    }
}
