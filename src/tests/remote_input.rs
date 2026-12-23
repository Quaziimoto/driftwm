//! A program's virtual pointer and keyboard (`state::remote_input`): they count
//! only while the user allows it, and the user's own input takes over at once
//! with nothing left held.

use driftwm::remote_input::{RemoteInputCommand, RemoteInputState};
use smithay::input::keyboard::xkb;
use smithay::utils::Point;
use wayland_client::protocol::wl_pointer;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use super::client::{ClientId, KeyboardEvent};
use super::input_backend::{
    FakeDevice, key_press, key_release, pointer_relative_motion, pointer_to_screen, press,
    screen_of,
};
use super::virtual_keyboard::compile_keymap;
use super::{Fixture, map_window, pointer_focus, server_surface, window_by_app_id};
use crate::state::StageWindow;

const LEFT: u32 = 0x110;
const KEY_A: u32 = 30;
const KEY_B: u32 = 48;
const SHIFT: u32 = 1;
const SIZE: (u16, u16) = (1920, 1080);

struct Scene {
    f: Fixture,
    app: ClientId,
    robot: ClientId,
    pointer: ZwlrVirtualPointerV1,
    /// The middle of the app's window on the screen.
    middle: (u32, u32),
}

fn scene() -> Scene {
    let mut f = Fixture::new();
    f.add_output(1, SIZE);
    let app = f.add_client();
    let robot = f.add_client();
    map_window(&mut f, app, "app", (400, 300));
    let window = window_by_app_id(&mut f, "app").unwrap();
    let at = f
        .state()
        .stage
        .position_of(&StageWindow::Client(window))
        .unwrap();
    let screen = screen_of(&mut f, at.to_f64() + Point::from((200.0, 150.0)));
    pointer_to_screen(&mut f, &FakeDevice::mouse(), Point::from((5.0, 5.0)));
    let pointer = f.client(robot).create_virtual_pointer(true);
    f.roundtrip(robot);
    let mut scene = Scene {
        f,
        app,
        robot,
        pointer,
        middle: (screen.x as u32, screen.y as u32),
    };
    assert!(
        !scene.over_app(),
        "precondition: the pointer starts elsewhere"
    );
    scene
}

impl Scene {
    fn set(&mut self, command: RemoteInputCommand) -> RemoteInputState {
        self.f.state().set_remote_input(command).unwrap()
    }

    fn state(&mut self) -> RemoteInputState {
        self.f.state().remote_input.state()
    }

    fn settle(&mut self) {
        self.f.roundtrip(self.robot);
        self.f.roundtrip(self.app);
    }

    fn move_to(&mut self, (x, y): (u32, u32)) {
        self.pointer
            .motion_absolute(1, x, y, SIZE.0.into(), SIZE.1.into());
        self.pointer.frame();
        self.settle();
    }

    fn button(&mut self, state: wl_pointer::ButtonState) {
        self.pointer.button(1, LEFT, state);
        self.pointer.frame();
        self.settle();
    }

