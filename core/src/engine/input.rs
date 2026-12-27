//! Raw controller state from the host (host/jg_core.h JgInput, same layout). The game's MyInput is ported
//! on top of this; per the user's rule the Wii U build is always in gamepad mode.

pub const BTN_A: u32 = 1 << 0;
pub const BTN_B: u32 = 1 << 1;
pub const BTN_X: u32 = 1 << 2;
pub const BTN_Y: u32 = 1 << 3;
pub const BTN_L: u32 = 1 << 4;
pub const BTN_R: u32 = 1 << 5;
pub const BTN_ZL: u32 = 1 << 6;
pub const BTN_ZR: u32 = 1 << 7;
pub const BTN_PLUS: u32 = 1 << 8;
pub const BTN_MINUS: u32 = 1 << 9;
pub const BTN_UP: u32 = 1 << 10;
pub const BTN_DOWN: u32 = 1 << 11;
pub const BTN_LEFT: u32 = 1 << 12;
pub const BTN_RIGHT: u32 = 1 << 13;
pub const BTN_STICKL: u32 = 1 << 14;
pub const BTN_STICKR: u32 = 1 << 15;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawInput {
    pub buttons: u32,
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub lt: f32,
    pub rt: f32,
    pub touch: u32,
    pub tx: f32,
    pub ty: f32,
}

#[derive(Default, Clone, Copy)]
pub struct InputState {
    pub cur: RawInput,
    pub prev: RawInput,
}

thread_local! {
    pub(crate) static RAW: core::cell::Cell<RawInput> = const { core::cell::Cell::new(RawInput {
        buttons: 0, lx: 0.0, ly: 0.0, rx: 0.0, ry: 0.0, lt: 0.0, rt: 0.0, touch: 0, tx: 0.0, ty: 0.0 }) };
    static STATE: core::cell::Cell<InputState> = const { core::cell::Cell::new(InputState {
        cur: RawInput { buttons: 0, lx: 0.0, ly: 0.0, rx: 0.0, ry: 0.0, lt: 0.0, rt: 0.0, touch: 0, tx: 0.0, ty: 0.0 },
        prev: RawInput { buttons: 0, lx: 0.0, ly: 0.0, rx: 0.0, ry: 0.0, lt: 0.0, rt: 0.0, touch: 0, tx: 0.0, ty: 0.0 } }) };
}

// ---------------------------------------------------------------- GamePad -> Unity keys (PORTING.md table)
//
// The pad is folded into Unity's KeyCodes, so the game's own Input calls (GetButton("Interact"),
// GetKeyDown(KeyCode.Escape), GetMouseButtonDown(0)...) answer from it through the Input Manager table.
//   A / ZR  = mouse 0 (Interact, advance text: Return, E)
//   ZL / R  = mouse 1, left alt (ShakeFlashlight)
//   L / LS  = mouse 2, left shift (Run)
//   B       = space (Jump)
//   +       = escape (hold to leave a level, as on PC)

fn pad_key(k: i32, b: u32) -> bool {
    use key_code::*;
    let mask = match k {
        _ if k == MOUSE0 => BTN_A | BTN_ZR,
        _ if k == MOUSE0 + 1 => BTN_ZL | BTN_R,
        _ if k == MOUSE0 + 2 => BTN_L | BTN_STICKL,
        RETURN => BTN_A | BTN_ZR,
        LEFT_ALT => BTN_ZL | BTN_R,
        LEFT_SHIFT => BTN_L | BTN_STICKL,
        SPACE => BTN_B,
        ESCAPE => BTN_PLUS,
        // KeyCode.E (Interactions.cs).
        101 => BTN_A | BTN_ZR,
        _ => 0,
    };
    b & mask != 0
}

/// Stick dead zone (radial).
pub const STICK_DEAD: f32 = 0.18;
/// "Mouse X" / "Mouse Y" axis units per second at full right stick. MouseLook turns XSensitivity (2) degrees
/// per unit, so this is 160 deg/s across and 110 deg/s up and down at the default Mouse Sensitivity option.
pub const LOOK_RATE_X: f32 = 80.0;
pub const LOOK_RATE_Y: f32 = 55.0;

