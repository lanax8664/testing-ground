//! Goodsprings acceptance runner; all actions are virtual controller input.
//!
//! The application continues to own targeting, activation, cell travel,
//! dialogue, and menu handling. This module only observes those paths and
//! supplies short input pulses through the ordinary pad state.

use std::time::Duration;

const START_CELL: &str = "GSDocMitchellHouse";
const DOC_EDID: &str = "DocMitchell";
const TURN_SECONDS: f32 = core::f32::consts::TAU / 2.0; // 2 rad/s camera look rate
const WALK_SPEED_UNITS_PER_SECOND: f32 = 150.0;
const WALK_DISTANCE_UNITS: f32 = 140.0; // GECK: approximately 70 world units per metre
const WALK_SECONDS: f32 = WALK_DISTANCE_UNITS / WALK_SPEED_UNITS_PER_SECOND;
const WALK_MIN_UNITS: f32 = 112.0;
const WALK_MAX_UNITS: f32 = 168.0;
const TURN_TOLERANCE_RADIANS: f32 = 0.25;
const AIM_TOLERANCE_RADIANS: f32 = 0.035;
const AIM_TIMEOUT: Duration = Duration::from_secs(12);
const TRAVEL_TIMEOUT: Duration = Duration::from_secs(20);
const DIALOGUE_TIMEOUT: Duration = Duration::from_secs(12);
const LINE_TIMEOUT: Duration = Duration::from_secs(45);
const MENU_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Start,
    Turn,
    Walk,
    DoorOutAim,
    DoorOutWait,
    DoorReturnAim,
    DoorReturnWait,
    DocAim,
    DialogueWaitOpen,
    DialogueSelectFirst,
    DialogueWaitLineStart,
    DialogueWaitLineEnd,
    PipBoyOpenPress,
    PipBoyOpenWait,
    PipBoyClosePress,
    PipBoyCloseWait,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AimTarget {
    pub(crate) form_id: u32,
    /// A world-space point near the centre of the target.
    pub(crate) pos: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct VirtualInput {
    pub(crate) buttons: u32,
    pub(crate) lx: u8,
    pub(crate) ly: u8,
    pub(crate) rx: u8,
    pub(crate) ry: u8,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StageResult {
    pub(crate) stage: &'static str,
    pub(crate) passed: bool,
    pub(crate) reason: &'static str,
    pub(crate) duration_ms: u128,
    pub(crate) metric: f32,
    pub(crate) fps_min: f32,
    pub(crate) fps_avg: f32,
    pub(crate) fps_samples: u32,
}

/// The runner is deliberately stateful and allocation-free in the frame loop.
pub(crate) struct Autopilot {
    phase: Phase,
    phase_started: Duration,
    completed_phase_started: Duration,
    yaw_start: f32,
    walk_start: [f32; 3],
    walk_forward: [f32; 2],
    walk_started: Duration,
    last_turn_sample: Option<Duration>,
    fps_min: f32,
    fps_sum: f64,
    fps_samples: u32,
    observed_start_cell: bool,
    observed_exterior_cell: bool,
    exterior_door: Option<AimTarget>,
    return_door: Option<AimTarget>,
    doc_mitchell: Option<AimTarget>,
    look_door_form_id: Option<u32>,
    look_is_doc_mitchell: bool,
    dialogue_open: bool,
    dialogue_topic_count: usize,
    dialogue_line_active: bool,
    dialogue_line_started: bool,
    inventory_open: bool,
}

impl Autopilot {
    pub(crate) fn new() -> Self {
        Self {
            phase: Phase::Start,
            phase_started: Duration::ZERO,
            completed_phase_started: Duration::ZERO,
            yaw_start: 0.0,
            walk_start: [0.0; 3],
            walk_forward: [1.0, 0.0],
            walk_started: Duration::ZERO,
            last_turn_sample: None,
            fps_min: f32::INFINITY,
            fps_sum: 0.0,
            fps_samples: 0,
            observed_start_cell: false,
            observed_exterior_cell: false,
            exterior_door: None,
            return_door: None,
            doc_mitchell: None,
            look_door_form_id: None,
            look_is_doc_mitchell: false,
            dialogue_open: false,
            dialogue_topic_count: 0,
            dialogue_line_active: false,
            dialogue_line_started: false,
            inventory_open: false,
        }
    }

    /// Publish observations made by the real `find_look_target` and UI paths.
    /// Door candidates are supplied only when the corresponding destination is
    /// unique, so the runner will not guess between several exterior exits.
    pub(crate) fn observe(
        &mut self,
        in_start_cell: bool,
        in_exterior_cell: bool,
        exterior_door: Option<AimTarget>,
        return_door: Option<AimTarget>,
        doc_mitchell: Option<AimTarget>,
        look_door_form_id: Option<u32>,
        look_is_doc_mitchell: bool,
        dialogue_open: bool,
        dialogue_topic_count: usize,
        dialogue_line_active: bool,
        inventory_open: bool,
    ) {
        self.observed_start_cell = in_start_cell;
        self.observed_exterior_cell = in_exterior_cell;
        self.exterior_door = exterior_door;
        self.return_door = return_door;
        self.doc_mitchell = doc_mitchell;
        self.look_door_form_id = look_door_form_id;
        self.look_is_doc_mitchell = look_is_doc_mitchell;
        self.dialogue_open = dialogue_open;
        self.dialogue_topic_count = dialogue_topic_count;
        self.dialogue_line_active = dialogue_line_active;
        self.inventory_open = inventory_open;
    }

    /// Advance the slice and overlay virtual controls onto the physical pad.
    /// `left_trigger`, `cross`, and `start` are the application's Vita masks.
    pub(crate) fn tick(
        &mut self,
        elapsed: Duration,
        cell_name: &str,
        camera_pos: [f32; 3],
        yaw: f32,
        pitch: f32,
        feet: [f32; 3],
        frame_seconds: f32,
        input: &mut VirtualInput,
        left_trigger: u32,
        cross: u32,
        start: u32,
    ) -> Option<StageResult> {
        match self.phase {
            Phase::Start => {
                let in_start_cell = cell_name == START_CELL;
                self.yaw_start = yaw;
                self.change_phase(Phase::Turn, elapsed);
                Some(self.result(
                    elapsed,
                    "start",
                    in_start_cell,
                    if in_start_cell {
                        "normal New-game load reached GSDocMitchellHouse"
                    } else {
                        "normal load did not reach GSDocMitchellHouse"
                    },
                    0.0,
                ))
            }
            Phase::Turn => {
                self.record_fps(elapsed);
                if elapsed.saturating_sub(self.phase_started).as_secs_f32() < TURN_SECONDS {
                    // Camera::yaw -= rx / 128 * 2 rad/s, so rx=0 turns left.
                    input.rx = 0;
                    input.ry = 128;
                    None
                } else {
                    let yaw_delta = yaw - self.yaw_start;
                    let passed = (yaw_delta - core::f32::consts::TAU).abs()
                        <= TURN_TOLERANCE_RADIANS;
                    self.walk_start = feet;
                    self.walk_forward = [yaw.cos(), yaw.sin()];
                    self.walk_started = elapsed;
                    self.change_phase(Phase::Walk, elapsed);
                    Some(self.turn_result(elapsed, passed, yaw_delta))
                }
            }
            Phase::Walk => {
                let walk_elapsed = elapsed.saturating_sub(self.walk_started);
                if walk_elapsed < Duration::from_secs_f32(WALK_SECONDS) {
                    // The normal movement block resolves this input through
                    // move_capsule_scratch against the active cell collision world.
                    input.buttons |= left_trigger;
                    input.lx = 128;
                    input.ly = 0;
                    input.rx = 128;
                    input.ry = 128;
                    None
                } else {
                    let dx = feet[0] - self.walk_start[0];
                    let dy = feet[1] - self.walk_start[1];
                    let forward_distance = dx * self.walk_forward[0] + dy * self.walk_forward[1];
                    let lateral_distance = (-dx * self.walk_forward[1]
                        + dy * self.walk_forward[0]).abs();
                    let passed = forward_distance >= WALK_MIN_UNITS
                        && forward_distance <= WALK_MAX_UNITS
                        && lateral_distance <= 20.0;
                    self.change_phase(Phase::DoorOutAim, elapsed);
                    Some(self.result(
                        elapsed,
                        "walk",
                        passed,
                        if passed {
                            "collision-resolved forward displacement was in the 2 m test band"
                        } else {
                            "collision-resolved forward displacement was outside the 2 m test band"
                        },
                        forward_distance,
                    ))
                }
            }
            Phase::DoorOutAim => {
                neutral_sticks(input);
                if let Some(target) = self.exterior_door {
                    let aligned = drive_aim(camera_pos, yaw, pitch, target.pos, frame_seconds, input);
                    if aligned && self.look_door_form_id == Some(target.form_id) {
                        input.buttons |= cross;
                        self.change_phase(Phase::DoorOutWait, elapsed);
                    } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                        self.change_phase(Phase::DoorOutWait, elapsed);
                        return Some(self.result(
                            elapsed,
                            "door-out",
                            false,
                            "front exterior door was not acquired by find_look_target before timeout",
                            0.0,
                        ));
                    }
                } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                    self.change_phase(Phase::DoorOutWait, elapsed);
                    return Some(self.result(
                        elapsed,
                        "door-out",
                        false,
                        "no unique exterior door destination is present in GSDocMitchellHouse",
                        0.0,
                    ));
                }
                None
            }
            Phase::DoorOutWait => {
                neutral_sticks(input);
                if !self.observed_start_cell && self.observed_exterior_cell {
                    self.change_phase(Phase::DoorReturnAim, elapsed);
                    Some(self.result(
                        elapsed,
                        "door-out",
                        true,
                        "door activation completed the normal loading-screen cell transition",
                        0.0,
                    ))
                } else if self.timed_out(elapsed, TRAVEL_TIMEOUT) {
                    self.change_phase(Phase::DoorReturnAim, elapsed);
                    Some(self.result(
                        elapsed,
                        "door-out",
                        false,
                        "front-door activation did not load an exterior cell",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::DoorReturnAim => {
                neutral_sticks(input);
                if let Some(target) = self.return_door {
                    let aligned = drive_aim(camera_pos, yaw, pitch, target.pos, frame_seconds, input);
                    if aligned && self.look_door_form_id == Some(target.form_id) {
                        input.buttons |= cross;
                        self.change_phase(Phase::DoorReturnWait, elapsed);
                    } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                        self.change_phase(Phase::DoorReturnWait, elapsed);
                        return Some(self.result(
                            elapsed,
                            "door-return",
                            false,
                            "return door was not acquired by find_look_target before timeout",
                            0.0,
                        ));
                    }
                } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                    self.change_phase(Phase::DoorReturnWait, elapsed);
                    return Some(self.result(
                        elapsed,
                        "door-return",
                        false,
                        "no unique door back to GSDocMitchellHouse is present in the exterior cell",
                        0.0,
                    ));
                }
                None
            }
            Phase::DoorReturnWait => {
                neutral_sticks(input);
                if self.observed_start_cell {
                    self.change_phase(Phase::DocAim, elapsed);
                    Some(self.result(
                        elapsed,
                        "door-return",
                        true,
                        "return-door activation completed the normal loading-screen cell transition",
                        0.0,
                    ))
                } else if self.timed_out(elapsed, TRAVEL_TIMEOUT) {
                    self.change_phase(Phase::DocAim, elapsed);
                    Some(self.result(
                        elapsed,
                        "door-return",
                        false,
                        "return-door activation did not reload GSDocMitchellHouse",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::DocAim => {
                neutral_sticks(input);
                if let Some(target) = self.doc_mitchell {
                    let aligned = drive_aim(camera_pos, yaw, pitch, target.pos, frame_seconds, input);
                    if aligned && self.look_is_doc_mitchell {
                        input.buttons |= cross;
                        self.change_phase(Phase::DialogueWaitOpen, elapsed);
                    } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                        self.change_phase(Phase::DialogueWaitOpen, elapsed);
                        return Some(self.result(
                            elapsed,
                            "doc-dialogue",
                            false,
                            "Doc Mitchell was not acquired by find_look_target before timeout",
                            0.0,
                        ));
                    }
                } else if self.timed_out(elapsed, AIM_TIMEOUT) {
                    self.change_phase(Phase::DialogueWaitOpen, elapsed);
                    return Some(self.result(
                        elapsed,
                        "doc-dialogue",
                        false,
                        "DocMitchell dialogue target is missing from the current NPC sidecar",
                        0.0,
                    ));
                }
                None
            }
            Phase::DialogueWaitOpen => {
                neutral_sticks(input);
                if self.dialogue_open {
                    self.change_phase(Phase::DialogueSelectFirst, elapsed);
                    Some(self.result(
                        elapsed,
                        "doc-dialogue",
                        true,
                        "normal NPC activation opened the Doc Mitchell dialogue session",
                        0.0,
                    ))
                } else if self.timed_out(elapsed, DIALOGUE_TIMEOUT) {
                    self.change_phase(Phase::PipBoyOpenPress, elapsed);
                    Some(self.result(
                        elapsed,
                        "doc-dialogue",
                        false,
                        "Doc Mitchell dialogue did not open after normal activation",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::DialogueSelectFirst => {
                neutral_sticks(input);
                if self.dialogue_open
                    && self.dialogue_topic_count > 0
                    && !self.dialogue_line_active
                {
                    // The dialogue branch's menu_cursor is reset to zero on open.
                    input.buttons |= cross;
                    self.change_phase(Phase::DialogueWaitLineStart, elapsed);
                } else if self.timed_out(elapsed, DIALOGUE_TIMEOUT) {
                    self.change_phase(Phase::PipBoyOpenPress, elapsed);
                    return Some(self.result(
                        elapsed,
                        "doc-first-topic",
                        false,
                        "dialogue never exposed a selectable first topic after its initial line",
                        self.dialogue_topic_count as f32,
                    ));
                }
                None
            }
            Phase::DialogueWaitLineStart => {
                neutral_sticks(input);
                if self.dialogue_line_active {
                    self.dialogue_line_started = true;
                    self.change_phase(Phase::DialogueWaitLineEnd, elapsed);
                    None
                } else if self.timed_out(elapsed, DIALOGUE_TIMEOUT) {
                    self.change_phase(Phase::PipBoyOpenPress, elapsed);
                    Some(self.result(
                        elapsed,
                        "doc-first-topic",
                        false,
                        "selecting the first topic did not start a dialogue line timer",
                        self.dialogue_topic_count as f32,
                    ))
                } else {
                    None
                }
            }
            Phase::DialogueWaitLineEnd => {
                neutral_sticks(input);
                if self.dialogue_line_started && !self.dialogue_line_active {
                    self.change_phase(Phase::PipBoyOpenPress, elapsed);
                    Some(self.result(
                        elapsed,
                        "doc-first-topic",
                        true,
                        "first topic line timer completed through the normal dialogue timer",
                        1.0,
                    ))
                } else if self.timed_out(elapsed, LINE_TIMEOUT) {
                    self.change_phase(Phase::PipBoyOpenPress, elapsed);
                    Some(self.result(
                        elapsed,
                        "doc-first-topic",
                        false,
                        "first topic line timer did not complete before timeout",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::PipBoyOpenPress => {
                neutral_sticks(input);
                input.buttons |= start;
                self.change_phase(Phase::PipBoyOpenWait, elapsed);
                None
            }
            Phase::PipBoyOpenWait => {
                neutral_sticks(input);
                if self.inventory_open {
                    self.change_phase(Phase::PipBoyClosePress, elapsed);
                    Some(self.result(
                        elapsed,
                        "pipboy-open",
                        true,
                        "START press/release opened the normal inventory/Pip-Boy UI",
                        0.0,
                    ))
                } else if self.timed_out(elapsed, MENU_TIMEOUT) {
                    self.change_phase(Phase::Done, elapsed);
                    Some(self.result(
                        elapsed,
                        "pipboy-open",
                        false,
                        "normal START release did not open the inventory/Pip-Boy UI",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::PipBoyClosePress => {
                neutral_sticks(input);
                input.buttons |= start;
                self.change_phase(Phase::PipBoyCloseWait, elapsed);
                None
            }
            Phase::PipBoyCloseWait => {
                neutral_sticks(input);
                if !self.inventory_open {
                    self.change_phase(Phase::Done, elapsed);
                    Some(self.result(
                        elapsed,
                        "pipboy-close",
                        true,
                        "second START press/release closed the normal inventory/Pip-Boy UI",
                        0.0,
                    ))
                } else if self.timed_out(elapsed, MENU_TIMEOUT) {
                    self.change_phase(Phase::Done, elapsed);
                    Some(self.result(
                        elapsed,
                        "pipboy-close",
                        false,
                        "normal START release did not close the inventory/Pip-Boy UI",
                        0.0,
                    ))
                } else {
                    None
                }
            }
            Phase::Done => None,
        }
    }

    fn change_phase(&mut self, phase: Phase, elapsed: Duration) {
        self.completed_phase_started = self.phase_started;
        self.phase = phase;
        self.phase_started = elapsed;
    }

    fn timed_out(&self, elapsed: Duration, limit: Duration) -> bool {
        elapsed.saturating_sub(self.phase_started) >= limit
    }

    fn result(
        &self,
        elapsed: Duration,
        stage: &'static str,
        passed: bool,
        reason: &'static str,
        metric: f32,
    ) -> StageResult {
        StageResult {
            stage,
            passed,
            reason,
            duration_ms: elapsed.saturating_sub(self.completed_phase_started).as_millis(),
            metric,
            fps_min: 0.0,
            fps_avg: 0.0,
            fps_samples: 0,
        }
    }

    fn turn_result(&self, elapsed: Duration, passed: bool, yaw_delta: f32) -> StageResult {
        StageResult {
            stage: "turn",
            passed,
            reason: if passed {
                "camera completed a 360-degree turn"
            } else {
                "camera yaw delta was outside the 360-degree tolerance"
            },
            duration_ms: elapsed.saturating_sub(self.completed_phase_started).as_millis(),
            metric: yaw_delta,
            fps_min: if self.fps_min.is_finite() { self.fps_min } else { 0.0 },
            fps_avg: if self.fps_samples == 0 {
                0.0
            } else {
                (self.fps_sum / f64::from(self.fps_samples)) as f32
            },
            fps_samples: self.fps_samples,
        }
    }

    fn record_fps(&mut self, elapsed: Duration) {
        if let Some(previous) = self.last_turn_sample {
            let frame_seconds = elapsed.saturating_sub(previous).as_secs_f32();
            if frame_seconds > 0.0 {
                let fps = 1.0 / frame_seconds;
                if fps.is_finite() {
                    self.fps_min = self.fps_min.min(fps);
                    self.fps_sum += f64::from(fps);
                    self.fps_samples = self.fps_samples.saturating_add(1);
                }
            }
        }
        self.last_turn_sample = Some(elapsed);
    }
}

fn neutral_sticks(input: &mut VirtualInput) {
    input.lx = 128;
    input.ly = 128;
    input.rx = 128;
    input.ry = 128;
}

fn wrap_angle(mut angle: f32) -> f32 {
    while angle > core::f32::consts::PI {
        angle -= core::f32::consts::TAU;
    }
    while angle < -core::f32::consts::PI {
        angle += core::f32::consts::TAU;
    }
    angle
}

fn axis_for_error(error: f32) -> u8 {
    if error > AIM_TOLERANCE_RADIANS {
        0
    } else if error < -AIM_TOLERANCE_RADIANS {
        255
    } else {
        128
    }
}

/// Set camera stick axes toward a target; the main loop still performs the turn.
/// Returns true only once the camera is inside the angular acceptance cone.
fn drive_aim(
    camera_pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    target: [f32; 3],
    frame_seconds: f32,
    input: &mut VirtualInput,
) -> bool {
    let dx = target[0] - camera_pos[0];
    let dy = target[1] - camera_pos[1];
    let dz = target[2] - camera_pos[2];
    let horizontal = (dx * dx + dy * dy).sqrt();
    let desired_yaw = dy.atan2(dx);
    let desired_pitch = dz.atan2(horizontal);
    let yaw_error = wrap_angle(desired_yaw - yaw);
    let pitch_error = desired_pitch - pitch;
    input.rx = axis_for_error(yaw_error);
    input.ry = axis_for_error(pitch_error);
    // Avoid a zero-frame control burst if the caller passes a non-finite dt.
    if !frame_seconds.is_finite() || frame_seconds <= 0.0 {
        input.rx = 128;
        input.ry = 128;
    }
    yaw_error.abs() <= AIM_TOLERANCE_RADIANS
        && pitch_error.abs() <= AIM_TOLERANCE_RADIANS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neutral_input() -> VirtualInput {
        VirtualInput {
            buttons: 0,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
        }
    }

    #[test]
    fn normal_start_turn_and_collision_walk_are_driven_through_pad_input() {
        let mut runner = Autopilot::new();
        let mut input = neutral_input();
        let start = runner.tick(
            Duration::ZERO,
            START_CELL,
            [0.0; 3],
            0.0,
            0.0,
            [0.0; 3],
            1.0 / 60.0,
            &mut input,
            0x0000_0100,
            0x0000_4000,
            0x0000_0008,
        );
        assert!(start.is_some_and(|event| event.stage == "start" && event.passed));

        let turn = runner.tick(
            Duration::from_secs_f32(TURN_SECONDS + 0.02),
            START_CELL,
            [0.0; 3],
            core::f32::consts::TAU,
            0.0,
            [0.0; 3],
            1.0 / 60.0,
            &mut input,
            0x0000_0100,
            0x0000_4000,
            0x0000_0008,
        );
        assert!(turn.is_some_and(|event| event.stage == "turn" && event.passed));

        let walk = runner.tick(
            Duration::from_secs_f32(TURN_SECONDS + 0.02 + WALK_SECONDS + 0.02),
            START_CELL,
            [140.0, 0.0, 112.0],
            core::f32::consts::TAU,
            0.0,
            [140.0, 0.0, 0.0],
            1.0 / 60.0,
            &mut input,
            0x0000_0100,
            0x0000_4000,
            0x0000_0008,
        );
        assert!(walk.is_some_and(|event| event.stage == "walk" && event.passed));
    }

    #[test]
    fn door_activation_requires_the_real_look_target_to_match() {
        let mut runner = Autopilot::new();
        runner.phase = Phase::DoorOutAim;
        runner.exterior_door = Some(AimTarget { form_id: 0x1234, pos: [100.0, 0.0, 112.0] });
        runner.look_door_form_id = Some(0x5678);
        let mut input = neutral_input();
        let _ = runner.tick(
            Duration::from_secs(5),
            START_CELL,
            [0.0, 0.0, 112.0],
            0.0,
            0.0,
            [0.0; 3],
            1.0 / 60.0,
            &mut input,
            0x100,
            0x4000,
            0x8,
        );
        assert_eq!(input.buttons & 0x4000, 0);
        runner.look_door_form_id = Some(0x1234);
        let _ = runner.tick(
            Duration::from_secs(5) + Duration::from_millis(20),
            START_CELL,
            [0.0, 0.0, 112.0],
            0.0,
            0.0,
            [0.0; 3],
            1.0 / 60.0,
            &mut input,
            0x100,
            0x4000,
            0x8,
        );
        assert_ne!(input.buttons & 0x4000, 0);
        assert_eq!(runner.phase, Phase::DoorOutWait);
    }

    #[test]
    fn dialogue_selects_first_available_topic_and_waits_for_line_timer() {
        let mut runner = Autopilot::new();
        runner.phase = Phase::DialogueSelectFirst;
        runner.dialogue_open = true;
        runner.dialogue_topic_count = 3;
        runner.dialogue_line_active = false;
        let mut input = neutral_input();
        let _ = runner.tick(
            Duration::from_secs(2), START_CELL, [0.0; 3], 0.0, 0.0, [0.0; 3],
            1.0 / 60.0, &mut input, 0x100, 0x4000, 0x8,
        );
        assert_ne!(input.buttons & 0x4000, 0);
        assert_eq!(runner.phase, Phase::DialogueWaitLineStart);

        runner.dialogue_line_active = true;
        let _ = runner.tick(
            Duration::from_secs(2) + Duration::from_millis(20), START_CELL,
            [0.0; 3], 0.0, 0.0, [0.0; 3], 1.0 / 60.0,
            &mut input, 0x100, 0x4000, 0x8,
        );
        assert_eq!(runner.phase, Phase::DialogueWaitLineEnd);
        runner.dialogue_line_active = false;
        let line = runner.tick(
            Duration::from_secs(2) + Duration::from_millis(40), START_CELL,
            [0.0; 3], 0.0, 0.0, [0.0; 3], 1.0 / 60.0,
            &mut input, 0x100, 0x4000, 0x8,
        );
        assert!(line.is_some_and(|event| event.stage == "doc-first-topic" && event.passed));
    }

    #[test]
    fn pipboy_uses_two_start_press_release_edges() {
        let mut runner = Autopilot::new();
        runner.phase = Phase::PipBoyOpenPress;
        let mut input = neutral_input();
        let _ = runner.tick(
            Duration::from_secs(1), START_CELL, [0.0; 3], 0.0, 0.0, [0.0; 3],
            1.0 / 60.0, &mut input, 0x100, 0x4000, 0x8,
        );
        assert_ne!(input.buttons & 0x8, 0);
        assert_eq!(runner.phase, Phase::PipBoyOpenWait);
        input.buttons = 0;
        runner.inventory_open = true;
        let opened = runner.tick(
            Duration::from_secs(1) + Duration::from_millis(20), START_CELL,
            [0.0; 3], 0.0, 0.0, [0.0; 3], 1.0 / 60.0,
            &mut input, 0x100, 0x4000, 0x8,
        );
        assert!(opened.is_some_and(|event| event.stage == "pipboy-open" && event.passed));
        assert_eq!(runner.phase, Phase::PipBoyClosePress);
    }

    #[test]
    fn angle_aim_chooses_correct_analog_direction_and_wraps_yaw() {
        assert_eq!(axis_for_error(0.2), 0);
        assert_eq!(axis_for_error(-0.2), 255);
        assert_eq!(axis_for_error(0.0), 128);
        assert!((wrap_angle(core::f32::consts::TAU + 0.1) - 0.1).abs() < 1e-5);
    }
}
