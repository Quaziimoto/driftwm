//! Letting a program use the pointer and keyboard while the user allows it.
//!
//! [`RemoteInput`](driftwm::remote_input::RemoteInput) holds the permission. A
//! client that makes a virtual pointer is a remote client: its pointers and its
//! virtual keyboards count only while the permission is active. Other virtual
//! keyboards, such as an on-screen one, never need it.

use std::sync::atomic::Ordering;

use driftwm::remote_input::{RemoteInputCommand, RemoteInputState};
use smithay::backend::input::{
    AbsolutePositionEvent, ButtonState, Device, DeviceCapability, Event, InputBackend, InputEvent,
    InputTime, KeyState, KeyboardKeyEvent, PointerButtonEvent, PointerMotionEvent,
    TabletToolTipEvent, TabletToolTipState, UnusedEvent,
};
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::{Logical, Point, Rectangle};
use smithay::wayland::virtual_pointer::{
    VirtualPointerBackend, VirtualPointerDevice, VirtualPointerHandler,
};

use super::{ClientState, DriftWm, client_is_remote};
use crate::input::monotonic_time;

impl DriftWm {
    pub(crate) fn set_remote_input(
        &mut self,
        command: RemoteInputCommand,
    ) -> Result<RemoteInputState, String> {
        let changed = match command {
            RemoteInputCommand::Start if self.session_lock.is_locked() => {
                return Err("the session is locked".into());
            }
            RemoteInputCommand::Start => self.remote_input.start(),
            RemoteInputCommand::Pause => self.remote_input.pause(),
            RemoteInputCommand::Resume => self.remote_input.resume(),
            RemoteInputCommand::Stop => self.remote_input.stop(),
        };
        self.after_remote_input_change(changed);
        Ok(self.remote_input.state())
    }

    pub(crate) fn toggle_remote_input(&mut self) {
        let changed = self.remote_input.toggle();
        self.after_remote_input_change(changed);
    }

    pub(crate) fn pause_remote_input(&mut self) {
        let changed = self.remote_input.pause();
        self.after_remote_input_change(changed);
    }

    pub(crate) fn stop_remote_input(&mut self) {
        let changed = self.remote_input.stop();
        self.after_remote_input_change(changed);
    }

    /// The user's own input takes the session back. Runs before the event is
    /// dispatched, so it never meets a button or key the program still holds.
    pub(crate) fn pause_remote_input_for<I: InputBackend>(&mut self, event: &InputEvent<I>) {
        if !self.remote_input.is_active() {
            return;
        }
        let now = monotonic_time().millis().into();
        let takes_over = match event {
            InputEvent::Keyboard { event } => event.state() == KeyState::Pressed,
            InputEvent::PointerButton { event } => event.state() == ButtonState::Pressed,
            InputEvent::TabletToolTip { event } => event.tip_state() == TabletToolTipState::Down,
            InputEvent::PointerAxis { .. }
            | InputEvent::TouchDown { .. }
            | InputEvent::GestureSwipeBegin { .. }
            | InputEvent::GesturePinchBegin { .. }
            | InputEvent::GestureHoldBegin { .. } => true,
            InputEvent::PointerMotion { event } => {
                let delta = event.delta();
                let changed = self.remote_input.note_motion(delta.x, delta.y, now);
                return self.after_remote_input_change(changed);
            }
            InputEvent::PointerMotionAbsolute { event } => {
                let Some(output) = self.active_output() else {
                    return;
                };
                let at = event.position_transformed(super::output_logical_size(&output));
                let from = self.last_physical_position.replace(at).unwrap_or(at);
                let changed = self
                    .remote_input
                    .note_motion(at.x - from.x, at.y - from.y, now);
                return self.after_remote_input_change(changed);
            }
            _ => false,
        };
        if takes_over {
            self.pause_remote_input();
        }
    }

    fn after_remote_input_change(&mut self, changed: bool) {
        if !changed {
            return;
        }
        tracing::info!("Remote input: {:?}", self.remote_input.state());
        self.last_physical_position = None;
        if !self.remote_input.is_active() {
            for button in std::mem::take(&mut self.remote_buttons) {
                self.dispatch_input_event::<RemoteBackend>(InputEvent::PointerButton {
                    event: RemoteButton {
                        button,
                        state: ButtonState::Released,
                    },
                });
            }
            let seat = self.seat.clone();
            driftwm::protocols::virtual_keyboard::release_held_keys(self, &seat, client_is_remote);
        }
        self.mark_all_dirty();
    }

    /// Put the pointer at `at`, a point of the output layout, by the path of a
    /// mouse, which crosses outputs and respects pointer constraints.
    fn remote_pointer_to(&mut self, at: Point<f64, Logical>) {
        let Some(output) = self.active_output() else {
            return;
        };
        let canvas = self.seat.get_pointer().unwrap().current_location();
        let (camera, zoom, origin) = {
            let os = super::output_state(&output);
            (os.camera, os.zoom, os.layout_position)
        };
        let from =
            driftwm::canvas::canvas_to_screen(driftwm::canvas::CanvasPos(canvas), camera, zoom).0
                + origin.to_f64();
        // Its remainder is the mouse's; this position is exact.
        self.relative_motion_carry = None;
        self.dispatch_input_event::<RemoteBackend>(InputEvent::PointerMotion {
            event: RemoteMotion { delta: at - from },
        });
    }

