// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The editor's keys: which press asks for what, and doing it.

use super::*;
use std::sync::LazyLock;

/// What a key press asks the editor to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Action {
    Undo,
    Redo,
    Save,
    SaveAs,
    New,
    SelectAll,
    Duplicate,
    GoTo,
    SetBookmark(usize),
    Bookmark(usize),
    Cut,
    Copy,
    Paste,
    Browse,
    Delete,
    Cancel,
    Properties,
    Tool(ToolKind),
    Finer,
    Coarser,
    Compile,
    CycleTextureMode,
    Maximise,
    Group,
    Ungroup,
    Hide,
    HideUnselected,
    UnhideAll,
    NewVisGroup,
    Enter,
    Carve,
    Hollow,
    Transform,
    FlipHorizontal,
    FlipVertical,
    Rotate90,
    AlignToGrid,
    Report,
    Frame,
    Shortcuts,
    SelectMode(SelectMode),
    Mesh(MeshTool),
}

impl Action {
    /// Whether the key works with the cursor in a text field. Only saving
    /// does: a field has to be able to hold the characters the rest use, and
    /// has an undo, a copy and a select-all of its own. Without this, typing
    /// `1` into a keyvalue switches tools and `[` changes the grid size --
    /// exactly the kind of thing that makes an editor feel haunted.
    fn while_typing(self) -> bool {
        matches!(self, Action::Save | Action::SaveAs)
    }
}

/// Every chord and what it asks for, the ones with most modifiers first.
///
/// The order is not taste. egui matches modifiers loosely -- a pattern of
/// ctrl-S also matches a press of ctrl-shift-S -- so a plain chord tried
/// first answers for the shifted one as well, and ctrl-shift-Z undid a second
/// step instead of redoing the first. Sorted here rather than written in
/// order, so a chord can be added anywhere.
pub(super) static CHORDS: LazyLock<Vec<(Modifiers, Key, Action)>> = LazyLock::new(|| {
    const NONE: Modifiers = Modifiers::NONE;
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const ALT: Modifiers = Modifiers::ALT;
    const CTRL: Modifiers = Modifiers::COMMAND;
    const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    const CTRL_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);

    let mut chords = vec![
        (CTRL, Key::Z, Action::Undo),
        (CTRL_SHIFT, Key::Z, Action::Redo),
        (CTRL, Key::Y, Action::Redo),
        (CTRL, Key::S, Action::Save),
        (CTRL_SHIFT, Key::S, Action::SaveAs),
        (CTRL, Key::N, Action::New),
        (CTRL, Key::A, Action::SelectAll),
        (CTRL, Key::D, Action::Duplicate),
        (CTRL, Key::J, Action::GoTo),
        (CTRL, Key::G, Action::Group),
        (CTRL_SHIFT, Key::G, Action::NewVisGroup),
        (CTRL, Key::U, Action::Ungroup),
        (CTRL, Key::H, Action::HideUnselected),
        (CTRL_SHIFT, Key::H, Action::Hollow),
        (CTRL_SHIFT, Key::C, Action::Carve),
        (CTRL, Key::M, Action::Transform),
        (CTRL, Key::L, Action::FlipHorizontal),
        (CTRL, Key::I, Action::FlipVertical),
        (CTRL, Key::B, Action::AlignToGrid),
        (CTRL_SHIFT, Key::E, Action::Report),
        (ALT, Key::Enter, Action::Properties),
        (SHIFT, Key::Space, Action::Maximise),
        (NONE, Key::H, Action::Hide),
        (NONE, Key::U, Action::UnhideAll),
        (NONE, Key::Enter, Action::Enter),
        (NONE, Key::R, Action::Rotate90),
        (NONE, Key::Delete, Action::Delete),
        (NONE, Key::Backspace, Action::Delete),
        (NONE, Key::Escape, Action::Cancel),
        // The grid keys every mesh editor has used for thirty years.
        (NONE, Key::OpenBracket, Action::Finer),
        (NONE, Key::CloseBracket, Action::Coarser),
        (NONE, Key::F9, Action::Compile),
        (NONE, Key::M, Action::Browse),
        (NONE, Key::T, Action::CycleTextureMode),
        (NONE, Key::F, Action::Frame),
        (NONE, Key::F1, Action::Shortcuts),
        // Shift and a digit: what the select tool takes hold of.
        (SHIFT, Key::Num1, Action::SelectMode(SelectMode::Object)),
        (SHIFT, Key::Num2, Action::SelectMode(SelectMode::Vertex)),
        (SHIFT, Key::Num3, Action::SelectMode(SelectMode::Edge)),
        (SHIFT, Key::Num4, Action::SelectMode(SelectMode::Face)),
    ];
    for tool in MeshTool::ALL {
        chords.push((ALT, tool.key(), Action::Mesh(tool)));
    }
    // Camera bookmarks: one per digit.
    for (slot, key) in DIGITS.into_iter().enumerate() {
        chords.push((CTRL_ALT, key, Action::SetBookmark(slot)));
        chords.push((CTRL, key, Action::Bookmark(slot)));
    }
    // The tools, as Hammer numbers them. By the number each tool advertises
    // rather than by its position in the list, so adding a tool in the middle
    // cannot silently renumber the ones after it -- which is what happened
    // when the shape tool went in between block and entity.
    for kind in ToolKind::all() {
        if let Some(key) = tool_key(kind.shortcut()) {
            chords.push((NONE, key, Action::Tool(kind)));
        }
    }
    let held = |m: &Modifiers| m.alt as u8 + m.shift as u8 + m.command as u8;
    chords.sort_by_key(|(modifiers, _, _)| std::cmp::Reverse(held(modifiers)));
    chords
});