/// Radial dead zone, rescaled so the range past it covers 0..1.
pub fn dead_zone(v: glam::Vec2) -> glam::Vec2 {
    let l = v.length();
    if l < STICK_DEAD { return glam::Vec2::ZERO; }
    v * (((l - STICK_DEAD) / (1.0 - STICK_DEAD)).min(1.0) / l)
}

/// The right stick as this frame's mouse-axis movement: scaled by the frame's (unscaled) time, so turning
/// speed does not depend on the frame rate, with a finer response near the centre.
fn stick_look() -> glam::Vec2 {
    let v = dead_zone(right_stick());
    let l = v.length();
    if l == 0.0 { return glam::Vec2::ZERO; }
    let curve = v * l.powf(0.6);
    let dt = super::time::unscaled_delta_time().clamp(0.0, 0.1);
    glam::Vec2::new(curve.x * LOOK_RATE_X, curve.y * LOOK_RATE_Y) * dt
}

pub(crate) fn begin_frame(raw: RawInput, _dt: f32) {
    STATE.with(|s| {
        let mut v = s.get();
        v.prev = v.cur;
        v.cur = raw;
        s.set(v)
    });
    EXT.with(|x| {
        let mut e = x.get();
        e.prev_keys = e.cur.keys;
        e.cur = e.pending;
        x.set(e);
    });
}

// ---------------------------------------------------------------- keyboard, accelerometer, wheel (host extras)
//
// What the host reports besides the controller (`jg_ext_input_ptr`, written before each tick): the keyboard
// as a bit set over Unity's KeyCode values (the PC host fills it from the real keyboard in live runs; the
// Wii U has no keyboard and leaves it empty), the accelerometer in g (Unity's Input.acceleration axes; zero on
// a device without one, as Unity reports on desktops) and the mouse wheel in notches (+ = away from the user).

/// Host extras, same layout as host/jg_core.h JgExtInput.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ExtInput {
    /// Bit k of keys[k / 32] = KeyCode k held.
    pub keys: [u32; 16],
    pub accel: [f32; 3],
    pub scroll: f32,
    /// The mouse cursor in GamePad pixels (854x480, y down); negative = no cursor (Wii U, scripted runs).
    pub cursor: [f32; 2],
}

pub const NO_CURSOR: [f32; 2] = [-1.0, -1.0];

#[derive(Clone, Copy, Default)]
struct ExtState {
    pending: ExtInput,
    cur: ExtInput,
    prev_keys: [u32; 16],
}

thread_local! {
    static EXT: core::cell::Cell<ExtState> = const { core::cell::Cell::new(ExtState {
        pending: ExtInput { keys: [0; 16], accel: [0.0; 3], scroll: 0.0, cursor: NO_CURSOR },
        cur: ExtInput { keys: [0; 16], accel: [0.0; 3], scroll: 0.0, cursor: NO_CURSOR },
        prev_keys: [0; 16] }) };
}

/// The PC mouse cursor in screen pixels (y up, like Input.mousePosition), None without one.
pub fn cursor_screen() -> Option<glam::Vec2> {
    let c = EXT.with(|x| x.get()).cur.cursor;
    if c[0] < 0.0 || c[1] < 0.0 { return None; }
    let (w, h) = super::render::screen_size();
    Some(super::ui::events::drc_to_tv(glam::Vec2::new(c[0], c[1]), w as f32, h as f32))
}

/// The host's extras for the next tick (lib.rs jg_tick).
pub fn set_ext(e: ExtInput) { EXT.with(|x| { let mut s = x.get(); s.pending = e; x.set(s); }); }

fn key_bit(keys: &[u32; 16], k: i32) -> bool { (0..512).contains(&k) && keys[k as usize / 32] & (1 << (k as u32 % 32)) != 0 }

