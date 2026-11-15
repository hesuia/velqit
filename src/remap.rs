//! Platform-independent key remapping engine.
//!
//! The OS backend feeds every key event into [`Engine::handle`] and either lets the event
//! through or swallows it and injects the returned [`Action`]s instead. Supported rules:
//!
//! - `CapsLock` → `LCtrl`: plain key replacement.
//! - `Henkan+H` → `Left`: a non-modifier "prefix" key works as a layer while held. Tapping
//!   it alone still sends the key itself (or its own plain rule) on release.
//! - `Ctrl+H` → `Backspace`: modifiers in the trigger are released while the output is held.
//! - Output may carry modifiers (`Ctrl+Left`). For plain-key and prefix rules, modifiers held
//!   but not part of the trigger pass through, so `Shift+Henkan+H` gives `Shift+Left`. A rule
//!   with modifiers in its trigger needs exactly those modifiers: `Win+S` doesn't match
//!   `Win+Shift+S`, which goes to the OS untouched.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::keys::{self, Mods};
use crate::model::RemapRule;

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const WIN: u8 = 8;

/// Left/right virtual-key codes for each modifier bit.
const MOD_VKS: [(u8, [u16; 2]); 4] = [(CTRL, [0xA2, 0xA3]), (ALT, [0xA4, 0xA5]), (SHIFT, [0xA0, 0xA1]), (WIN, [0x5B, 0x5C])];

/// An unassigned key code, tapped before releasing Alt/Win so that the release doesn't
/// open the menu bar or the Start menu.
const MASK_KEY: u16 = 0xE8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Key event the user should be considered to be holding; report it back via
    /// [`Engine::observe`] when it comes through the hook.
    Out(u16, bool),
    /// Temporary modifier adjustment; must not be reported back.
    Temp(u16, bool),
}

#[derive(Clone, Debug)]
struct Rule {
    prefix: Option<u16>,
    mods: u8,
    key: u16,
    /// Output modifiers and key; `None` disables the key.
    out: Option<(u8, u16)>,
}

impl Rule {
    fn score(&self) -> u32 {
        self.prefix.map_or(0, |_| 8) + self.mods.count_ones()
    }
}

/// Undo information for an output that is currently held down.
struct Active {
    key: Option<u16>,
    pressed: Vec<u16>,
    released: Vec<u16>,
}

pub struct Engine {
    rules: Vec<Rule>,
    is_prefix: Vec<bool>,
    prefix_held: Vec<bool>,
    /// Whether another key was pressed while the prefix was held (suppresses its tap).
    prefix_used: Vec<bool>,
    active: Vec<Option<Active>>,
    /// Logical key state: physical events we let through plus our `Out` events.
    down: Vec<bool>,
    /// While paused, keys pass through untouched (except ones already being remapped,
    /// which finish normally so no output stays stuck).
    paused: bool,
}

fn mod_bits(m: Mods) -> u8 {
    (m.ctrl as u8 * CTRL) | (m.alt as u8 * ALT) | (m.shift as u8 * SHIFT) | (m.win as u8 * WIN)
}

fn is_modifier(vk: u16) -> bool {
    MOD_VKS.iter().any(|(_, vks)| vks.contains(&vk))
}

/// Parses rules, returning the valid ones and messages for the invalid ones.
fn compile(rules: &[RemapRule]) -> (Vec<Rule>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (i, r) in rules.iter().enumerate().filter(|(_, r)| r.enabled) {
        let res = parse_rule(r);
        match res {
            Ok(rule) => out.push(rule),
            Err(e) => errors.push(format!("リマップ{}: {e}", i + 1)),
        }
    }
    (out, errors)
}

fn parse_rule(r: &RemapRule) -> Result<Rule, String> {
    if r.from.trim().is_empty() {
        return Err("元キーが未入力です".into());
    }
    if r.to.trim().is_empty() {
        return Err("割り当て先が未入力です".into());
    }
    let from = keys::parse_combo(&r.from, true)?;
    let out = if r.to.trim().eq_ignore_ascii_case(keys::DISABLED) {
        None
    } else {
        let to = keys::parse_combo(&r.to, false)?;
        Some((mod_bits(to.mods), to.key))
    };
    Ok(Rule { prefix: from.prefix, mods: mod_bits(from.mods), key: from.key, out })
}

/// Checks a single rule, for live validation in the UI.
pub fn validate(r: &RemapRule) -> Result<(), String> {
    parse_rule(r).map(|_| ())
}