const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// The egui key a tool's advertised shortcut stands for.
///
/// Here rather than on `ToolKind` so the tool definitions stay free of the UI
/// toolkit: what a tool *is* should not depend on what draws it.
fn tool_key(shortcut: &str) -> Option<Key> {
    let digit: usize = shortcut.parse().ok()?;
    DIGITS.get(digit.checked_sub(1)?).copied()
}

/// What this frame's keys ask for, taken out of the input so that nothing
/// else answers them too.
fn pressed(input: &mut egui::InputState, typing: bool) -> Vec<Action> {
    let mut actions = Vec::new();
    for &(modifiers, key, action) in CHORDS.iter() {
        // Asked before the key is taken: a press the field should have must
        // be left for it.
        if (!typing || action.while_typing()) && input.consume_key(modifiers, key) {
            actions.push(action);
        }
    }
    // egui turns ctrl-X, C and V into events of their own and sends no key
    // press for them, so they are read from the event list.
    if !typing {
        input.events.retain(|event| {
            actions.push(match event {
                egui::Event::Cut => Action::Cut,
                egui::Event::Copy => Action::Copy,
                egui::Event::Paste(_) => Action::Paste,
                _ => return true,
            });
            false
        });
    }
    actions
}

impl ChiselApp {
    /// Read this frame's keys and do what they ask.
    pub(super) fn shortcuts(&mut self, ctx: &Context) {
        // A modal takes the keyboard whole. Otherwise ctrl-S while the "save
        // as" field is open would save the map under the name the dialog is
        // asking you to replace, and escape would both close the dialog and
        // clear the selection behind it.
        if self.prompt.is_some() || self.discarding.is_some() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        for action in ctx.input_mut(|input| pressed(input, typing)) {
            self.act(ctx, action);
        }
    }

    pub(super) fn act(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::Save => {
                self.save(None);
            }
            Action::SaveAs => self.begin_prompt(PromptKind::SaveAs),
            Action::New => self.discard_or_ask(Discarding::New),
            Action::SelectAll if self.picks_parts() => {
                let mode = self.tool.select_mode;
                let n = self.document.pick_all(mode);
                self.status = format!("picked {n} {}", mode.plural());
            }
            Action::SelectAll => {
                let n = self.document.select_all();
                self.status = format!("selected {n}");
            }
            Action::GoTo => self.begin_go_to(),
            Action::SetBookmark(slot) => self.set_bookmark(slot),
            Action::Bookmark(slot) => self.go_to_bookmark(slot),
            Action::Cut => self.cut(ctx),
            Action::Copy => self.copy(ctx),
            Action::Paste => self.paste(),
            Action::Duplicate => {
                // Offset by one grid step so the copy is visibly a copy
                // rather than a second mesh hidden inside the first.
                let step = self.document.grid.size;
                let n = self
                    .document
                    .duplicate_selection(Vec3::new(step, step, 0.0));
                if n > 0 {
                    self.status = format!("duplicated {n}; drag to place");
                }
            }
            Action::Browse => {
                // M shows the materials along the bottom, and hides
                // them again when they are already what is showing.
                if self.show_assets && self.assets_tab == AssetsTab::Materials {
                    self.show_assets = false;
                } else {
                    self.show_assets = true;
                    self.assets_tab = AssetsTab::Materials;
                }
            }
            Action::Delete => {
                if self.picks_parts() && self.document.selection.has_parts() {
                    let result = self.document.delete_parts();
                    self.report_edit("deleted", result);
                    return;
                }
                let n = self.document.delete_selection();
                if n > 0 {
                    self.status = format!("deleted {n}")
                }
            }
            Action::Cancel => {
                self.tool.cancel();
                self.part_drag = None;
                self.marquee = None;
                if self.picks_parts() && self.document.selection.has_parts() {
                    self.document.selection.clear_parts();
                    return;
                }
                // A laid clip line goes first; the selection only if
                // there was no line to forget.
                if self.tool.clip_line.take().is_none() {
                    self.document.selection.clear();
                }
            }
            Action::Properties => self.open_property_window(),
            Action::Tool(kind) => self.tool.set_kind(kind),
            Action::Finer => self.document.grid.finer(),
            Action::Coarser => self.document.grid.coarser(),
            Action::Compile => self.compile_now(Quality::Fast),
            Action::Maximise => self.toggle_maximised(),
            Action::Group => self.group_selection(),
            Action::Ungroup => self.ungroup_selection(),
            Action::Hide => self.hide_selection(),
            Action::HideUnselected => self.hide_unselected(),
            Action::UnhideAll => self.unhide_all(),
            Action::NewVisGroup => self.new_visgroup_from_selection(),
            Action::Enter => self.apply_clip(),
            Action::Carve => self.carve(),
            Action::Hollow => self.show_hollow = true,
            Action::Transform => self.show_transform = true,
            Action::FlipHorizontal => self.flip(true),
            Action::FlipVertical => self.flip(false),
            Action::Rotate90 => self.rotate_90(),
            Action::AlignToGrid => self.align_to_grid(),
            Action::Report => self.report.open = !self.report.open,
            Action::Frame => {
                self.frame_all();
                self.status = if self.document.selection.is_empty() {
                    "framed everything".into()
                } else {
                    "framed the selection".into()
                };
            }
            Action::Shortcuts => self.show_shortcuts = !self.show_shortcuts,
            Action::SelectMode(mode) => {
                self.set_select_mode(mode);
                self.status = format!("picking {}", mode.plural());
            }
            Action::Mesh(tool) => {
                self.use_mesh_tool(tool);
            }
            Action::CycleTextureMode => {
                self.tool.texture_mode = self.tool.texture_mode.next();
                self.status = format!("texture tool: {}", self.tool.texture_mode.label());
            }
        }
    }
}
