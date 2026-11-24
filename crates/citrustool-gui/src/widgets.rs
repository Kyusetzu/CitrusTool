//! The Material 3 components the views draw with, each taking the [`Tokens`] of its seed and
//! theme: buttons, chips, the segmented button, switch, slider, search pill, list row, card and
//! tabs. Each answers the pointer with M3 state layers and shows a ring on keyboard focus.

use eframe::egui::Color32;

use crate::look::{HOVER, PRESSED};

/// The Material state layer over a control: its content colour at 8 % while hovered and 12 %
/// while pressed, so a fill that never changes still answers the pointer.
pub fn state_layer(content: Color32, hovered: bool, pressed: bool) -> Option<Color32> {
    let opacity = match (hovered, pressed) {
        (_, true) => PRESSED,
        (true, false) => HOVER,
        (false, false) => return None,
    };
    Some(content.gamma_multiply(opacity))
}
