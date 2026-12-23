//! D1.3b: keyboard, focus, Vietnamese input and the visual matrix through the production UI with a
//! real runner. It sends real keys, so it needs an unlocked desktop reserved for the run:
//! `cargo test -p apollo-desktop --features interactive --test native_a11y`.
//!
//! `APOLLO_A11Y_OUT` names a folder for the screenshots and the reading order.

#[cfg(windows)]
#[path = "a11y/cdp.rs"]
mod cdp;
#[cfg(windows)]
mod common;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "goal/decisions.rs"]
mod decisions;
#[cfg(windows)]
#[allow(dead_code, unused_imports)]
#[path = "keyboard/input.rs"]
mod input;
#[cfg(windows)]
#[path = "a11y/keys.rs"]
mod keys;
#[cfg(windows)]
#[path = "a11y/matrix.rs"]
mod matrix;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "goal/scenarios.rs"]
mod scenarios;
#[cfg(windows)]
#[allow(dead_code, unused_imports)]
#[path = "settings/scenarios.rs"]
mod settings;
#[cfg(windows)]
#[path = "production_ui/ui.rs"]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(&[
        ("a11y_matrix_welcome", matrix::welcome),
        ("a11y_matrix_english", matrix::english),
        ("a11y_matrix_vietnamese", matrix::vietnamese),
        ("a11y_keyboard_journey_and_focus_return", keys::journey),
        ("a11y_alt_digit_targets", keys::alt_digits),
        ("a11y_real_pointer", keys::real_pointer),
        ("a11y_vietnamese_input", keys::vietnamese),
        (
            "a11y_input_mode_restored_on_failure",
            keys::input_mode_restored,
        ),
        ("a11y_matrix_blocking_panels", matrix::blocking),
    ])
}

#[cfg(not(windows))]
fn main() {}