/// UnityEngine.KeyCode values (the ones with a key behind them).
pub mod key_code {
    pub const NONE: i32 = 0;
    pub const BACKSPACE: i32 = 8;
    pub const TAB: i32 = 9;
    pub const CLEAR: i32 = 12;
    pub const RETURN: i32 = 13;
    pub const PAUSE: i32 = 19;
    pub const ESCAPE: i32 = 27;
    pub const SPACE: i32 = 32;
    pub const QUOTE: i32 = 39;
    pub const COMMA: i32 = 44;
    pub const MINUS: i32 = 45;
    pub const PERIOD: i32 = 46;
    pub const SLASH: i32 = 47;
    /// Alpha0..Alpha9 = 48..57.
    pub const ALPHA0: i32 = 48;
    pub const SEMICOLON: i32 = 59;
    pub const EQUALS: i32 = 61;
    pub const LEFT_BRACKET: i32 = 91;
    pub const BACKSLASH: i32 = 92;
    pub const RIGHT_BRACKET: i32 = 93;
    pub const BACK_QUOTE: i32 = 96;
    /// A..Z = 97..122.
    pub const A: i32 = 97;
    pub const DELETE: i32 = 127;
    /// Keypad0..Keypad9 = 256..265.
    pub const KEYPAD0: i32 = 256;
    pub const KEYPAD_PERIOD: i32 = 266;
    pub const KEYPAD_DIVIDE: i32 = 267;
    pub const KEYPAD_MULTIPLY: i32 = 268;
    pub const KEYPAD_MINUS: i32 = 269;
    pub const KEYPAD_PLUS: i32 = 270;
    pub const KEYPAD_ENTER: i32 = 271;
    pub const KEYPAD_EQUALS: i32 = 272;
    pub const UP_ARROW: i32 = 273;
    pub const DOWN_ARROW: i32 = 274;
    pub const RIGHT_ARROW: i32 = 275;
    pub const LEFT_ARROW: i32 = 276;
    pub const INSERT: i32 = 277;
    pub const HOME: i32 = 278;
    pub const END: i32 = 279;
    pub const PAGE_UP: i32 = 280;
    pub const PAGE_DOWN: i32 = 281;
    /// F1..F15 = 282..296.
    pub const F1: i32 = 282;
    pub const NUMLOCK: i32 = 300;
    pub const CAPS_LOCK: i32 = 301;
    pub const SCROLL_LOCK: i32 = 302;
    pub const RIGHT_SHIFT: i32 = 303;
    pub const LEFT_SHIFT: i32 = 304;
    pub const RIGHT_CONTROL: i32 = 305;
    pub const LEFT_CONTROL: i32 = 306;
    pub const RIGHT_ALT: i32 = 307;
    pub const LEFT_ALT: i32 = 308;
    pub const RIGHT_COMMAND: i32 = 309;
    pub const LEFT_COMMAND: i32 = 310;
    pub const LEFT_WINDOWS: i32 = 311;
    pub const RIGHT_WINDOWS: i32 = 312;
    pub const ALT_GR: i32 = 313;
    pub const HELP: i32 = 315;
    pub const PRINT: i32 = 316;
    pub const SYS_REQ: i32 = 317;
    pub const BREAK: i32 = 318;
    pub const MENU: i32 = 319;
    /// Mouse0..Mouse6 = 323..329.
    pub const MOUSE0: i32 = 323;
}