    /// The part of the layout an absolute position of `device` spans.
    fn remote_pointer_area(
        &self,
        device: &VirtualPointerDevice,
    ) -> Option<Rectangle<f64, Logical>> {
        let area = |output: &smithay::output::Output| {
            Rectangle::new(
                super::output_state(output).layout_position,
                super::output_logical_size(output),
            )
        };
        match device.output() {
            Some(output) => Some(area(&output)),
            None => self
                .space
                .outputs()
                .map(area)
                .reduce(|all, one| all.merge(one)),
        }
        .map(|area| area.to_f64())
    }
}

fn client_of(device: &VirtualPointerDevice) -> Option<Client> {
    device.wl_seat()?.client()
}

impl VirtualPointerHandler for DriftWm {
    fn process_virtual_pointer_event(&mut self, event: InputEvent<VirtualPointerBackend>) {
        if let InputEvent::DeviceAdded { device } = &event {
            if let Some(client) = client_of(device)
                && let Some(data) = client.get_data::<ClientState>()
            {
                data.is_remote.store(true, Ordering::Relaxed);
            }
            return;
        }
        if !self.remote_input.is_active() || self.session_lock.is_locked() {
            return;
        }
        match event {
            InputEvent::PointerMotionAbsolute { event } => {
                let device = Event::device(&event);
                if client_of(&device).is_none() {
                    return;
                }
                if let Some(area) = self.remote_pointer_area(&device) {
                    let within = event.position_transformed(area.size.to_i32_round());
                    self.remote_pointer_to(area.loc + within);
                }
            }
            InputEvent::PointerMotion { event } => {
                if client_of(&Event::device(&event)).is_some() {
                    self.dispatch_input_event::<VirtualPointerBackend>(InputEvent::PointerMotion {
                        event,
                    });
                }
            }
            InputEvent::PointerButton { event } => {
                let button = event.button_code();
                // A release of a button the user's takeover already released
                // must not reach whatever they are doing now.
                let counts = match event.state() {
                    ButtonState::Pressed => {
                        client_of(&Event::device(&event)).is_some()
                            && self.remote_buttons.insert(button)
                    }
                    ButtonState::Released => self.remote_buttons.remove(&button),
                };
                if counts {
                    self.dispatch_input_event::<VirtualPointerBackend>(InputEvent::PointerButton {
                        event,
                    });
                }
            }
            InputEvent::PointerAxis { event } => {
                if client_of(&Event::device(&event)).is_some() {
                    self.dispatch_input_event::<VirtualPointerBackend>(InputEvent::PointerAxis {
                        event,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Events the compositor makes on a remote client's behalf: smithay's own can
/// only be built from a request.
struct RemoteBackend;

#[derive(PartialEq, Eq, Hash)]
struct RemoteDevice;

impl Device for RemoteDevice {
    fn id(&self) -> String {
        "remote-input".into()
    }

    fn name(&self) -> String {
        "remote input".into()
    }

    fn has_capability(&self, capability: DeviceCapability) -> bool {
        capability == DeviceCapability::Pointer
    }

    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }

    fn syspath(&self) -> Option<std::path::PathBuf> {
        None
    }
}

struct RemoteMotion {
    delta: Point<f64, Logical>,
}

struct RemoteButton {
    button: u32,
    state: ButtonState,
}

impl Event<RemoteBackend> for RemoteMotion {
    fn time(&self) -> InputTime {
        monotonic_time()
    }

    fn device(&self) -> RemoteDevice {
        RemoteDevice
    }
}

impl Event<RemoteBackend> for RemoteButton {
    fn time(&self) -> InputTime {
        monotonic_time()
    }

    fn device(&self) -> RemoteDevice {
        RemoteDevice
    }
}

impl PointerMotionEvent<RemoteBackend> for RemoteMotion {
    fn delta_x(&self) -> f64 {
        self.delta.x
    }

    fn delta_y(&self) -> f64 {
        self.delta.y
    }

    fn delta_x_unaccel(&self) -> f64 {
        self.delta.x
    }

    fn delta_y_unaccel(&self) -> f64 {
        self.delta.y
    }
}

impl PointerButtonEvent<RemoteBackend> for RemoteButton {
    fn button_code(&self) -> u32 {
        self.button
    }

    fn state(&self) -> ButtonState {
        self.state
    }
}

impl InputBackend for RemoteBackend {
    type Device = RemoteDevice;
    type PointerMotionEvent = RemoteMotion;
    type PointerButtonEvent = RemoteButton;
    type KeyboardKeyEvent = UnusedEvent;
    type PointerAxisEvent = UnusedEvent;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}
