//! Composable, precedence-ordered keyboard binding extension point
//! (`KeyPattern`, `KeyBinding`, `KeymapFacet`, [`keymap`]).
//!
//! Mirrors CodeMirror 6's `keymap` facet: plugins (such as `damirror-commands`)
//! register bindings at any [`Precedence`](damirror_state::Precedence), and
//! commands return `bool` (`true` = handled / stop propagation, `false` = fall
//! through to lower-precedence bindings or native OS/IME input).

use std::sync::Arc;

use damirror_state::{Extension, Facet, facet_of};
use gpui::{Context, Keystroke, Window};

use crate::view::EditorView;

/// Command executed when a [`KeyBinding`] matches a keystroke.
///
/// Returning `true` consumes the keystroke; returning `false` allows lower-precedence
/// keymaps (or native OS/IME input) to handle it.
pub type CommandFn =
    Arc<dyn Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) -> bool + Send + Sync>;

/// A parsed keystroke pattern (e.g. `"Mod-z"`, `"Mod-Shift-z"`, `"Alt-Left"`, `"Enter"`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyPattern {
    pub key: String,
    /// Platform-aware primary shortcut modifier (`Cmd` on macOS, `Ctrl` elsewhere).
    pub mod_key: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

impl KeyPattern {
    /// Parses a CodeMirror-style shortcut string (case-insensitive):
    /// - Modifiers: `Mod` (Cmd on macOS / Ctrl elsewhere), `Ctrl` / `Control`,
    ///   `Alt` / `Option`, `Shift`, `Cmd` / `Meta` / `Super`
    /// - Keys: `Left`/`ArrowLeft`, `Right`/`ArrowRight`, `Up`/`ArrowUp`, `Down`/`ArrowDown`,
    ///   `Enter`/`Return`, `Tab`, `Backspace`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`,
    ///   `Escape`/`Esc`, `Space`, or any character key (`a`..`z`, etc.).
    pub fn parse(spec: &str) -> Self {
        let mut pat = Self {
            key: String::new(),
            mod_key: false,
            control: false,
            alt: false,
            shift: false,
            platform: false,
        };

        let parts: Vec<&str> = spec.split('-').collect();
        for (i, raw) in parts.iter().enumerate() {
            let lower = raw.trim().to_ascii_lowercase();
            let is_last = i + 1 == parts.len();
            if !is_last {
                match lower.as_str() {
                    "mod" => pat.mod_key = true,
                    "ctrl" | "control" => pat.control = true,
                    "alt" | "opt" | "option" => pat.alt = true,
                    "shift" => pat.shift = true,
                    "cmd" | "meta" | "super" | "platform" => pat.platform = true,
                    _ => {}
                }
            } else {
                pat.key = normalize_key_name(&lower).to_owned();
            }
        }
        pat
    }

    /// Returns `true` if `ks` matches this key pattern on the current OS.
    ///
    /// On `wasm32`, a single binary serves both macOS and Windows/Linux browsers,
    /// so `Mod-*` accepts either `Cmd` (`platform`) or `Ctrl` (`control`).
    pub fn matches(&self, ks: &Keystroke) -> bool {
        let mods = &ks.modifiers;
        let mod_ok =
            if cfg!(target_arch = "wasm32") && self.mod_key && !self.platform && !self.control {
                mods.platform ^ mods.control
            } else {
                let expected_platform =
                    self.platform || (self.mod_key && cfg!(target_os = "macos"));
                let expected_control = self.control || (self.mod_key && !cfg!(target_os = "macos"));
                mods.platform == expected_platform && mods.control == expected_control
            };

        mod_ok
            && mods.alt == self.alt
            && mods.shift == self.shift
            && ks.key.eq_ignore_ascii_case(&self.key)
    }
}

fn normalize_key_name(key: &str) -> &str {
    match key {
        "arrowleft" => "left",
        "arrowright" => "right",
        "arrowup" => "up",
        "arrowdown" => "down",
        "return" => "enter",
        "esc" => "escape",
        " " => "space",
        other => other,
    }
}

/// A single keybinding pairing a [`KeyPattern`] with a [`CommandFn`].
#[derive(Clone)]
pub struct KeyBinding {
    pub pattern: KeyPattern,
    pub run: CommandFn,
}

impl KeyBinding {
    /// Creates a binding matching `spec` (e.g. `"Mod-z"`, `"Shift-Left"`, `"Enter"`).
    pub fn new(
        spec: &str,
        run: impl Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) -> bool
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            pattern: KeyPattern::parse(spec),
            run: Arc::new(run),
        }
    }

    /// Returns `true` if this binding matches `ks`.
    #[inline]
    pub fn matches(&self, ks: &Keystroke) -> bool {
        self.pattern.matches(ks)
    }
}

/// Facet collecting all active [`KeyBinding`]s ordered by `(Precedence, registration_order)`.
pub struct KeymapFacet;

impl Facet for KeymapFacet {
    type Input = Vec<KeyBinding>;
    type Output = Vec<KeyBinding>;

    fn combine(inputs: &[&Vec<KeyBinding>]) -> Vec<KeyBinding> {
        inputs.iter().flat_map(|v| (*v).iter().cloned()).collect()
    }
}

/// Registers a list of [`KeyBinding`]s as an [`Extension`].
pub fn keymap(bindings: impl IntoIterator<Item = KeyBinding>) -> Extension {
    facet_of::<KeymapFacet>(bindings.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_patterns_cleanly() {
        let p = KeyPattern::parse("Mod-Shift-Z");
        assert_eq!(p.key, "z");
        assert!(p.mod_key);
        assert!(p.shift);
        assert!(!p.alt);

        let arrow = KeyPattern::parse("Alt-ArrowLeft");
        assert_eq!(arrow.key, "left");
        assert!(arrow.alt);
    }
}