/// Unity's key name (`Input.GetKey("left shift")`, InputManager button names) -> KeyCode; None = Unity's
/// ArgumentException "Input Key named: <name> is unknown".
pub fn key_from_name(name: &str) -> Option<i32> {
    use key_code::*;
    let n = name;
    let b = n.as_bytes();
    if b.len() == 1 {
        let c = b[0];
        return match c {
            b'a'..=b'z' => Some(c as i32),
            b'0'..=b'9' => Some(c as i32),
            b' ' => Some(SPACE),
            b'\'' | b',' | b'-' | b'.' | b'/' | b';' | b'=' | b'[' | b'\\' | b']' | b'`' => Some(c as i32),
            b'!' | b'"' | b'#' | b'$' | b'&' | b'(' | b')' | b'*' | b'+' | b':' | b'<' | b'>' | b'?' | b'@' | b'^' | b'_' => Some(c as i32),
            _ => None,
        };
    }
    if let Some(rest) = n.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        return match rest {
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => Some(KEYPAD0 + (rest.as_bytes()[0] - b'0') as i32),
            "." => Some(KEYPAD_PERIOD),
            "/" => Some(KEYPAD_DIVIDE),
            "*" => Some(KEYPAD_MULTIPLY),
            "-" => Some(KEYPAD_MINUS),
            "+" => Some(KEYPAD_PLUS),
            "=" => Some(KEYPAD_EQUALS),
            _ => None,
        };
    }
    if let Some(f) = n.strip_prefix('f') {
        if let Ok(i) = f.parse::<i32>() { if (1..=15).contains(&i) { return Some(F1 + i - 1); } }
    }
    if let Some(m) = n.strip_prefix("mouse ") {
        if let Ok(i) = m.parse::<i32>() { if (0..=6).contains(&i) { return Some(MOUSE0 + i); } }
    }
    Some(match n {
        "backspace" => BACKSPACE,
        "tab" => TAB,
        "clear" => CLEAR,
        "return" => RETURN,
        "pause" => PAUSE,
        "escape" => ESCAPE,
        "space" => SPACE,
        "delete" => DELETE,
        "enter" => KEYPAD_ENTER,
        "equals" => KEYPAD_EQUALS,
        "up" => UP_ARROW,
        "down" => DOWN_ARROW,
        "right" => RIGHT_ARROW,
        "left" => LEFT_ARROW,
        "insert" => INSERT,
        "home" => HOME,
        "end" => END,
        "page up" => PAGE_UP,
        "page down" => PAGE_DOWN,
        "numlock" => NUMLOCK,
        "caps lock" => CAPS_LOCK,
        "scroll lock" => SCROLL_LOCK,
        "right shift" => RIGHT_SHIFT,
        "left shift" => LEFT_SHIFT,
        "right ctrl" => RIGHT_CONTROL,
        "left ctrl" => LEFT_CONTROL,
        "right alt" => RIGHT_ALT,
        "left alt" => LEFT_ALT,
        "right cmd" => RIGHT_COMMAND,
        "left cmd" => LEFT_COMMAND,
        "left super" => LEFT_WINDOWS,
        "right super" => RIGHT_WINDOWS,
        "alt gr" => ALT_GR,
        "help" => HELP,
        "print screen" => PRINT,
        "sys req" => SYS_REQ,
        "break" => BREAK,
        "menu" => MENU,
        _ => return None,
    })
}

/// (held this frame, held last frame) of a key: the keyboard, or the pad button that stands for it.
fn key_state(k: i32) -> (bool, bool) {
    let e = EXT.with(|x| x.get());
    let s = state();
    (key_bit(&e.cur.keys, k) || pad_key(k, s.cur.buttons), key_bit(&e.prev_keys, k) || pad_key(k, s.prev.buttons))
}
fn mouse_key(k: i32) -> Option<i32> { (key_code::MOUSE0..key_code::MOUSE0 + 7).contains(&k).then(|| k - key_code::MOUSE0) }
/// `Input.GetKey(KeyCode)`.
pub fn get_key(k: i32) -> bool {
    if let Some(b) = mouse_key(k) { return get_mouse_button(b); }
    key_state(k).0
}
/// `Input.GetKeyDown(KeyCode)`.
pub fn get_key_down(k: i32) -> bool {
    if let Some(b) = mouse_key(k) { return get_mouse_button_down(b); }
    let (c, p) = key_state(k);
    c && !p
}
/// `Input.GetKeyUp(KeyCode)`.
pub fn get_key_up(k: i32) -> bool {
    if let Some(b) = mouse_key(k) { return get_mouse_button_up(b); }
    let (c, p) = key_state(k);
    !c && p
}fn named(name: &str) -> i32 {
    key_from_name(name).unwrap_or_else(|| panic!("ArgumentException: Input Key named: {name} is unknown"))
}
/// `Input.GetKey(string)` (throws ArgumentException on an unknown key name, like Unity).
pub fn get_key_named(name: &str) -> bool { get_key(named(name)) }
/// `Input.GetKeyDown(string)`.
pub fn get_key_down_named(name: &str) -> bool { get_key_down(named(name)) }
/// `Input.GetKeyUp(string)`.
pub fn get_key_up_named(name: &str) -> bool { get_key_up(named(name)) }
/// `Input.anyKey` / `Input.anyKeyDown` (keyboard keys and mouse buttons).
pub fn any_key() -> bool {
    let e = EXT.with(|x| x.get());
    e.cur.keys.iter().any(|w| *w != 0) || mouse().held.iter().any(|h| *h) || state().cur.buttons != 0
}
pub fn any_key_down() -> bool {
    let e = EXT.with(|x| x.get());
    e.cur.keys.iter().zip(e.prev_keys.iter()).any(|(c, p)| c & !p != 0) || mouse().down.iter().any(|d| *d) || (state().cur.buttons & !state().prev.buttons) != 0
}

