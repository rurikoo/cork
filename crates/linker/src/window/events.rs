#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WindowEvent {
    Resized {
        width: i32,
        height: i32,
        dpi_scale: f32,
    },
    FocusChanged(bool),
    CloseRequested,
    PointerMoved {
        x: f32,
        y: f32,
    },
    PointerRelativeMoved {
        dx: f32,
        dy: f32,
    },
    PointerLockChanged(bool),
    PointerButton {
        button: MouseButton,
        pressed: bool,
    },
    PointerWheel {
        delta: f32,
    },
    PointerReset,
    Key {
        scancode: u32,
        keysym: u32,
        pressed: bool,
        repeat: bool,
        text: Option<String>,
        modifiers: KeyModifiers,
    },
    KeyboardReset,
    TextCommit {
        session: u64,
        text: String,
    },
}