impl Engine {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            is_prefix: vec![false; 256],
            prefix_held: vec![false; 256],
            prefix_used: vec![false; 256],
            active: (0..256).map(|_| None).collect(),
            down: vec![false; 256],
            paused: false,
        }
    }

    /// Replaces the rules. Outputs that are currently held are still released correctly.
    pub fn set_rules(&mut self, rules: &[RemapRule]) -> Vec<String> {
        let (rules, errors) = compile(rules);
        self.is_prefix.fill(false);
        self.prefix_held.fill(false);
        for r in &rules {
            if let Some(p) = r.prefix {
                self.is_prefix[p as usize] = true;
            }
        }
        self.rules = rules;
        errors
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Whether any valid rule is installed.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn has_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    /// Releases every output currently held and forgets held prefixes. Used when key events
    /// stop reaching the engine (shutdown, capture, keyboard grab released), so that no
    /// injected key stays down.
    pub fn release_all(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        for i in 0..self.active.len() {
            if let Some(a) = self.active[i].take() {
                actions.extend(self.release(a));
            }
        }
        self.prefix_held.fill(false);
        for a in &actions {
            if let Action::Out(vk, down) = *a {
                self.observe(vk, down);
            }
        }
        actions
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Records an `Out` event of ours as it passes through the hook.
    pub fn observe(&mut self, vk: u16, down: bool) {
        self.down[vk as usize & 0xFF] = down;
    }

    /// Processes a physical key event. `None` lets it through; `Some` swallows it and
    /// asks for the given actions to be injected.
    pub fn handle(&mut self, vk: u16, down: bool) -> Option<Vec<Action>> {
        let i = vk as usize & 0xFF;
        if self.paused && self.active[i].is_none() && !self.prefix_held[i] {
            self.down[i] = down;
            return None;
        }
        let result = if down { self.key_down(i) } else { self.key_up(i) };
        if result.is_none() {
            self.down[i] = down;
        }
        result
    }

    fn key_down(&mut self, i: usize) -> Option<Vec<Action>> {
        if let Some(a) = &self.active[i] {
            // Auto-repeat of a mapped key.
            return Some(a.key.map(|k| vec![Action::Out(k, true)]).unwrap_or_default());
        }
        if self.prefix_held[i] {
            return Some(Vec::new());
        }
        let best = self.best_rule(i as u16, true);
        if let Some(rule) = best.filter(|r| r.prefix.is_some() || !self.is_prefix[i]) {
            self.mark_prefixes_used();
            let (actions, active) = self.press(&rule);
            self.active[i] = Some(active);
            return Some(actions);
        }
        if self.is_prefix[i] {
            self.prefix_held[i] = true;
            self.prefix_used[i] = false;
            return Some(Vec::new());
        }
        if !is_modifier(i as u16) {
            self.mark_prefixes_used();
        }
        None
    }

    fn key_up(&mut self, i: usize) -> Option<Vec<Action>> {
        if let Some(a) = self.active[i].take() {
            return Some(self.release(a));
        }
        if self.prefix_held[i] {
            self.prefix_held[i] = false;
            if self.prefix_used[i] {
                return Some(Vec::new());
            }
            // Tapped alone: behave like the key itself (or its plain rule).
            return Some(match self.best_rule(i as u16, false) {
                Some(rule) => {
                    let (mut actions, active) = self.press(&rule);
                    actions.extend(self.release(active));
                    actions
                }
                None => vec![Action::Out(i as u16, true), Action::Out(i as u16, false)],
            });
        }
        None
    }

    fn held_mods(&self) -> u8 {
        MOD_VKS.iter().filter(|(_, vks)| vks.iter().any(|&vk| self.down[vk as usize])).fold(0, |acc, (bit, _)| acc | bit)
    }

    /// The most specific rule for `vk` whose conditions are met.
    fn best_rule(&self, vk: u16, with_prefix: bool) -> Option<Rule> {
        let held = self.held_mods();
        self.rules
            .iter()
            .filter(|r| r.key == vk && r.mods & !held == 0)
            // A rule with modifiers in its trigger needs exactly those modifiers, so that
            // `Win+S` doesn't hijack `Win+Shift+S`. Plain rules let extra modifiers through.
            .filter(|r| r.mods == 0 || held & !r.mods == 0)
            .filter(|r| match r.prefix {
                Some(p) => with_prefix && self.prefix_held[p as usize],
                None => true,
            })
            .max_by_key(|r| r.score())
            .cloned()
    }

    fn mark_prefixes_used(&mut self) {
        for (used, held) in self.prefix_used.iter_mut().zip(&self.prefix_held) {
            *used |= *held;
        }
    }

    fn press(&self, rule: &Rule) -> (Vec<Action>, Active) {
        let mut actions = Vec::new();
        let mut active = Active { key: None, pressed: Vec::new(), released: Vec::new() };
        let Some((out_mods, out_key)) = rule.out else {
            return (actions, active);
        };
        let held = self.held_mods();
        let release = rule.mods & held & !out_mods;
        let press = out_mods & !held;
        if release & (ALT | WIN) != 0 {
            actions.extend([Action::Temp(MASK_KEY, true), Action::Temp(MASK_KEY, false)]);
        }
        for (bit, vks) in MOD_VKS {
            if release & bit != 0 {
                for vk in vks.into_iter().filter(|&vk| self.down[vk as usize]) {
                    actions.push(Action::Temp(vk, false));
                    active.released.push(vk);
                }
            }
            if press & bit != 0 {
                actions.push(Action::Temp(vks[0], true));
                active.pressed.push(vks[0]);
            }
        }
        actions.push(Action::Out(out_key, true));
        active.key = Some(out_key);
        (actions, active)
    }

    fn release(&self, a: Active) -> Vec<Action> {
        let mut actions: Vec<Action> = a.key.map(|k| Action::Out(k, false)).into_iter().collect();
        actions.extend(a.pressed.iter().rev().map(|&vk| Action::Temp(vk, false)));
        // Restore modifiers the user is still holding.
        actions.extend(a.released.iter().filter(|&&vk| self.down[vk as usize]).map(|&vk| Action::Temp(vk, true)));
        actions
    }
}

/// Records a key combination for the remap editor. Keys are swallowed while recording.
#[derive(Default)]
pub(super) struct Capture {
    pub keys: Vec<u16>,
    held: Vec<u16>,
    pub done: bool,
}

impl Capture {
    pub fn feed(&mut self, vk: u16, down: bool) {
        if self.done {
            return;
        }
        if down {
            if !self.held.contains(&vk) {
                self.held.push(vk);
                self.keys.retain(|&k| k != vk);
                self.keys.push(vk);
            }
        } else {
            self.held.retain(|&k| k != vk);
            // Ignore releases of keys that were already down when recording started.
            self.done = self.held.is_empty() && !self.keys.is_empty();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Action::{Out, Temp};
    use super::*;

    const HENKAN: u16 = 0x1C;
    const H: u16 = 0x48;
    const J: u16 = 0x4A;
    const LEFT: u16 = 0x25;
    const LCTRL: u16 = 0xA2;
    const LSHIFT: u16 = 0xA0;
    const BACK: u16 = 0x08;

    fn engine(rules: &[(&str, &str)]) -> Engine {
        let mut e = Engine::new();
        let rules: Vec<RemapRule> = rules.iter().map(|(f, t)| RemapRule { enabled: true, from: f.to_string(), to: t.to_string() }).collect();
        assert!(e.set_rules(&rules).is_empty());
        e
    }

    #[test]
    fn plain_remap() {
        let mut e = engine(&[("CapsLock", "LCtrl")]);
        assert_eq!(e.handle(0x14, true), Some(vec![Out(LCTRL, true)]));
        assert_eq!(e.handle(0x14, false), Some(vec![Out(LCTRL, false)]));
        assert_eq!(e.handle(H, true), None);
    }

    #[test]
    fn release_all_lets_go_of_held_outputs() {
        let mut e = engine(&[("CapsLock", "LCtrl"), ("Henkan+H", "Left")]);
        e.handle(0x14, true);
        e.handle(HENKAN, true);
        assert_eq!(e.release_all(), vec![Out(LCTRL, false)]);
        assert_eq!(e.release_all(), vec![]);
        // The orphaned key-ups pass through; the prefix no longer counts as held.
        assert_eq!(e.handle(0x14, false), None);
        assert_eq!(e.handle(HENKAN, false), None);
        assert_eq!(e.handle(H, true), None);
    }

    #[test]
    fn paused_passes_through_but_finishes_held_keys() {
        let mut e = engine(&[("CapsLock", "LCtrl"), ("Henkan+H", "Left")]);
        e.set_paused(true);
        assert_eq!(e.handle(0x14, true), None);
        assert_eq!(e.handle(0x14, false), None);
        assert_eq!(e.handle(HENKAN, true), None);
        assert_eq!(e.handle(H, true), None);
        e.handle(H, false);
        e.handle(HENKAN, false);
        e.set_paused(false);
        // A key pressed before pausing still releases its remapped output.
        assert_eq!(e.handle(0x14, true), Some(vec![Out(LCTRL, true)]));
        e.set_paused(true);
        assert_eq!(e.handle(0x14, false), Some(vec![Out(LCTRL, false)]));
    }

    #[test]
    fn prefix_layer() {
        let mut e = engine(&[("Henkan+H", "Left")]);
        assert_eq!(e.handle(HENKAN, true), Some(vec![]));
        assert_eq!(e.handle(HENKAN, true), Some(vec![]), "prefix auto-repeat is swallowed");
        assert_eq!(e.handle(H, true), Some(vec![Out(LEFT, true)]));
        assert_eq!(e.handle(H, true), Some(vec![Out(LEFT, true)]), "auto-repeat");
        assert_eq!(e.handle(H, false), Some(vec![Out(LEFT, false)]));
        assert_eq!(e.handle(HENKAN, false), Some(vec![]), "used prefix doesn't tap");
        // Without the prefix, H is untouched.
        assert_eq!(e.handle(H, true), None);
    }

    #[test]
    fn prefix_tap_and_unmapped_keys() {
        let mut e = engine(&[("Henkan+H", "Left")]);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(HENKAN, false), Some(vec![Out(HENKAN, true), Out(HENKAN, false)]));

        // An unmapped key passes through and suppresses the tap.
        e.handle(HENKAN, true);
        assert_eq!(e.handle(J, true), None);
        assert_eq!(e.handle(J, false), None);
        assert_eq!(e.handle(HENKAN, false), Some(vec![]));
    }

    #[test]
    fn prefix_tap_uses_plain_rule() {
        let mut e = engine(&[("Henkan+H", "Left"), ("Henkan", "Enter")]);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(HENKAN, false), Some(vec![Out(0x0D, true), Out(0x0D, false)]));
    }

    #[test]
    fn prefix_released_first() {
        let mut e = engine(&[("Henkan+H", "Left")]);
        e.handle(HENKAN, true);
        e.handle(H, true);
        assert_eq!(e.handle(HENKAN, false), Some(vec![]));
        assert_eq!(e.handle(H, false), Some(vec![Out(LEFT, false)]), "output still released");
    }

    #[test]
    fn other_modifiers_pass_through() {
        let mut e = engine(&[("Henkan+H", "Left")]);
        assert_eq!(e.handle(LSHIFT, true), None);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(H, true), Some(vec![Out(LEFT, true)]), "Shift stays down: Shift+Left");
    }

    #[test]
    fn modifier_rule_needs_exact_modifiers() {
        let mut e = engine(&[("Ctrl+H", "Backspace"), ("Win+S", "Win+PrintScreen")]);
        e.handle(LCTRL, true);
        assert!(e.handle(H, true).is_some(), "exact Ctrl+H matches");
        e.handle(H, false);
        e.handle(LSHIFT, true);
        assert_eq!(e.handle(H, true), None, "Ctrl+Shift+H is not Ctrl+H");
        e.handle(H, false);
        e.handle(LCTRL, false);
        e.handle(0x5B, true);
        assert_eq!(e.handle(0x53, true), None, "Win+Shift+S is not Win+S");
    }

    #[test]
    fn trigger_modifiers_are_released_and_restored() {
        let mut e = engine(&[("Ctrl+H", "Backspace")]);
        e.handle(LCTRL, true);
        assert_eq!(e.handle(H, true), Some(vec![Temp(LCTRL, false), Out(BACK, true)]));
        assert_eq!(e.handle(H, false), Some(vec![Out(BACK, false), Temp(LCTRL, true)]));
        e.handle(LCTRL, false);
        assert_eq!(e.handle(H, true), None, "no Ctrl, no remap");
    }

    #[test]
    fn output_modifiers() {
        let mut e = engine(&[("Henkan+J", "Ctrl+Left")]);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(J, true), Some(vec![Temp(LCTRL, true), Out(LEFT, true)]));
        assert_eq!(e.handle(J, false), Some(vec![Out(LEFT, false), Temp(LCTRL, false)]));
    }

    #[test]
    fn alt_release_is_masked() {
        let mut e = engine(&[("Alt+H", "Left")]);
        e.handle(0xA4, true);
        assert_eq!(e.handle(H, true), Some(vec![Temp(MASK_KEY, true), Temp(MASK_KEY, false), Temp(0xA4, false), Out(LEFT, true)]));
    }

    #[test]
    fn most_specific_rule_wins() {
        let mut e = engine(&[("H", "J"), ("Henkan+H", "Left"), ("Shift+H", "Right")]);
        assert_eq!(e.handle(H, true), Some(vec![Out(J, true)]));
        e.handle(H, false);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(H, true), Some(vec![Out(LEFT, true)]));
    }

    #[test]
    fn disabled_and_errors() {
        let mut e = engine(&[("Henkan+Q", "Disabled")]);
        e.handle(HENKAN, true);
        assert_eq!(e.handle(0x51, true), Some(vec![]));
        assert_eq!(e.handle(0x51, false), Some(vec![]));

        let bad = [RemapRule { enabled: true, from: "Henkan+Foo".into(), to: "Left".into() }];
        assert_eq!(e.set_rules(&bad).len(), 1);
        assert!(validate(&RemapRule { enabled: true, from: "H".into(), to: "Henkan+J".into() }).is_err());
    }
}