/// `Input.inputString`: the characters typed this frame (keys that went down), '\b' for Backspace and '\n'
/// for Return / keypad Enter, letters upper case while a Shift key is held.
// PORT: the host reports keys, not the OS's text input, so the characters come from a US layout (shifted
// digits and punctuation are not produced; Caps Lock is ignored).
pub fn input_string() -> String {
    use key_code::*;
    // The keyboard only: a pad button types nothing.
    let e = EXT.with(|x| x.get());
    let shift = key_bit(&e.cur.keys, LEFT_SHIFT) || key_bit(&e.cur.keys, RIGHT_SHIFT);
    let mut s = String::new();
    for k in 0..512 {
        if !(key_bit(&e.cur.keys, k) && !key_bit(&e.prev_keys, k)) { continue; }
        match k {
            BACKSPACE => s.push('\u{8}'),
            RETURN | KEYPAD_ENTER => s.push('\n'),
            SPACE => s.push(' '),
            97..=122 => s.push(if shift { (k as u8 - 32) as char } else { k as u8 as char }),
            48..=57 | QUOTE | COMMA | MINUS | PERIOD | SLASH | SEMICOLON | EQUALS | LEFT_BRACKET | BACKSLASH | RIGHT_BRACKET | BACK_QUOTE => s.push(k as u8 as char),
            256..=265 => s.push((b'0' + (k - KEYPAD0) as u8) as char),
            KEYPAD_PERIOD => s.push('.'),
            KEYPAD_DIVIDE => s.push('/'),
            KEYPAD_MULTIPLY => s.push('*'),
            KEYPAD_MINUS => s.push('-'),
            KEYPAD_PLUS => s.push('+'),
            KEYPAD_EQUALS => s.push('='),
            _ => {}
        }
    }
    s
}

/// `Input.acceleration` (g; zero without an accelerometer, as Unity reports on desktop players).
pub fn acceleration() -> glam::Vec3 { let a = EXT.with(|x| x.get()).cur.accel; glam::Vec3::new(a[0], a[1], a[2]) }

/// The project's Input Manager buttons (Tattletail's ProjectSettings/InputManager.asset):
/// (name, positive key, alt positive key).
const BUTTONS: [(&str, &str, &str); 6] = [
    ("Interact", "", "mouse 0"),
    ("ShakeFlashlight", "left alt", "mouse 1"),
    ("Run", "left shift", "mouse 2"),
    ("Jump", "space", ""),
    ("Submit", "enter", "space"),
    ("Cancel", "escape", ""),
];

fn button_keys(name: &str) -> Vec<i32> {
    match BUTTONS.iter().find(|b| b.0 == name) {
        Some(b) => [b.1, b.2].iter().filter(|k| !k.is_empty()).filter_map(|k| key_from_name(k)).collect(),
        None => panic!("ArgumentException: Input Button {name} is not setup."),
    }
}
/// `Input.GetButton(name)`.
pub fn get_button(name: &str) -> bool {
    // Submit / Cancel are the pad's A / B here (space, their keyboard key, is the pad's B).
    match name { "Submit" if held(BTN_A) => true, "Cancel" if held(BTN_B) => true, "Submit" => get_key(key_code::KEYPAD_ENTER), _ => button_keys(name).into_iter().any(get_key) }
}
/// `Input.GetButtonDown(name)`.
pub fn get_button_down(name: &str) -> bool {
    match name { "Submit" if pressed(BTN_A) => true, "Cancel" if pressed(BTN_B) => true, "Submit" => get_key_down(key_code::KEYPAD_ENTER), _ => button_keys(name).into_iter().any(get_key_down) }
}
/// `Input.GetButtonUp(name)`.
pub fn get_button_up(name: &str) -> bool {
    match name { "Submit" if released(BTN_A) => true, "Cancel" if released(BTN_B) => true, "Submit" => get_key_up(key_code::KEYPAD_ENTER), _ => button_keys(name).into_iter().any(get_key_up) }
}

