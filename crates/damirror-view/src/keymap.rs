//! Composable, precedence-ordered keyboard binding extension point
//! (`KeyPattern`, `KeySequence`, `KeyBinding`, `KeymapFacet`, [`keymap`]).
//!
//! Mirrors CodeMirror 6's `keymap` facet: plugins (such as `damirror-commands`)
//! register single-stroke bindings (`"Mod-z"`) or multi-stroke key chords
//! (`"Ctrl-k Ctrl-s"`, `"Mod-k Mod-0"`) at any [`Precedence`](damirror_state::Precedence),
//! and commands return `bool` (`true` = handled / stop propagation, `false` = fall
//! through to lower-precedence bindings or native OS/IME input).

use std::sync::Arc;

use damirror_state::{Extension, Facet, facet_of};
use gpui::{Context, Keystroke, Window};

use crate::view::EditorView;

/// Command executed when a [`KeyBinding`] matches a keystroke or key chord.
///
/// Returning `true` consumes the keystroke; returning `false` allows lower-precedence
/// keymaps (or native OS/IME input) to handle it.
pub type CommandFn =
    Arc<dyn Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) -> bool + Send + Sync>;

/// A parsed single-keystroke pattern (e.g. `"Mod-z"`, `"Mod-Shift-z"`, `"Alt-Left"`, `"Enter"`).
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

        if spec == " " {
            pat.key = "space".to_owned();
            return pat;
        }
        if spec == "-" {
            pat.key = "-".to_owned();
            return pat;
        }

        // Handle bindings whose key itself is `-` (e.g. `"Mod--"`, `"Mod-Shift--"`).
        let (mod_prefix, explicit_key) = if let Some(prefix) = spec.strip_suffix("--") {
            (prefix, Some("-"))
        } else {
            (spec, None)
        };

        let parts: Vec<&str> = mod_prefix.split('-').collect();
        for (i, raw) in parts.iter().enumerate() {
            let lower = raw.trim().to_ascii_lowercase();
            let is_key = explicit_key.is_none() && i + 1 == parts.len();
            if !is_key {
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
        if let Some(k) = explicit_key {
            pat.key = k.to_owned();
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

/// A parsed sequence of one or more [`KeyPattern`]s representing either a single
/// keystroke (`"Mod-z"`) or a whitespace-separated multi-stroke chord (`"Ctrl-k Ctrl-s"`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeySequence(pub Vec<KeyPattern>);

impl KeySequence {
    /// Parses a single shortcut (`"Mod-z"`) or whitespace-separated chord (`"Ctrl-k Ctrl-s"`).
    pub fn parse(spec: &str) -> Self {
        if spec == " " {
            return Self(vec![KeyPattern::parse(" ")]);
        }
        let strokes: Vec<KeyPattern> = spec
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(KeyPattern::parse)
            .collect();
        Self(strokes)
    }

    /// Number of keystrokes in this sequence.
    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if this sequence contains no strokes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns `true` if `strokes` matches the entire sequence exactly.
    pub fn matches(&self, strokes: &[Keystroke]) -> bool {
        !self.0.is_empty()
            && self.0.len() == strokes.len()
            && self
                .0
                .iter()
                .zip(strokes.iter())
                .all(|(pat, ks)| pat.matches(ks))
    }

    /// Returns `true` if `strokes` is a non-empty strict prefix of this chord
    /// (i.e. more keystrokes are needed to complete it).
    pub fn is_strict_prefix(&self, strokes: &[Keystroke]) -> bool {
        !strokes.is_empty()
            && self.0.len() > strokes.len()
            && self
                .0
                .iter()
                .zip(strokes.iter())
                .all(|(pat, ks)| pat.matches(ks))
    }
}

/// A keybinding pairing a single [`KeyPattern`] or multi-stroke [`KeySequence`] with a [`CommandFn`].
#[derive(Clone)]
pub struct KeyBinding {
    /// First stroke of the binding (retained for inspection and backwards compatibility).
    pub pattern: KeyPattern,
    /// Full keystroke sequence (length 1 for single-stroke bindings, 2+ for chords).
    pub sequence: KeySequence,
    pub run: CommandFn,
}

impl KeyBinding {
    /// Creates a binding matching `spec` — either a single shortcut (e.g. `"Mod-z"`,
    /// `"Shift-Left"`, `"Enter"`) or a whitespace-separated chord (e.g. `"Ctrl-k Ctrl-s"`,
    /// `"Mod-k Mod-0"`).
    pub fn new(
        spec: &str,
        run: impl Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) -> bool
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let sequence = KeySequence::parse(spec);
        let pattern = sequence
            .0
            .first()
            .cloned()
            .unwrap_or_else(|| KeyPattern::parse(spec));
        Self {
            pattern,
            sequence,
            run: Arc::new(run),
        }
    }

    /// Returns `true` if this is a single-stroke binding matching `ks`.
    #[inline]
    pub fn matches(&self, ks: &Keystroke) -> bool {
        self.sequence.len() == 1 && self.sequence.0[0].matches(ks)
    }

    /// Returns `true` if `strokes` completes this binding's full sequence.
    #[inline]
    pub fn matches_sequence(&self, strokes: &[Keystroke]) -> bool {
        self.sequence.matches(strokes)
    }

    /// Returns `true` if `strokes` is a valid non-empty strict prefix of this chord.
    #[inline]
    pub fn is_prefix_for(&self, strokes: &[Keystroke]) -> bool {
        self.sequence.is_strict_prefix(strokes)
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
    use gpui::Modifiers;

    #[test]
    fn parses_key_patterns_cleanly() {
        let p = KeyPattern::parse("Mod-Shift-Z");
        assert!(p.mod_key);
        assert!(p.shift);
        assert!(!p.alt);
        assert_eq!(p.key, "z");

        let arrow = KeyPattern::parse("Alt-ArrowLeft");
        assert!(arrow.alt);
        assert_eq!(arrow.key, "left");

        let zoom_out = KeyPattern::parse("Mod--");
        assert!(zoom_out.mod_key);
        assert_eq!(zoom_out.key, "-");

        let shift_minus = KeyPattern::parse("Mod-Shift--");
        assert!(shift_minus.mod_key && shift_minus.shift);
        assert_eq!(shift_minus.key, "-");

        let bare_minus = KeyPattern::parse("-");
        assert!(!bare_minus.mod_key);
        assert_eq!(bare_minus.key, "-");
    }

    #[test]
    fn parses_and_matches_multi_stroke_chords() {
        let seq = KeySequence::parse("Ctrl-k Ctrl-s");
        assert_eq!(seq.len(), 2);

        let ctrl_k = Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: "k".into(),
            key_char: None,
        };
        let ctrl_s = Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: "s".into(),
            key_char: None,
        };

        assert!(seq.is_strict_prefix(std::slice::from_ref(&ctrl_k)));
        assert!(!seq.matches(std::slice::from_ref(&ctrl_k)));
        assert!(seq.matches(&[ctrl_k.clone(), ctrl_s.clone()]));
        assert!(!seq.is_strict_prefix(&[ctrl_k, ctrl_s]));
    }
}