    fn app_buttons(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.f.client(self.app).state.pointer_buttons)
    }

    fn over_app(&mut self) -> bool {
        let app = server_surface(&window_by_app_id(&mut self.f, "app").unwrap());
        pointer_focus(&mut self.f) == Some(app)
    }

    /// Hold the left button over the app through the virtual pointer.
    fn drag(&mut self) {
        self.set(RemoteInputCommand::Start);
        self.move_to(self.middle);
        self.button(wl_pointer::ButtonState::Pressed);
        assert_eq!(self.app_buttons(), [(LEFT, 1)], "precondition: held");
    }

    fn keyboard(&mut self, of: ClientId) -> ZwpVirtualKeyboardV1 {
        let keyboard = self.f.client(of).create_virtual_keyboard();
        let text = compile_keymap("us").get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        self.f.client(of).virtual_keyboard_keymap(&keyboard, &text);
        self.f.roundtrip(of);
        self.f.client(self.app).drain_keyboard_events();
        keyboard
    }

    fn app_keys(&mut self) -> Vec<(u32, u32)> {
        self.f.roundtrip(self.app);
        self.f
            .client(self.app)
            .drain_keyboard_events()
            .into_iter()
            .filter_map(|event| match event {
                KeyboardEvent::Key { key, state } => Some((key, state)),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn a_program_moves_and_clicks_only_while_allowed() {
    let mut s = scene();
    s.move_to(s.middle);
    s.button(wl_pointer::ButtonState::Pressed);
    s.button(wl_pointer::ButtonState::Released);
    assert!(!s.over_app() && s.app_buttons().is_empty(), "off");

    s.set(RemoteInputCommand::Start);
    s.move_to(s.middle);
    assert!(s.over_app());
    s.button(wl_pointer::ButtonState::Pressed);
    s.button(wl_pointer::ButtonState::Released);
    assert_eq!(s.app_buttons(), [(LEFT, 1), (LEFT, 0)]);

    s.set(RemoteInputCommand::Stop);
    s.move_to((5, 5));
    assert!(s.over_app(), "a move after stopping goes nowhere");
}

#[test]
fn an_absolute_position_lands_on_the_exact_pixel() {
    let mut s = scene();
    s.set(RemoteInputCommand::Start);
    for at in [(7, 9), (1900, 1000), s.middle] {
        s.move_to(at);
        let pointer = s.f.state().seat.get_pointer().unwrap().current_location();
        let on_screen = screen_of(&mut s.f, pointer);
        assert!(
            (on_screen.x - f64::from(at.0)).abs() < 0.01
                && (on_screen.y - f64::from(at.1)).abs() < 0.01,
            "asked for {at:?}, got {on_screen:?}"
        );
    }
}

#[test]
fn an_absolute_position_spans_every_output() {
    let mut s = scene();
    s.f.add_output(2, SIZE);
    s.set(RemoteInputCommand::Start);
    let second =
        s.f.state()
            .space
            .outputs()
            .map(|o| (o.clone(), crate::state::output_state(o).layout_position))
            .find(|(_, at)| at.x > 0)
            .expect("the second output is right of the first");
    s.pointer.motion_absolute(1, 3, 1, 4, 2);
    s.pointer.frame();
    s.settle();
    assert_eq!(s.f.state().active_output(), Some(second.0));
}

#[test]
fn a_key_press_during_a_drag_releases_the_button_and_drops_the_rest() {
    let mut s = scene();
    s.drag();
    key_press(&mut s.f, KEY_A);
    key_release(&mut s.f, KEY_A);
    s.settle();
    assert_eq!(s.state(), RemoteInputState::Paused);
    assert_eq!(s.app_buttons(), [(LEFT, 0)]);

    s.button(wl_pointer::ButtonState::Released);
    s.move_to((5, 5));
    assert!(s.app_buttons().is_empty(), "its late release is dropped");
    assert!(s.over_app(), "so is its next move");

    s.set(RemoteInputCommand::Resume);
    s.move_to((5, 5));
    assert!(!s.over_app(), "it goes on once resumed");
}

#[test]
fn a_nudged_mouse_does_not_pause_and_a_moved_one_does() {
    let mut s = scene();
    let mouse = FakeDevice::mouse();
    s.set(RemoteInputCommand::Start);
    pointer_relative_motion(&mut s.f, &mouse, Point::from((2.0, 0.0)));
    assert_eq!(s.state(), RemoteInputState::Active);
    pointer_relative_motion(&mut s.f, &mouse, Point::from((40.0, 0.0)));
    assert_eq!(s.state(), RemoteInputState::Paused);

    s.set(RemoteInputCommand::Resume);
    pointer_to_screen(&mut s.f, &mouse, Point::from((100.0, 100.0)));
    assert_eq!(
        s.state(),
        RemoteInputState::Active,
        "one position is no travel"
    );
    pointer_to_screen(&mut s.f, &mouse, Point::from((150.0, 100.0)));
    assert_eq!(s.state(), RemoteInputState::Paused);
}

#[test]
fn the_users_click_takes_over_and_reaches_the_app() {
    let mut s = scene();
    s.set(RemoteInputCommand::Start);
    s.move_to(s.middle);
    press(&mut s.f, &FakeDevice::mouse(), LEFT);
    s.settle();
    assert_eq!(s.state(), RemoteInputState::Paused);
    assert_eq!(s.app_buttons(), [(LEFT, 1)]);
}

#[test]
fn locking_stops_it_and_it_cannot_start_while_locked() {
    let mut s = scene();
    s.drag();
    s.f.client(s.app).lock_session();
    s.settle();
    assert!(s.f.state().session_lock.is_locked(), "precondition: locked");
    assert_eq!(s.state(), RemoteInputState::Off);
    assert!(s.f.state().remote_buttons.is_empty());
    assert!(
        s.f.state()
            .set_remote_input(RemoteInputCommand::Start)
            .is_err()
    );
    assert_eq!(s.state(), RemoteInputState::Off);
}

#[test]
fn a_program_that_dies_leaves_no_button_held() {
    let mut s = scene();
    s.drag();
    s.f.kill_client(s.robot);
    s.f.pump(4);
    s.f.roundtrip(s.app);
    assert_eq!(s.app_buttons(), [(LEFT, 0)]);
    assert!(s.f.state().held_buttons.is_empty());
}

#[test]
fn a_virtual_pointer_without_a_seat_is_ignored() {
    let mut s = scene();
    s.set(RemoteInputCommand::Start);
    s.pointer = s.f.client(s.robot).create_virtual_pointer(false);
    s.move_to(s.middle);
    assert!(!s.over_app());
}

#[test]
fn a_pause_lets_go_of_the_programs_keys_and_modifiers() {
    let mut s = scene();
    let robot = s.robot;
    let keyboard = s.keyboard(robot);
    s.f.client(robot)
        .virtual_keyboard_key(&keyboard, 1, KEY_A, true);
    s.f.roundtrip(robot);
    assert!(s.app_keys().is_empty(), "off");

    s.set(RemoteInputCommand::Start);
    s.f.client(robot)
        .virtual_keyboard_modifiers(&keyboard, SHIFT);
    s.f.client(robot)
        .virtual_keyboard_key(&keyboard, 2, KEY_A, true);
    s.f.roundtrip(robot);
    assert_eq!(s.app_keys(), [(KEY_A, 1)]);

    s.set(RemoteInputCommand::Pause);
    s.f.roundtrip(s.app);
    let events = s.f.client(s.app).drain_keyboard_events();
    assert!(events.contains(&KeyboardEvent::Key {
        key: KEY_A,
        state: 0
    }));
    assert_eq!(
        events.iter().rev().find_map(|event| match event {
            KeyboardEvent::Modifiers { mods_depressed, .. } => Some(*mods_depressed),
            _ => None,
        }),
        Some(0),
        "Shift must not stay down for the user's next key: {events:?}"
    );

    s.f.client(robot)
        .virtual_keyboard_key(&keyboard, 3, KEY_B, true);
    s.f.roundtrip(robot);
    assert!(s.app_keys().is_empty(), "paused");
}

#[test]
fn an_on_screen_keyboard_types_whatever_the_state() {
    let mut s = scene();
    let osk = s.f.add_client();
    let keyboard = s.keyboard(osk);
    for command in [
        RemoteInputCommand::Stop,
        RemoteInputCommand::Start,
        RemoteInputCommand::Pause,
    ] {
        s.set(command);
        s.f.client(osk)
            .virtual_keyboard_key(&keyboard, 1, KEY_A, true);
        s.f.client(osk)
            .virtual_keyboard_key(&keyboard, 2, KEY_A, false);
        s.f.roundtrip(osk);
        assert_eq!(s.app_keys(), [(KEY_A, 1), (KEY_A, 0)], "{command:?}");
    }
}

#[test]
fn the_default_keys_resume_and_stop_it() {
    const LEFT_META: u32 = 125;
    const LEFT_CTRL: u32 = 29;
    const KEY_R: u32 = 19;
    const KEY_ESC: u32 = 1;
    let mut s = scene();
    s.set(RemoteInputCommand::Start);
    super::input_backend::combo(&mut s.f, &[LEFT_META, LEFT_CTRL, KEY_R]);
    assert_eq!(s.state(), RemoteInputState::Active);
    super::input_backend::combo(&mut s.f, &[LEFT_META, LEFT_CTRL, KEY_ESC]);
    assert_eq!(s.state(), RemoteInputState::Off);
    super::input_backend::combo(&mut s.f, &[LEFT_META, LEFT_CTRL, KEY_R]);
    assert_eq!(s.state(), RemoteInputState::Off, "resuming never starts it");
}

#[test]
fn the_command_reads_and_changes_it() {
    use crate::ipc::protocol::{Request, Response};
    let mut s = scene();
    for (command, state) in [
        (None, RemoteInputState::Off),
        (Some(RemoteInputCommand::Start), RemoteInputState::Active),
        (Some(RemoteInputCommand::Pause), RemoteInputState::Paused),
        (None, RemoteInputState::Paused),
        (Some(RemoteInputCommand::Resume), RemoteInputState::Active),
        (Some(RemoteInputCommand::Stop), RemoteInputState::Off),
    ] {
        assert_eq!(
            crate::ipc::dispatch(Request::RemoteInput(command), s.f.state()),
            Ok(Response::RemoteInput(state)),
            "{command:?}"
        );
    }
}

/// On the screen itself, over a window and past the edges of the frame.
#[test]
#[ignore = "needs Mesa surfaceless EGL; run with --include-ignored"]
fn a_frame_shows_who_has_control() {
    use super::canvas_edge_pixels::{frame, scene, teardown};
    let _gl = super::gl::lock();
    const NOTHING: [u8; 4] = [0, 0, 0, 0];
    const ORANGE: [u8; 4] = [255, 115, 0, 255];
    const GRAY: [u8; 4] = [140, 140, 140, 255];
    let toml = "[background]\ntype = \"none\"\n";
    let Some((mut f, output)) = scene(toml, (300, 200), 1.5) else {
        return;
    };
    for (command, color) in [
        (RemoteInputCommand::Stop, NOTHING),
        (RemoteInputCommand::Start, ORANGE),
        (RemoteInputCommand::Pause, GRAY),
        (RemoteInputCommand::Stop, NOTHING),
    ] {
        f.state().set_remote_input(command).unwrap();
        let img = frame(&mut f, &output);
        let is = |x: u32, y: u32, want: [u8; 4]| {
            let got = img.get_pixel(x, y).0;
            assert!(
                got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
                "{command:?} at ({x}, {y}): {got:?}, not {want:?}"
            );
        };
        for (x, y) in [
            (0, 0),
            (299, 199),
            (150, 5),
            (150, 194),
            (5, 100),
            (294, 100),
        ] {
            is(x, y, color);
        }
        for (x, y) in [(150, 6), (150, 193), (6, 100), (293, 100), (150, 100)] {
            is(x, y, NOTHING);
        }
    }
    teardown(f, &output);
}