/// A key axis (Horizontal / Vertical): the left stick, else the keys.
fn move_axis(x: bool) -> f32 {
    use key_code::*;
    let s = dead_zone(left_stick());
    let v = if x { s.x } else { s.y };
    if v != 0.0 { return v.clamp(-1.0, 1.0); }
    let (neg, pos) = if x { ([LEFT_ARROW, A], [RIGHT_ARROW, 100]) } else { ([DOWN_ARROW, 115], [UP_ARROW, 119]) };
    (pos.iter().any(|k| get_key(*k)) as i32 - neg.iter().any(|k| get_key(*k)) as i32) as f32
}

/// `Input.GetAxis(name)`: Horizontal / Vertical = left stick (or keys); Mouse X / Mouse Y = right stick
/// (time-scaled, see LOOK_RATE_X) plus a GamePad touch drag (pointer movement x 0.1); the buttons read 0 / 1.
// PORT: the key axes' gravity / sensitivity ramp is for keyboards; the stick is analog and read as is.
pub fn get_axis(name: &str) -> f32 {
    match name {
        "Horizontal" => move_axis(true),
        "Vertical" => move_axis(false),
        "Mouse X" => mouse_axis().x + stick_look().x,
        "Mouse Y" => mouse_axis().y + stick_look().y,
        "Mouse ScrollWheel" => mouse_scroll_delta().y * MOUSE_AXIS_SENSITIVITY,
        _ if BUTTONS.iter().any(|b| b.0 == name) => if get_button(name) { 1.0 } else { 0.0 },
        _ => panic!("ArgumentException: Input Axis {name} is not setup."),
    }
}
/// `Input.GetAxisRaw(name)` (the same here: nothing is smoothed).
pub fn get_axis_raw(name: &str) -> f32 { get_axis(name) }
// ---------------------------------------------------------------- touches (Input.touches)

/// `UnityEngine.TouchPhase`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TouchPhase {
    #[default]
    Began = 0,
    Moved = 1,
    Stationary = 2,
    Ended = 3,
    Canceled = 4,
}
impl TouchPhase {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Moved,
            2 => Self::Stationary,
            3 => Self::Ended,
            4 => Self::Canceled,
            _ => Self::Began,
        }
    }
}

/// `UnityEngine.Touch`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Touch {
    pub finger_id: i32,
    /// Screen pixels, y up.
    pub position: glam::Vec2,
    pub delta_position: glam::Vec2,
    pub delta_time: f32,
    pub tap_count: i32,
    pub phase: TouchPhase,
}

/// `Input.touches`: the GamePad touchscreen (PC host: the left mouse button) is one finger, as on the phone
/// the game was made for (Android also simulates the mouse from it, which `mouse()` does): Began on the press
/// frame, Moved while held and moving, Stationary while held still, Ended on the release frame.
pub fn touches() -> Vec<Touch> {
    let m = mouse();
    let phase = if m.down[0] {
        TouchPhase::Began
    } else if m.held[0] {
        if m.delta != glam::Vec2::ZERO { TouchPhase::Moved } else { TouchPhase::Stationary }
    } else if m.up[0] {
        TouchPhase::Ended
    } else {
        return Vec::new();
    };
    let delta = if phase == TouchPhase::Began { glam::Vec2::ZERO } else { m.delta };
    vec![Touch { finger_id: 0, position: m.pos, delta_position: delta, delta_time: super::time::unscaled_delta_time(), tap_count: 1, phase }]
}
/// `Input.touchCount`.
pub fn touch_count() -> i32 { touches().len() as i32 }
/// `Input.GetTouch(i)` (Unity throws for an index out of range).
pub fn get_touch(i: i32) -> Touch {
    let t = touches();
    *t.get(i.max(0) as usize).filter(|_| i >= 0).unwrap_or_else(|| panic!("ArgumentException: Index out of bounds (Input.GetTouch({i}))"))
}

