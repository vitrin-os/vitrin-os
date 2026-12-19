// SPDX-License-Identifier: Apache-2.0
//! Keyboard input through libxkbcommon, loaded at run time.
//!
//! The reference shim generates its keymap (`shim/src/seat.c`): a keysym an
//! agent types is bound to a free keycode on demand, and the new keymap is
//! sent to the app before the key that needs it. So the app must read
//! `wl_keyboard.keymap` every time it arrives and look every key up in the
//! keymap it has now; a fixed layout table would type the wrong letters.
//! libxkbcommon is the library every Wayland client does that with.
//! `xkbcommon-dl` opens it with `dlopen`, so building the demo needs no C
//! headers; running it needs `libxkbcommon.so.0`, which the shim links too.

use std::ffi::{c_char, CString};
use std::os::fd::OwnedFd;

use xkbcommon_dl::{
    xkb_context, xkb_context_flags, xkb_keymap, xkb_keymap_compile_flags, xkb_keymap_format,
    xkb_state, xkbcommon_option, XkbCommon,
};

pub struct Keyboard {
    lib: &'static XkbCommon,
    context: *mut xkb_context,
    keymap: *mut xkb_keymap,
    state: *mut xkb_state,
}

/// What one key press means.
pub struct Press {
    pub keysym: u32,
    /// The text the key types, empty for a key that types none.
    pub text: String,
}

impl Keyboard {
    pub fn new() -> Option<Self> {
        let lib = xkbcommon_option()?;
        // SAFETY: a plain constructor; null is checked.
        let context = unsafe { (lib.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS) };
        if context.is_null() {
            return None;
        }
        Some(Self {
            lib,
            context,
            keymap: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
        })
    }

    /// Replaces the keymap with the one `wl_keyboard.keymap` sent: `size`
    /// bytes of `fd`, NUL included. A keymap that does not compile leaves
    /// the old one in place.
    pub fn set_keymap(&mut self, fd: OwnedFd, size: u32) -> bool {
        let Ok(map) = (unsafe {
            // SAFETY: a private read-only mapping of the file the compositor
            // handed over, unmapped below before it is dropped.
            rustix::mm::mmap(
                std::ptr::null_mut(),
                size as usize,
                rustix::mm::ProtFlags::READ,
                rustix::mm::MapFlags::PRIVATE,
                &fd,
                0,
            )
        }) else {
            return false;
        };
        // SAFETY: `map` is `size` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(map.cast::<u8>(), size as usize) };
        let text = CString::new(bytes.split(|b| *b == 0).next().unwrap_or_default().to_vec());
        // SAFETY: the mapping made above, unmapped once.
        unsafe {
            let _ = rustix::mm::munmap(map, size as usize);
        }
        let Ok(text) = text else { return false };
        // SAFETY: `text` is a NUL-terminated keymap string; the results are
        // checked for null before use.
        unsafe {
            let keymap = (self.lib.xkb_keymap_new_from_string)(
                self.context,
                text.as_ptr() as *const c_char,
                xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            if keymap.is_null() {
                return false;
            }
            let state = (self.lib.xkb_state_new)(keymap);
            if state.is_null() {
                (self.lib.xkb_keymap_unref)(keymap);
                return false;
            }
            self.drop_keymap();
            self.keymap = keymap;
            self.state = state;
        }
        true
    }

    /// `wl_keyboard.modifiers`.
    pub fn set_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if self.state.is_null() {
            return;
        }
        // SAFETY: `state` is live.
        unsafe {
            (self.lib.xkb_state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
        }
    }

    /// Looks up an evdev keycode, as `wl_keyboard.key` carries it.
    pub fn press(&self, evdev: u32) -> Option<Press> {
        if self.state.is_null() {
            return None;
        }
        let code = evdev + 8;
        let mut buf = [0u8; 64];
        // SAFETY: `state` is live and `buf` has the length passed.
        let (keysym, n) = unsafe {
            (
                (self.lib.xkb_state_key_get_one_sym)(self.state, code),
                (self.lib.xkb_state_key_get_utf8)(
                    self.state,
                    code,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                ),
            )
        };
        let n = usize::try_from(n).unwrap_or(0).min(buf.len() - 1);
        let text = String::from_utf8_lossy(&buf[..n])
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        Some(Press { keysym, text })
    }

    fn drop_keymap(&mut self) {
        // SAFETY: each pointer is either null or owned by `self`.
        unsafe {
            if !self.state.is_null() {
                (self.lib.xkb_state_unref)(self.state);
            }
            if !self.keymap.is_null() {
                (self.lib.xkb_keymap_unref)(self.keymap);
            }
        }
        self.state = std::ptr::null_mut();
        self.keymap = std::ptr::null_mut();
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.drop_keymap();
        // SAFETY: the context is owned by `self`.
        unsafe { (self.lib.xkb_context_unref)(self.context) };
    }
}

/// The egui key a keysym is, for the keys a form uses.
pub fn egui_key(keysym: u32) -> Option<egui::Key> {
    use egui::Key;
    Some(match keysym {
        0xff08 => Key::Backspace,
        0xff09 => Key::Tab,
        0xff0d | 0xff8d => Key::Enter,
        0xff1b => Key::Escape,
        0xffff => Key::Delete,
        0xff50 => Key::Home,
        0xff57 => Key::End,
        0xff51 => Key::ArrowLeft,
        0xff52 => Key::ArrowUp,
        0xff53 => Key::ArrowRight,
        0xff54 => Key::ArrowDown,
        _ => return None,
    })
}