// ---------------------------------------------------------------- mouse (= the GamePad touchscreen)
//
// UnityEngine.Input's mouse for the port: the GamePad touch is the left button at the touched point, mapped
// from the GamePad screen (854x480, y down) to TV pixels (y up) like the UI pointer (ui::events::drc_to_tv),
// so Input.mousePosition and the EventSystem agree. Release = button up; the position stays where the
// finger left (a mouse stays where it was). `RawInput.touch` bit 0 = touch / PC left mouse button, bit 1 =
// the PC host's right mouse button (the Wii U never sets it). A touch held still for LONG_PRESS seconds on a
// UI object that reads the right button in a PointerClick trigger (the inventory items' right-click menu)
// turns into a right press (button 0 up, button 1 down; its release is the right click; see
// ui::events::press_target_info). The wheel comes from the host extras below (PC mouse wheel; none on Wii U).
// Cursor.lockState / visible never stop the position from following the touch (a locked Unity cursor sits
// in the middle of the screen; the Wii U has no cursor, so the touch always points).

pub const TOUCH_LEFT: u32 = 1;
pub const TOUCH_RIGHT: u32 = 2;
/// Seconds a still touch must be held to become a right click.
pub const LONG_PRESS: f32 = 0.5;
/// TV pixels a touch may move and still count as held still (EventSystem.pixelDragThreshold).
pub const LONG_PRESS_SLOP: f32 = 10.0;
/// Unity's default "Mouse X" / "Mouse Y" input axis sensitivity (Input Manager: 0.1 per pixel).
pub const MOUSE_AXIS_SENSITIVITY: f32 = 0.1;

#[derive(Clone, Copy, Debug, Default)]
pub struct MouseState {
    /// Input.mousePosition (TV pixels, y up).
    pub pos: glam::Vec2,
    /// Movement since the last frame while a button is held (pixels).
    pub delta: glam::Vec2,
    pub held: [bool; 2],
    pub down: [bool; 2],
    pub up: [bool; 2],
    /// A button went down this frame / since then: where and when (unscaled time).
    pub press_pos: glam::Vec2,
    pub press_time: f32,
    /// The finger moved more than LONG_PRESS_SLOP since the press.
    pub moved: bool,
    /// The press landed on a UI object (no camera look from that touch: "Mouse X/Y" stay 0).
    pub press_over_ui: bool,
    /// The press landed on a UI object whose click handler reads the right button.
    pub press_wants_right: bool,
    /// This frame's release ends a long press turned into a right press (a right click).
    pub long_press_right: bool,
    /// Some pointer has been reported since the start.
    pub seen: bool,
    /// Touch bits waiting a frame before their button goes down (update_mouse).
    pub pending: u32,
    /// This press turned into a right press (long press).
    pub converted: bool,
}

thread_local! {
    static MOUSE: core::cell::Cell<MouseState> = const { core::cell::Cell::new(MouseState {
        pos: glam::Vec2::ZERO, delta: glam::Vec2::ZERO, held: [false; 2], down: [false; 2], up: [false; 2],
        press_pos: glam::Vec2::ZERO, press_time: 0.0, moved: false, press_over_ui: false, press_wants_right: false,
        long_press_right: false, seen: false, pending: 0, converted: false }) };
}

/// After `begin_frame` and `time::begin_frame` (engine tick): this frame's mouse from the touch bits.
pub(crate) fn update_mouse() {
    let st = state();
    let (w, h) = crate::engine::render::screen_size();
    let now = crate::engine::time::unscaled_time();
    let mut m = MOUSE.with(|c| c.get());
    let raw_bits = st.cur.touch & (TOUCH_LEFT | TOUCH_RIGHT);
    let prev_pos = m.pos;
    let any_before = m.held[0] || m.held[1];
    if raw_bits != 0 {
        m.pos = crate::engine::ui::events::drc_to_tv(glam::Vec2::new(st.cur.tx, st.cur.ty), w as f32, h as f32);
        m.seen = true;
    }
    // A finger lands somewhere new at once, where a mouse would have moved there first: the first frame of a
    // touch only moves the pointer (hover: PointerEnter, the inventory's hover text follows), the button goes
    // down the frame after (even if the finger is already up again: then it comes up one frame later).
    let bits = if m.pending != 0 {
        let b = m.pending;
        m.pending = 0;
        b
    } else if !any_before && raw_bits != 0 {
        m.pending = raw_bits;
        0
    } else {
        raw_bits
    };
    if !any_before && bits != 0 {
        m.press_pos = m.pos;
        m.press_time = now;
        m.moved = false;
        m.converted = false;
        let (over_ui, wants_right) = crate::engine::ui::events::press_target_info(m.pos);
        m.press_over_ui = over_ui;
        m.press_wants_right = wants_right && bits == TOUCH_LEFT;
    }
    if bits != 0 && (m.pos - m.press_pos).length() >= LONG_PRESS_SLOP { m.moved = true; }
    // A long press on a right-click reader: once held still for LONG_PRESS the press becomes a right press
    // (button 0 up, button 1 down; button 1 comes up with the finger, and that release is the right click).
    if bits == TOUCH_LEFT && !m.converted && m.press_wants_right && !m.moved && now - m.press_time >= LONG_PRESS {
        m.converted = true;
    }
    let mut bits = bits;
    if m.converted && bits != 0 { bits = TOUCH_RIGHT; }
    let held = [bits & TOUCH_LEFT != 0, bits & TOUCH_RIGHT != 0];
    m.down = [held[0] && !m.held[0], held[1] && !m.held[1]];
    m.up = [!held[0] && m.held[0], !held[1] && m.held[1]];
    m.delta = if any_before && bits != 0 { m.pos - prev_pos } else { glam::Vec2::ZERO };
    m.long_press_right = m.converted && m.up[1];
    if bits == 0 && !any_before { m.converted = false; }
    m.held = held;
    MOUSE.with(|c| c.set(m));
}

pub fn mouse() -> MouseState { MOUSE.with(|c| c.get()) }
/// Input.mousePosition (TV pixels, y up; the last touched point after a release).
pub fn mouse_position() -> glam::Vec2 { mouse().pos }
/// Input.GetMouseButton(b): 0 = touch or A / ZR, 1 = right click (long touch) or ZL / R, 2 = L / left stick
/// click. (`mouse()` stays the pointer alone, so pad buttons click nothing on screen by themselves.)
pub fn get_mouse_button(b: i32) -> bool { pad_mouse(b).0 || ((0..2).contains(&b) && mouse().held[b as usize]) }
pub fn get_mouse_button_down(b: i32) -> bool { let (c, p) = pad_mouse(b); (c && !p) || ((0..2).contains(&b) && mouse().down[b as usize]) }
pub fn get_mouse_button_up(b: i32) -> bool { let (c, p) = pad_mouse(b); (!c && p) || ((0..2).contains(&b) && mouse().up[b as usize]) }
fn pad_mouse(b: i32) -> (bool, bool) {
    if !(0..3).contains(&b) { return (false, false); }
    let s = state();
    (pad_key(key_code::MOUSE0 + b, s.cur.buttons), pad_key(key_code::MOUSE0 + b, s.prev.buttons))
}/// Input.mouseScrollDelta: the host's wheel notches this frame (the PC host's mouse wheel; the Wii U has none).
pub fn mouse_scroll_delta() -> glam::Vec2 { glam::Vec2::new(0.0, EXT.with(|x| x.get()).cur.scroll) }
/// Input.GetAxis("Mouse X") / ("Mouse Y"): the touch's movement this frame times Unity's default 0.1, only
/// for a touch that started on the 3D view (not on a UI object), like a mouse moving the camera.
pub fn mouse_axis() -> glam::Vec2 {
    let m = mouse();
    if m.press_over_ui || !(m.held[0] || m.held[1]) { return glam::Vec2::ZERO; }
    m.delta * MOUSE_AXIS_SENSITIVITY
}

/// Test hook: forget the mouse (a fresh core).
#[cfg(test)]
pub(crate) fn reset_mouse() { MOUSE.with(|c| c.set(MouseState::default())); }

pub fn state() -> InputState { STATE.with(|s| s.get()) }
pub fn held(b: u32) -> bool { state().cur.buttons & b != 0 }
pub fn buttons_now() -> u32 { state().cur.buttons }
pub fn pressed(b: u32) -> bool { let s = state(); s.cur.buttons & b != 0 && s.prev.buttons & b == 0 }
pub fn released(b: u32) -> bool { let s = state(); s.cur.buttons & b == 0 && s.prev.buttons & b != 0 }
pub fn left_stick() -> glam::Vec2 { let s = state().cur; glam::Vec2::new(s.lx, s.ly) }
pub fn right_stick() -> glam::Vec2 { let s = state().cur; glam::Vec2::new(s.rx, s.ry) }
