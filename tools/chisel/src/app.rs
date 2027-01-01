// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The editor's user interface.
//!
//! Hammer's layout, because it is the right one for the job: a strip of tool
//! icons down the left, a toolbar row under the menu, a tabbed inspector on
//! the right, a status bar along the bottom, and four viewports filling the
//! middle -- 3D, top, front and side.
//!
//! Everything here turns a gesture into a call on [`Document`] and draws the
//! result. The decisions all live in the modules it calls.

use crate::compile::{CompileJob, CompileMessage, CompileSettings, Quality, available_tools};
use crate::document::{ClipMode, Clipboard, Document};
use crate::inspector::{self, PropertyRow, TargetId};
use crate::raster::Shading;
use crate::textures::TextureCache;
use crate::tools::{TextureMode, TextureTarget, Tool, ToolKind};
use crate::viewport::Viewport;
use crate::{classes, draw, files, raster};
use egui::{Context, Key, Modifiers, RichText};
use kerosene_entity::{ClassKind, KeyKind, Schema};
use kerosene_map::{Connection, EditorData, ObjectId, WalkmapRule};
use kerosene_math::Vec3;
use kerosene_rhi::wgpu;
use std::path::{Path, PathBuf};

mod browser;
mod clipboard;
mod compile;
mod dialogs;
mod hover;
mod io;
mod layout;
mod menu;
mod modelling;
mod navigate;
mod options_bar;
mod outliner;
mod panel;
mod properties;
mod report;
mod status;
mod toolbar;
mod transform;
mod viewports;
mod visgroups;
mod widgets;
pub use hover::Hovered;
pub use layout::LAYOUT_FILE;
pub use modelling::{Element, SelectMode};
pub use report::{EntityReport, ReportKind, ReportRow};
pub use transform::{TransformDialog, TransformMode};

use widgets::*;

/// Entity classes offered if the built-in schema ever fails to load.
///
/// The built-in set is compiled into the game crate, so this should be
/// unreachable; it is a last resort so the entity tool is not simply broken
/// if the embedded schema is somehow invalid.
const FALLBACK_CLASSES: &[&str] = &["info_player_start", "light", "logic_relay"];

/// How fast the 3D camera flies by default, in kerosene units per second.
///
/// A shade above a player's running speed, so moving through a level in the
/// editor feels like the pace it will be played at. Shift doubles it, Alt
/// halves it, and the wheel changes it while flying.
const DEFAULT_FLY_SPEED: f32 = 384.0;

/// The width of the bars between panes, in points.
const SPLITTER: f32 = 5.0;

/// How many pixels of texture a material swatch is built from.
///
/// Larger than any swatch is drawn, so one is always scaled down. egui filters
/// on the way down and not on the way up, and a swatch scaled up from a mip
/// smaller than itself is a blur.
const THUMBNAIL: u32 = 128;

/// Materials offered in the material picker when the content tree cannot be
/// scanned.
const FALLBACK_MATERIALS: &[&str] = &[
    "dev/grid",
    "dev/wall",
    "dev/door",
    "tools/nodraw",
    "tools/clip",
    "tools/trigger",
    "tools/hint",
    "tools/skip",
    "tools/skybox",
];

/// The egui key a tool's advertised shortcut stands for.
///
/// Here rather than on `ToolKind` so the tool definitions stay free of the UI
/// toolkit: what a tool *is* should not depend on what draws it.
fn shortcut_key(shortcut: &str) -> Option<Key> {
    Some(match shortcut {
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        _ => return None,
    })
}

/// What the asset browser is being used to pick.
#[derive(Clone, Debug, PartialEq)]
pub enum Browsing {
    /// The material new brushes wear, and what a click paints onto the
    /// selection.
    Material,
    /// A model. Carries the property row the pick should go back to, and the
    /// value already there so the browser can show what is chosen. `None` is
    /// a browse with nowhere to put the answer -- opened from the menu, to
    /// see what a project has in it.
    Model { row: Option<usize>, current: String },
}

/// A file operation waiting for a name.
///
/// Naming a map is a decision, so it gets a field to type into rather than a
/// menu item with the answer baked in. "save as maps/untitled.kmap" was
/// the whole of the editor's file handling, and it is not a way to name
/// anything: the second map you make overwrites the first.
pub struct NamePrompt {
    pub kind: PromptKind,
    /// What has been typed. A bare name means a map in this project; see
    /// [`crate::files::resolve`].
    pub name: String,
    /// Why the last attempt did not go through.
    pub error: Option<String>,
    /// Set on the frame it opens, so the field can take the keyboard.
    fresh: bool,
}

/// What a [`NamePrompt`] will do with the name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PromptKind {
    /// Write the map under a new name, leaving any existing file alone.
    SaveAs,
    /// Move the map, and the artefacts compiled from it, to a new name.
    Rename,
}

impl PromptKind {
    pub fn title(self) -> &'static str {
        match self {
            PromptKind::SaveAs => "save as",
            PromptKind::Rename => "rename",
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            PromptKind::SaveAs => "save",
            PromptKind::Rename => "rename",
        }
    }
}

/// What someone chose when told a change would be lost.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Decision {
    Save,
    Discard,
    Cancel,
}

/// Something that would discard unsaved work, held until it is confirmed.
#[derive(Clone, Debug, PartialEq)]
pub enum Discarding {
    /// Start again on an empty map.
    New,
    /// Open a map from disk.
    Open(PathBuf),
    /// Close the editor.
    Quit,
}

/// The upper half of the right-hand dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OutlinerTab {
    /// Every entity in the map, by family, with a search.
    #[default]
    Outliner,
    /// What is shown: the visgroup tree and the automatic groups.
    VisGroups,
}

/// The tabs over an entity's properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EntityTab {
    /// Its keyvalues.
    #[default]
    Properties,
    /// What it fires.
    Outputs,
    /// What fires at it.
    Inputs,
}

/// What the dock along the bottom is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AssetsTab {
    #[default]
    Materials,
    Models,
}

/// How the viewports share the middle of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneLayout {
    /// Four panes: 3D and three flat views.
    Four,
    /// Two side by side: the first two panes.
    Two,
    /// The active pane alone.
    One,
}

impl PaneLayout {
    pub fn all() -> [PaneLayout; 3] {
        [PaneLayout::Four, PaneLayout::Two, PaneLayout::One]
    }

    pub fn label(self) -> &'static str {
        match self {
            PaneLayout::Four => "four views",
            PaneLayout::Two => "two views",
            PaneLayout::One => "one view",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            PaneLayout::Four => "3D and three flat views, the classic layout.",
            PaneLayout::Two => "The first two panes side by side: the 3D view and the top view.",
            PaneLayout::One => "The active pane, as big as the window allows.",
        }
    }
}

pub struct ChiselApp {
    pub document: Document,
    pub tool: Tool,
    pub viewports: [Viewport; 4],
    /// Which pane the pointer last acted in.
    pub active: usize,
    /// Show one pane full size instead of four.
    pub maximised: Option<usize>,
    pub compile: Option<CompileJob>,
    pub compile_settings: CompileSettings,
    pub show_compile: bool,
    pub show_tools_check: bool,
    pub status: String,
    pub materials: Vec<String>,
    pub models: Vec<String>,
    pub content_root: PathBuf,
    /// The game's entity class definitions, read from the content tree.
    pub schema: Schema,
    /// Textures for the 3D pane and the material browser.
    pub textures: TextureCache,
    /// Thumbnails handed to egui, one per material, built on demand.
    thumbnails: std::collections::HashMap<String, egui::TextureHandle>,
    /// The content tree, for reading textures the way the engine does.
    pub vfs: kerosene_vfs::Vfs,
    /// How the 3D panes draw.
    pub shading: Shading,
    /// Substring filter on the entity class list.
    pub entity_filter: String,
    /// Which half of the outliner is showing.
    pub outliner_tab: OutlinerTab,
    /// What has been typed into the outliner's search.
    pub outliner_filter: String,
    /// Families folded shut in the outliner.
    pub outliner_closed: std::collections::HashSet<&'static str>,
    /// What a click with the select tool takes hold of.
    pub select_mode: SelectMode,
    /// The corners and edges picked in vertex and edge mode. Faces are the
    /// document's own face selection.
    pub elements: Vec<Element>,
    /// A handle being dragged in a flat pane.
    element_drag: Option<modelling::ElementDrag>,
    /// How far the face mode's extrude grows a brush.
    pub extrude_distance: f32,
    /// Which of an entity's tabs the properties panel shows.
    pub entity_tab: EntityTab,
    /// Whether the asset browser is docked along the bottom.
    pub show_assets: bool,
    /// What the asset dock shows.
    pub assets_tab: AssetsTab,
    /// Two panes side by side, rather than four. `maximised` wins over it.
    pub two_panes: bool,
    /// Where the window's layout is remembered. `None` -- the default, and
    /// always so in tests -- remembers nothing.
    layout_file: Option<PathBuf>,
    /// The layout as last written, so it is written only when it changes.
    saved_layout: String,
    /// Where the pointer is in the world, and in which pane, when it is over
    /// a flat view. The status bar shows it.
    pub pointer_world: Option<(usize, Vec3)>,
    /// Where the content tree came from, for the status bar to show. An
    /// editor with no content is nearly useless, so how it decided is worth
    /// having in front of you rather than in a log nobody reads.
    pub content_note: String,
    /// The route out of a leaking map, from the last compile.
    pub leak: crate::leak::LeakTrace,
    /// What the last "Check for problems" found, shown in the output panel
    /// until the next check.
    pub problem_report: Option<Vec<String>>,
    /// Where the four panes divide, as fractions of the area. Dragged.
    pub split: egui::Vec2,
    /// How fast the 3D camera flies, in kerosene units per second.
    pub fly_speed: f32,
    /// The rasterised 3D panes, kept until something they depend on moves.
    previews: [Option<Preview>; 4],
    /// The asset browser, and what it is picking for.
    pub browsing: Option<Browsing>,
    /// What has been typed into the browser's search box.
    pub browse_filter: String,
    /// How big the browser draws its swatches, in points.
    pub browse_size: f32,
    /// Rendered model previews, one per model, built on demand.
    model_previews: std::collections::HashMap<String, egui::TextureHandle>,
    /// A save-as or rename waiting for a name.
    pub prompt: Option<NamePrompt>,
    /// Something that would throw away unsaved work, waiting to be confirmed.
    pub discarding: Option<Discarding>,
    /// Set once a close has been agreed to; the host polls it.
    quit: bool,
    /// In-progress property edits, held until the field is done with.
    ///
    /// Committing on every keystroke would push a whole undo snapshot per
    /// character typed, so a field is edited in a buffer and written back when
    /// it loses focus or the selection moves on.
    properties: Option<PropertyEdit>,
    /// The brushes of a selected brush entity: their own keys, edited under
    /// the entity's in the same tab.
    brush_properties: Option<PropertyEdit>,
    /// The Hammer-style "Object Properties" popup, opened by right-clicking an
    /// object. A separate buffer from the docked inspector, so the two can be
    /// open on different things.
    property_window: Option<PropertyWindow>,
    /// Hammer's SmartEdit, off: every key as plain text, only the keys the
    /// object actually carries, no widgets chosen by the schema.
    pub raw_keys: bool,
    /// A visgroup being renamed in the tab: its id, the text so far, and
    /// whether the field still wants the keyboard.
    renaming_visgroup: Option<(u32, String, bool)>,
    /// A visgroup colour mid-drag, written when the pointer is released.
    pending_visgroup_color: Option<(u32, [u8; 3])>,
    pub show_hollow: bool,
    pub show_transform: bool,
    /// The keyboard shortcut sheet.
    pub show_shortcuts: bool,
    /// The hollow dialog's thickness, remembered between uses.
    hollow_thickness: f32,
    /// The transform dialog's state.
    transform: TransformDialog,
    pub report: EntityReport,
    pub show_history: bool,
    /// The move/rotate gizmo shown over the selection in the 3D pane, and
    /// which one is on: `None` when the numeric transform dialog is doing
    /// the job instead. Only ever one of the two -- Hammer's own transform
    /// tools are exclusive, and stacked handles are more to parse, not more
    /// to do with.
    pub gizmo_mode: Option<crate::gizmo::GizmoMode>,
    /// A gizmo drag in progress: which axis, and the ray it began on.
    gizmo_drag: Option<crate::gizmo::GizmoDrag>,
    /// The gizmo drag's total delta as of this frame, for the live ghost
    /// preview -- applied to the document once, on release.
    gizmo_preview: Option<crate::gizmo::GizmoUpdate>,
    /// Where the entity tool would place its class if clicked right now, and
    /// in which pane -- computed once a frame so every pane's preview and the
    /// click that commits it agree on the same point.
    entity_hover: Option<(usize, Vec3)>,
    /// Models loaded for the placement ghost, by name. `None` remembers a
    /// failed load so it is not retried every frame the ghost is on screen.
    model_cache: std::collections::HashMap<String, Option<std::sync::Arc<kerosene_asset::Model>>>,
    /// The format egui renders into, once the window has a GPU. `None`
    /// draws the 3D panes with the software rasteriser instead.
    pub gpu_target: Option<wgpu::TextureFormat>,
    /// The GPU pane's scene, and the key it was built for.
    scene: Option<(u64, crate::gpu::SharedScene)>,
    /// Counts scenes built, so the renderer knows a new one from the old.
    scene_generation: u64,
    /// The entity helpers as last built, and the scene key they were built
    /// for: shared by the 2D panes and the GPU scene.
    helpers_cache: Option<(u64, std::sync::Arc<Vec<crate::helpers::Helper>>)>,
    /// Which entity helpers the panes draw.
    pub helper_mode: crate::helpers::HelperMode,
    /// Bumped whenever the texture cache is emptied, so the GPU drops its
    /// copies too.
    texture_epoch: u64,
    /// What cut and copy took.
    clipboard: Clipboard,
    /// How many times the clipboard has been pasted, for the offset.
    pastes: u32,
    autosave: clipboard::AutosaveState,
    /// An autosave newer than its map, waiting to be recovered or refused.
    pub recovery: Option<PathBuf>,
    pub go_to: navigate::GoTo,
    /// Camera bookmarks, on ctrl-1 to ctrl-9; ctrl-alt sets one.
    bookmarks: [Option<Viewport>; navigate::BOOKMARKS],
}

/// A rendered 3D pane and the state it was rendered from.
struct Preview {
    texture: egui::TextureHandle,
    key: u64,
}

/// In-progress key-value edits on one or more objects.
///
/// Fields are edited here and written back when they are left, or when the
/// selection moves on; committing on every keystroke would push a whole
/// undo snapshot per character typed.
struct PropertyEdit {
    /// What is being edited. Several targets merge into one set of rows.
    targets: Vec<TargetId>,
    rows: Vec<PropertyRow>,
    /// The entity's outputs, buffered for the same reason the rows are.
    ///
    /// Rebuilding these from the document every frame is what made the output
    /// fields impossible to type into: each keystroke landed in a temporary
    /// that was thrown away and re-cloned before the next frame drew, so the
    /// caret moved and the text never changed. Only meaningful when exactly
    /// one entity is being edited.
    connections: Vec<Connection>,
    /// The editor block's free text, buffered like the rows.
    comments: String,
    /// The editor block's colour; `None` for the object's usual colour.
    color: Option<[u8; 3]>,
    /// Whether every target has an editor block: faces and the world do not.
    has_editor: bool,
    editor_dirty: bool,
    dirty: bool,
    /// The document revision these rows were read from, so an undo or an edit
    /// made elsewhere refreshes them instead of being overwritten by a stale
    /// buffer.
    revision: u64,
}

impl PropertyEdit {
    /// Read the targets out of the document.
    fn build(document: &Document, schema: &Schema, targets: Vec<TargetId>) -> PropertyEdit {
        let resolved: Vec<inspector::Target> = targets
            .iter()
            .filter_map(|&t| inspector::Target::resolve(document, schema, t))
            .collect();
        let rows = match resolved.as_slice() {
            [one] => inspector::rows_for(*one),
            many => inspector::merged_rows(many),
        };
        let connections = match targets.as_slice() {
            [TargetId::Entity(id)] => document
                .find_entity(*id)
                .map(|e| e.connections.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        // Comments and colour are shown only when every target agrees.
        let editors: Vec<&EditorData> = targets
            .iter()
            .filter_map(|&t| match t {
                TargetId::Entity(id) => document.map.editor_data(ObjectId::Entity(id)),
                TargetId::Solid(id) => document.map.editor_data(ObjectId::Solid(id)),
                TargetId::Face(..) => None,
            })
            .collect();
        let comments = match editors.first() {
            Some(first) if editors.iter().all(|e| e.comments == first.comments) => {
                first.comments.clone()
            }
            _ => String::new(),
        };
        let color = match editors.first() {
            Some(first) if editors.iter().all(|e| e.color == first.color) => first.color,
            _ => None,
        };
        PropertyEdit {
            has_editor: !targets.is_empty() && editors.len() == targets.len(),
            targets,
            rows,
            connections,
            comments,
            color,
            editor_dirty: false,
            dirty: false,
            revision: document.revision(),
        }
    }

    /// The one entity being edited, if that is what this is.
    fn single_entity(&self) -> Option<u32> {
        match self.targets.as_slice() {
            [TargetId::Entity(id)] => Some(*id),
            _ => None,
        }
    }

    fn is_multi(&self) -> bool {
        self.targets.len() > 1
    }

    /// Whether every target has an editor block to edit.
    fn has_editor_data(&self) -> bool {
        self.has_editor
    }

    /// Whether every target still exists.
    fn still_valid(&self, document: &Document, schema: &Schema) -> bool {
        self.targets
            .iter()
            .all(|&t| inspector::Target::resolve(document, schema, t).is_some())
    }

    /// Write the buffer into the document as one undo step.
    fn commit(&mut self, document: &mut Document, label: &str) {
        if !self.dirty && !self.editor_dirty {
            return;
        }
        let rows = self.rows.clone();
        let touched_only = self.is_multi();
        let targets = self.targets.clone();
        let connections = self.single_entity().map(|_| self.connections.clone());
        let editor = self
            .editor_dirty
            .then_some((self.comments.clone(), self.color));
        document.apply(label, |doc| {
            for &target in &targets {
                inspector::apply_to(doc, target, &rows, touched_only);
                if let Some((comments, color)) = &editor {
                    let object = match target {
                        TargetId::Entity(id) => Some(ObjectId::Entity(id)),
                        TargetId::Solid(id) => Some(ObjectId::Solid(id)),
                        TargetId::Face(..) => None,
                    };
                    if let Some(data) = object.and_then(|o| doc.map.editor_data_mut(o)) {
                        data.comments = comments.clone();
                        data.color = *color;
                    }
                }
            }
            if let (Some(TargetId::Entity(id)), Some(connections)) = (targets.first(), connections)
                && let Some(entity) = doc.find_entity_mut(*id)
            {
                entity.connections = connections;
            }
        });
        for row in &mut self.rows {
            row.dirty = false;
            row.original_key = row.key.clone();
        }
        self.dirty = false;
        self.editor_dirty = false;
        self.revision = document.revision();
    }
}

/// The popup form of the property editor: a grid of key/value rows, almost
/// exactly Hammer's "Object Properties" dialog. Every key the class reads is
/// shown whether or not it is set, custom keys are renamed in place, and a new
/// key can be added to any brush, face or entity from the row at the bottom.
struct PropertyWindow {
    edit: PropertyEdit,
    /// The two halves of the add-a-key row at the bottom of the grid.
    new_key: String,
    new_value: String,
    /// Narrowest value field drawn last frame. Layout only, and only so a
    /// test can see a collapse that no assertion about the map would notice.
    #[cfg(test)]
    narrowest_value: f32,
}

impl ChiselApp {
    pub fn new(content_root: PathBuf) -> ChiselApp {
        ChiselApp::with_schema(content_root, &[])
    }

    /// An editor that also knows a game's own classes: `schema` is their
    /// `.kdef` text, as [`classes::load_with`] takes it.
    pub fn with_schema(content_root: PathBuf, schema: &[&str]) -> ChiselApp {
        let materials = scan_materials(&content_root);
        let models = scan_models(&content_root);
        let loaded = classes::load_with(&content_root, schema);
        let status = loaded.summary();
        let mut vfs = kerosene_vfs::Vfs::new();
        vfs.add_directory(&content_root, "GAME");
        // Archives too, so a packed content tree previews like a loose one.
        for archive in std::fs::read_dir(&content_root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| kerosene_vfs::ext::is(p, kerosene_vfs::ext::ARCHIVE))
        {
            let _ = vfs.mount_archive(&archive, "GAME");
        }
        ChiselApp {
            document: Document::new(),
            tool: Tool::new(),
            viewports: Viewport::default_layout(),
            active: 1,
            maximised: None,
            compile: None,
            compile_settings: CompileSettings::default(),
            show_compile: false,
            show_tools_check: false,
            status,
            materials,
            models,
            content_root,
            schema: loaded.schema,
            textures: TextureCache::new(),
            thumbnails: std::collections::HashMap::new(),
            vfs,
            shading: Shading::default(),
            entity_filter: String::new(),
            outliner_tab: OutlinerTab::Outliner,
            outliner_filter: String::new(),
            outliner_closed: std::collections::HashSet::new(),
            entity_tab: EntityTab::Properties,
            select_mode: SelectMode::Object,
            elements: Vec::new(),
            element_drag: None,
            extrude_distance: 64.0,
            show_assets: false,
            assets_tab: AssetsTab::Materials,
            two_panes: false,
            layout_file: None,
            saved_layout: String::new(),
            pointer_world: None,
            content_note: String::new(),
            leak: crate::leak::LeakTrace::default(),
            problem_report: None,
            split: egui::vec2(0.5, 0.5),
            fly_speed: DEFAULT_FLY_SPEED,
            previews: [const { None }; 4],
            browsing: None,
            browse_filter: String::new(),
            browse_size: 96.0,
            model_previews: std::collections::HashMap::new(),
            prompt: None,
            discarding: None,
            quit: false,
            properties: None,
            brush_properties: None,
            property_window: None,
            raw_keys: false,
            renaming_visgroup: None,
            pending_visgroup_color: None,
            show_hollow: false,
            show_transform: false,
            show_shortcuts: false,
            hollow_thickness: 16.0,
            transform: TransformDialog::default(),
            report: EntityReport::default(),
            show_history: false,
            gizmo_mode: Some(crate::gizmo::GizmoMode::Move),
            gizmo_drag: None,
            gizmo_preview: None,
            entity_hover: None,
            model_cache: std::collections::HashMap::new(),
            gpu_target: None,
            scene: None,
            scene_generation: 0,
            texture_epoch: 0,
            helper_mode: Default::default(),
            helpers_cache: None,
            clipboard: Clipboard::default(),
            pastes: 0,
            autosave: Default::default(),
            recovery: None,
            go_to: Default::default(),
            bookmarks: Default::default(),
        }
    }

    /// The model the entity tool's current class places, if it names one in
    /// the schema, loaded and cached by name.
    fn ghost_model(&mut self) -> Option<std::sync::Arc<kerosene_asset::Model>> {
        let name = self.placement_model()?;
        self.model(&name)
    }

    /// A model by its path, loaded once. A failed load is remembered too, so
    /// a missing model is not looked for again every frame it would show.
    pub(crate) fn model(&mut self, name: &str) -> Option<std::sync::Arc<kerosene_asset::Model>> {
        let name = crate::helpers::model_name(name);
        if let Some(cached) = self.model_cache.get(name) {
            return cached.clone();
        }
        let model = self.load_model(name).map(std::sync::Arc::new);
        self.model_cache.insert(name.to_string(), model.clone());
        model
    }

    /// Forget every loaded texture and model: the content was rebuilt.
    pub(crate) fn forget_content(&mut self) {
        self.textures.clear();
        self.model_cache.clear();
        self.texture_epoch += 1;
    }

    /// Class names for the entity tool, from the game's definitions.
    pub fn point_classes(&self) -> Vec<String> {
        let names = self.schema.names_of_kind(ClassKind::Point);
        if names.is_empty() {
            return FALLBACK_CLASSES.iter().map(|s| s.to_string()).collect();
        }
        // `worldspawn` is `kind any` because its brushes are the world. It is
        // not something anyone places.
        names
            .into_iter()
            .filter(|n| *n != "worldspawn")
            .map(str::to_string)
            .collect()
    }

    /// Classes that brushes can be tied to.
    pub fn brush_classes(&self) -> Vec<String> {
        let names = self.schema.names_of_kind(ClassKind::Brush);
        if names.is_empty() {
            return vec!["detail".into(), "brush".into(), "trigger_multiple".into()];
        }
        names
            .into_iter()
            .filter(|n| *n != "worldspawn")
            .map(str::to_string)
            .collect()
    }

    pub fn open(&mut self, path: PathBuf) {
        match Document::open(path.clone()) {
            Ok(document) => {
                self.document = document;
                self.status = format!("opened {}", path.display());
                self.frame_all();
                self.offer_recovery();
            }
            Err(e) => self.status = format!("could not open {}: {e}", path.display()),
        }
    }

    /// Save, asking for a name first if the map has never had one.
    ///
    /// A new document has no path, and the old behaviour was to put "no path
    /// to save to" in the status bar and stop. That reads as ctrl-S doing
    /// nothing at all, which is precisely what it was doing.
    ///
    /// Returns whether the map is now on disk. A save that turned into a
    /// name prompt, or failed, is `false`, and a caller about to throw the
    /// document away on the strength of it must not.
    pub fn save(&mut self, path: Option<PathBuf>) -> bool {
        self.commit_properties();
        self.commit_property_window();
        if path.is_none() && self.document.path.is_none() {
            self.begin_prompt(PromptKind::SaveAs);
            return false;
        }
        match self.document.save(path) {
            Ok(path) => {
                self.status = format!("saved {}", files::label(&path, &self.content_root));
                true
            }
            Err(e) => {
                self.status = format!("could not save: {e}");
                false
            }
        }
    }

    /// Open the name field, filled in with the map's current name.
    pub fn begin_prompt(&mut self, kind: PromptKind) {
        let name = match self.document.path.as_deref() {
            Some(path) => {
                // Without the `maps/` prefix: it is where every map goes, so
                // showing it invites deleting it, and a name typed without it
                // means the same thing anyway.
                let label = files::label(path, &self.content_root);
                label.strip_prefix("maps/").unwrap_or(&label).to_string()
            }
            None => "untitled".to_string(),
        };
        self.prompt = Some(NamePrompt {
            kind,
            name,
            error: None,
            fresh: true,
        });
    }

    /// Act on the name that was typed, or say why it will not do.
    ///
    /// Returns whether the prompt is finished with.
    pub fn confirm_prompt(&mut self) -> bool {
        let Some(prompt) = &self.prompt else {
            return true;
        };
        let (kind, typed) = (prompt.kind, prompt.name.clone());

        let target = match files::resolve(&typed, &self.content_root) {
            Ok(target) => target,
            Err(e) => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.error = Some(e)
                }
                return false;
            }
        };

        let outcome = match kind {
            PromptKind::SaveAs => self.save_as(target),
            PromptKind::Rename => self.rename_to(target),
        };
        match outcome {
            Ok(said) => {
                self.status = said;
                self.prompt = None;
                true
            }
            Err(e) => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.error = Some(e)
                }
                false
            }
        }
    }

    /// Write the map under a new name.
    fn save_as(&mut self, target: PathBuf) -> Result<String, String> {
        self.commit_properties();
        match self.document.save(Some(target.clone())) {
            Ok(path) => Ok(format!("saved {}", files::label(&path, &self.content_root))),
            Err(e) => Err(format!("could not save: {e}")),
        }
    }

    /// Move the map, and anything compiled from it, to a new name.
    ///
    /// A map that has never been saved has nothing on disk to move, so this
    /// is a save under the new name -- which is what someone renaming an
    /// untitled map means by it.
    fn rename_to(&mut self, target: PathBuf) -> Result<String, String> {
        self.commit_properties();
        let Some(from) = self.document.path.clone() else {
            return self.save_as(target);
        };
        if from == target {
            return Ok(format!(
                "{} is already its name",
                files::label(&target, &self.content_root)
            ));
        }
        if target.exists() {
            return Err(format!(
                "{} already exists",
                files::label(&target, &self.content_root)
            ));
        }
        if !from.exists() {
            return self.save_as(target);
        }

        let moved =
            files::move_map(&from, &target).map_err(|e| format!("could not rename: {e}"))?;
        self.document.path = Some(target.clone());

        // Written out afterwards, so the file under the new name is the map
        // as it stands rather than as it was when it was last saved.
        if self.document.is_modified()
            && let Err(e) = self.document.save(None)
        {
            return Err(format!("renamed, but could not save: {e}"));
        }

        let name = files::label(&target, &self.content_root);
        Ok(match moved.len() {
            0 => format!("renamed to {name}"),
            n => format!("renamed to {name} ({n} compiled files moved with it)"),
        })
    }

    /// Do something that would throw away unsaved work, or ask first.
    fn discard_or_ask(&mut self, what: Discarding) {
        if self.document.is_modified() {
            self.discarding = Some(what);
        } else {
            self.discard_now(what);
        }
    }

    fn discard_now(&mut self, what: Discarding) {
        match what {
            Discarding::New => {
                self.document = Document::new();
                self.status = "new map".into();
            }
            Discarding::Open(path) => self.open(path),
            Discarding::Quit => self.quit = true,
        }
    }

    /// The window is being closed. `true` if it may close now; otherwise the
    /// unsaved-changes question goes up and [`ChiselApp::wants_to_quit`]
    /// carries the answer.
    pub fn request_close(&mut self) -> bool {
        if !self.document.is_modified() {
            return true;
        }
        self.discarding = Some(Discarding::Quit);
        false
    }

    /// Whether a close the editor was asked about has been agreed to.
    pub fn wants_to_quit(&self) -> bool {
        self.quit
    }

    /// What the window should be called: the map, and whether it is saved.
    ///
    /// The title bar is the one place the name is visible without opening a
    /// menu, and the `*` is the only thing in the window that answers "have I
    /// saved this" from across the room.
    pub fn window_title(&self) -> String {
        format!("{} -- Chisel", self.document.title())
    }

    /// Frame everything, or the selection if there is one.
    fn frame_all(&mut self) {
        let bounds = draw::framing_bounds(&self.document);
        for viewport in &mut self.viewports {
            viewport.focus_on(bounds);
        }
    }

    // ---- the frame -------------------------------------------------------

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        if let Some(job) = &mut self.compile {
            let was_finished = job.finished;
            job.poll();
            if job.finished && !was_finished {
                self.after_compile();
            }
            ctx.request_repaint();
        }

        self.shortcuts(ctx);
        self.menu_bar(ui);
        self.toolbar(ui);
        self.tool_options(ui);
        self.status_bar(ui);
        self.tool_strip(ui);
        self.inspector(ui);
        self.assets_dock(ui);
        self.compile_window(ctx);
        self.browser_window(ctx);
        self.file_windows(ctx);
        self.hollow_window(ctx);
        self.transform_window(ctx);
        self.report_window(ctx);
        self.history_window(ctx);
        self.shortcuts_window(ctx);
        self.property_window_ui(ctx);
        self.recovery_window(ctx);
        self.go_to_window(ctx);
        self.viewports_panel(ui);
        self.tick_autosave(ctx);
        // Dragged splitters and toggles land here, once a frame, and are
        // written only when they changed.
        self.save_layout();
    }

    fn shortcuts(&mut self, ctx: &Context) {
        // A modal takes the keyboard whole. Otherwise ctrl-S while the "save
        // as" field is open would save the map under the name the dialog is
        // asking you to replace, and escape would both close the dialog and
        // clear the selection behind it.
        if self.prompt.is_some() || self.discarding.is_some() {
            return;
        }

        // A property field has to be able to contain the characters these
        // shortcuts use. Without this guard, typing `1` into a keyvalue
        // switches tools and typing `[` changes the grid size -- which is
        // exactly the kind of thing that makes an editor feel haunted.
        let typing = ctx.egui_wants_keyboard_input();

        enum Action {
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
        }

        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            let ctrl = Modifiers::COMMAND;

            // Chorded shortcuts stay live while typing: ctrl-S must save
            // whatever the focus is.
            if i.consume_key(ctrl, Key::Z) && !typing {
                actions.push(Action::Undo)
            }
            if (i.consume_key(ctrl | Modifiers::SHIFT, Key::Z) || i.consume_key(ctrl, Key::Y))
                && !typing
            {
                actions.push(Action::Redo)
            }
            // The shifted chord is read first because it has to be. egui
            // matches modifiers loosely -- a pattern of ctrl-S also matches a
            // press of ctrl-shift-S -- so plain save would fire as well, and
            // the map would be written under its old name behind the dialog
            // asking for a new one. Consuming the shifted form first takes the
            // event out of the queue before the looser pattern sees it.
            if i.consume_key(ctrl | Modifiers::SHIFT, Key::S) {
                actions.push(Action::SaveAs)
            }
            if i.consume_key(ctrl, Key::S) {
                actions.push(Action::Save)
            }
            if i.consume_key(ctrl, Key::N) && !typing {
                actions.push(Action::New)
            }
            if i.consume_key(ctrl, Key::A) && !typing {
                actions.push(Action::SelectAll)
            }
            if i.consume_key(ctrl, Key::D) && !typing {
                actions.push(Action::Duplicate)
            }
            if i.consume_key(ctrl, Key::J) && !typing {
                actions.push(Action::GoTo)
            }
            // The alt chord first, for the same looseness as the shifted ones.
            for (slot, key) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .into_iter()
            .enumerate()
            {
                if i.consume_key(ctrl | Modifiers::ALT, key) && !typing {
                    actions.push(Action::SetBookmark(slot))
                }
                if i.consume_key(ctrl, key) && !typing {
                    actions.push(Action::Bookmark(slot))
                }
            }
            // egui turns ctrl-X, C and V into events of their own and sends
            // no key press for them, so they are read from the event list.
            // The shifted chords (carve, on ctrl-shift-C) are not copies.
            if !typing && !i.modifiers.shift {
                i.events.retain(|e| match e {
                    egui::Event::Cut => {
                        actions.push(Action::Cut);
                        false
                    }
                    egui::Event::Copy => {
                        actions.push(Action::Copy);
                        false
                    }
                    egui::Event::Paste(_) => {
                        actions.push(Action::Paste);
                        false
                    }
                    _ => true,
                });
            }
            // Shifted first, for the reason given above.
            if i.consume_key(ctrl | Modifiers::SHIFT, Key::G) && !typing {
                actions.push(Action::NewVisGroup)
            }
            if i.consume_key(ctrl, Key::G) && !typing {
                actions.push(Action::Group)
            }
            if i.consume_key(ctrl, Key::U) && !typing {
                actions.push(Action::Ungroup)
            }
            if i.consume_key(ctrl, Key::H) && !typing {
                actions.push(Action::HideUnselected)
            }
            if i.consume_key(ctrl | Modifiers::SHIFT, Key::C) && !typing {
                actions.push(Action::Carve)
            }
            if i.consume_key(ctrl | Modifiers::SHIFT, Key::H) && !typing {
                actions.push(Action::Hollow)
            }
            if i.consume_key(ctrl, Key::M) && !typing {
                actions.push(Action::Transform)
            }
            if i.consume_key(ctrl, Key::L) && !typing {
                actions.push(Action::FlipHorizontal)
            }
            if i.consume_key(ctrl, Key::I) && !typing {
                actions.push(Action::FlipVertical)
            }
            if i.consume_key(ctrl, Key::B) && !typing {
                actions.push(Action::AlignToGrid)
            }
            if i.consume_key(ctrl | Modifiers::SHIFT, Key::E) && !typing {
                actions.push(Action::Report)
            }

            if typing {
                return;
            }

            if i.consume_key(Modifiers::NONE, Key::H) {
                actions.push(Action::Hide)
            }
            if i.consume_key(Modifiers::NONE, Key::U) {
                actions.push(Action::UnhideAll)
            }
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                actions.push(Action::Enter)
            }
            if i.consume_key(Modifiers::NONE, Key::R) {
                actions.push(Action::Rotate90)
            }

            if i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::NONE, Key::Backspace)
            {
                actions.push(Action::Delete)
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                actions.push(Action::Cancel)
            }
            if i.consume_key(Modifiers::ALT, Key::Enter) && !typing {
                actions.push(Action::Properties)
            }

            // Shift and a digit: what the select tool takes hold of. Read
            // before the plain digits, which would otherwise match loosely
            // and switch tools as well.
            for (key, mode) in [
                (Key::Num1, SelectMode::Object),
                (Key::Num2, SelectMode::Vertex),
                (Key::Num3, SelectMode::Edge),
                (Key::Num4, SelectMode::Face),
            ] {
                if i.consume_key(Modifiers::SHIFT, key) {
                    actions.push(Action::SelectMode(mode));
                }
            }

            // Tool shortcuts, as Hammer numbers them. Driven by the number
            // each tool advertises rather than by its position in the list,
            // so adding a tool in the middle cannot silently renumber the
            // ones after it -- which is exactly what happened when the shape
            // tool went in between block and entity.
            for kind in ToolKind::all() {
                let Some(key) = shortcut_key(kind.shortcut()) else {
                    continue;
                };
                if i.consume_key(Modifiers::NONE, key) {
                    actions.push(Action::Tool(kind))
                }
            }

            // The grid keys every brush editor has used for thirty years.
            if i.consume_key(Modifiers::NONE, Key::OpenBracket) {
                actions.push(Action::Finer)
            }
            if i.consume_key(Modifiers::NONE, Key::CloseBracket) {
                actions.push(Action::Coarser)
            }
            if i.consume_key(Modifiers::NONE, Key::F9) {
                actions.push(Action::Compile)
            }
            if i.consume_key(Modifiers::NONE, Key::M) {
                actions.push(Action::Browse)
            }
            if i.consume_key(Modifiers::NONE, Key::T) {
                actions.push(Action::CycleTextureMode)
            }
            if i.consume_key(Modifiers::SHIFT, Key::Space) {
                actions.push(Action::Maximise)
            }
            if i.consume_key(Modifiers::NONE, Key::F) {
                actions.push(Action::Frame)
            }
            if i.consume_key(Modifiers::NONE, Key::F1) {
                actions.push(Action::Shortcuts)
            }
        });

        for action in actions {
            match action {
                // Anything half-typed becomes its own undo step first, so
                // ctrl-Z takes back the edit rather than the one before it.
                Action::Undo => {
                    self.commit_properties();
                    self.commit_property_window();
                    if let Some(label) = self.document.undo() {
                        self.status = format!("undid {label}");
                    }
                }
                Action::Redo => {
                    self.commit_properties();
                    self.commit_property_window();
                    if let Some(label) = self.document.redo() {
                        self.status = format!("redid {label}");
                    }
                }
                Action::Save => {
                    self.save(None);
                }
                Action::SaveAs => self.begin_prompt(PromptKind::SaveAs),
                Action::New => self.discard_or_ask(Discarding::New),
                Action::SelectAll => {
                    let n = self.document.select_all();
                    self.status = format!("selected {n}");
                }
                Action::GoTo => self.begin_go_to(),
                Action::SetBookmark(slot) => self.set_bookmark(slot),
                Action::Bookmark(slot) => self.go_to_bookmark(slot),
                Action::Cut => self.cut(),
                Action::Copy => self.copy(),
                Action::Paste => self.paste(),
                Action::Duplicate => {
                    // Offset by one grid step so the copy is visibly a copy
                    // rather than a second brush hidden inside the first.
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
                    let n = self.document.delete_selection();
                    if n > 0 {
                        self.status = format!("deleted {n}")
                    }
                }
                Action::Cancel => {
                    self.tool.cancel();
                    self.element_drag = None;
                    if !self.elements.is_empty() {
                        self.elements.clear();
                        continue;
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
                    self.tool.set_kind(ToolKind::Select);
                    self.select_mode = mode;
                    self.status = format!("select: {}", mode.label());
                }
                Action::CycleTextureMode => {
                    self.tool.texture_mode = self.tool.texture_mode.next();
                    self.status = format!("texture tool: {}", self.tool.texture_mode.label());
                }
            }
        }
    }
}
/// Models offered where a key holds one.
///
/// `pub` so Loupe, the standalone model viewer, lists the same models the
/// same way rather than walking the content tree a second time with its own
/// idea of what counts.
pub fn scan_models(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let models = root.join("models");
    collect_by_extension(&models, &models, "kmdl", &mut out);
    out.sort();
    out.dedup();
    out
}

/// Find the materials in a content tree.
///
/// Falls back to a built-in list when there is nothing to scan, so the editor
/// is usable before any content exists.
fn scan_materials(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let materials = root.join("materials");
    collect_by_extension(&materials, &materials, "kmat", &mut out);
    out.sort();
    out.dedup();
    if out.is_empty() {
        out = FALLBACK_MATERIALS.iter().map(|s| s.to_string()).collect();
    }
    out
}

fn collect_by_extension(
    root: &std::path::Path,
    dir: &std::path::Path,
    extension: &str,
    out: &mut Vec<String>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_by_extension(root, &path, extension, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(extension)
            && let Ok(relative) = path.strip_prefix(root)
        {
            let name = relative.with_extension("");
            out.push(name.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// A starter map, so a fresh editor has something to look at rather than an
/// empty void with no sense of scale.
pub fn starter_document() -> Document {
    use kerosene_math::Aabb;
    let mut document = Document::new();
    let t = 16.0;
    let (lo, hi, tall) = (0.0f32, 512.0f32, 256.0f32);
    for slab in [
        Aabb::new(
            Vec3::new(lo - t, lo - t, lo - t),
            Vec3::new(hi + t, hi + t, lo),
        ),
        Aabb::new(
            Vec3::new(lo - t, lo - t, tall),
            Vec3::new(hi + t, hi + t, tall + t),
        ),
        Aabb::new(Vec3::new(lo - t, lo - t, lo), Vec3::new(lo, hi + t, tall)),
        Aabb::new(Vec3::new(hi, lo - t, lo), Vec3::new(hi + t, hi + t, tall)),
        Aabb::new(Vec3::new(lo, lo - t, lo), Vec3::new(hi, lo, tall)),
        Aabb::new(Vec3::new(lo, hi, lo), Vec3::new(hi, hi + t, tall)),
    ] {
        document.create_block(slab.min, slab.max);
    }
    document.create_entity("info_player_start", Vec3::new(64.0, 256.0, 16.0));
    document.create_entity("light", Vec3::new(256.0, 256.0, 192.0));
    document.selection.clear();
    document.mark_clean();
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::ViewportKind;

    #[test]
    fn the_starter_map_is_a_sealed_room_that_compiles() {
        let document = starter_document();
        assert!(document.problems().is_empty(), "{:?}", document.problems());
        assert_eq!(document.map.world.solids.len(), 6);
        assert!(document.map.by_classname("info_player_start").count() == 1);
        assert!(document.map.by_classname("light").count() == 1);
    }

    #[test]
    fn the_preview_cache_key_tracks_face_selection() {
        // Picking one face tints it without editing the map, so the cache key
        // must include the face selection -- otherwise the 3D pane keeps the
        // stale image until the camera moves and invalidates it by accident.
        let mut app = ChiselApp::new(std::path::PathBuf::from("/definitely/not/here"));
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        let side = app.document.find_solid(id).unwrap().sides[0].id;

        let before = app.preview_key(0, 160, 120);
        app.document.selection.faces.insert((id, side));
        let after = app.preview_key(0, 160, 120);

        assert_ne!(
            before, after,
            "selecting a face must invalidate the 3D preview"
        );
    }

    #[test]
    fn object_properties_targets_the_brush_itself_and_the_world_when_nothing_is_selected() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.selection.clear();
        assert_eq!(
            app.properties_targets(),
            vec![TargetId::Entity(app.document.map.world.id)]
        );
        app.document.selection.solids.insert(id);
        assert_eq!(app.properties_targets(), vec![TargetId::Solid(id)]);
    }

    #[test]
    fn object_properties_opens_on_the_brush_entity_not_the_world() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.selection.clear();
        app.document.selection.solids.insert(id);
        app.document.set_brush_class(Some("door"));

        let [TargetId::Entity(target)] = app.properties_targets()[..] else {
            panic!("the brush entity is the target");
        };
        assert_ne!(target, app.document.map.world.id);
        assert_eq!(
            app.document.find_entity(target).unwrap().classname(),
            "door"
        );
    }

    #[test]
    fn a_world_brush_can_carry_an_arbitrary_keyvalue() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.selection.clear();
        app.document.selection.solids.insert(id);

        app.open_property_window();
        let window = app.property_window.as_mut().unwrap();
        assert_eq!(window.edit.targets, vec![TargetId::Solid(id)]);
        assert!(window.edit.rows.is_empty(), "a fresh brush carries no keys");

        // A mapper can add a key the game has no name for, the way
        // `playercollision` lands on a Source brush -- on the brush itself,
        // not on the world.
        add_key(&mut window.edit, "playercollision", "1".into());
        app.commit_property_window();

        let brush = app.document.map.find_solid(id).unwrap();
        assert_eq!(brush.get("playercollision"), Some("1"));
        assert_eq!(app.document.map.world.get("playercollision"), None);

        // With nothing selected the popup is on the world, whose keys are
        // revealed set or not.
        app.document.selection.clear();
        app.open_property_window();
        let window = app.property_window.as_ref().unwrap();
        let keys: Vec<&str> = window.edit.rows.iter().map(|r| r.key.as_str()).collect();
        assert!(
            keys.contains(&"skyname"),
            "world keys are revealed: {keys:?}"
        );
    }

    #[test]
    fn two_entities_are_edited_at_once_through_the_object_tab() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let a = app.document.create_entity("light", Vec3::ZERO);
        let b = app
            .document
            .create_entity("light", Vec3::new(64.0, 0.0, 0.0));
        app.document
            .find_entity_mut(a)
            .unwrap()
            .set("_light", "255 0 0 200");
        app.document.selection.clear();
        app.document.selection.entities.insert(a);
        app.document.selection.entities.insert(b);

        // Drawing the tab points the buffer at both.
        let ctx = Context::default();
        let _ = kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui));
        let edit = app.properties.as_mut().unwrap();
        assert_eq!(edit.targets.len(), 2);
        let light = edit.rows.iter_mut().find(|r| r.key == "_light").unwrap();
        assert!(light.mixed, "one has a colour and the other has not");

        // Typing over the mixed row lands on both; the rest is untouched.
        light.set(Some("0 0 255 100".into()));
        edit.dirty = true;
        app.commit_properties();
        for id in [a, b] {
            let e = app.document.find_entity(id).unwrap();
            assert_eq!(e.get("_light"), Some("0 0 255 100"));
            assert_eq!(
                e.properties.len(),
                3,
                "classname, origin, _light and nothing more"
            );
        }
    }

    #[test]
    fn a_face_carries_its_own_keys() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        let side = app.document.map.find_solid(id).unwrap().sides[0].id;
        app.document.selection.clear();
        app.document.selection.faces.insert((id, side));

        assert_eq!(app.properties_targets(), vec![TargetId::Face(id, side)]);
        app.open_property_window();
        let window = app.property_window.as_mut().unwrap();
        add_key(&mut window.edit, "smoothing_hint", "1".into());
        app.commit_property_window();
        let face = &app.document.map.find_solid(id).unwrap().sides[0];
        assert_eq!(face.get("smoothing_hint"), Some("1"));
        assert_eq!(face.material, "dev/grid", "the typed fields are untouched");
    }

    #[test]
    fn comments_and_colour_reach_the_editor_block_not_the_keys() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_entity("light", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);

        app.open_property_window();
        let window = app.property_window.as_mut().unwrap();
        window.edit.comments = "the lamp over the door".into();
        window.edit.color = Some([1, 2, 3]);
        window.edit.editor_dirty = true;
        app.commit_property_window();

        let e = app.document.find_entity(id).unwrap();
        assert_eq!(e.editor.comments, "the lamp over the door");
        assert_eq!(e.editor.color, Some([1, 2, 3]));
        assert!(e.properties.iter().all(|(k, _)| k != "comments"));
    }

    #[test]
    fn the_object_properties_popup_edits_outputs_as_well_as_keys() {
        // The popup used to be keyvalues only, so wiring a door from it meant
        // closing it and reaching for the docked panel. Both halves of
        // Hammer's dialog now live in the one window.
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);

        app.open_property_window();
        let window = app.property_window.as_mut().unwrap();
        assert_eq!(window.edit.targets[0], TargetId::Entity(id));
        assert!(
            window.edit.connections.is_empty(),
            "a fresh door is wired to nothing"
        );

        window
            .edit
            .connections
            .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
        window.edit.dirty = true;
        app.commit_property_window();

        let door = app.document.find_entity(id).unwrap();
        assert_eq!(door.connections.len(), 1);
        assert_eq!(door.connections[0].target, "lift");
        assert_eq!(door.connections[0].input, "Trigger");
    }

    #[test]
    fn committing_the_popup_leaves_the_keys_and_the_wiring_both_intact() {
        // The two buffers are written back in one step. Writing either one
        // through a path that rebuilt the entity would silently drop the
        // other, and a lost output is not something a mapper notices until
        // the level is running.
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);

        app.open_property_window();
        let window = app.property_window.as_mut().unwrap();
        window
            .edit
            .rows
            .iter_mut()
            .find(|r| r.key == "speed")
            .unwrap()
            .value = Some("250".into());
        window
            .edit
            .connections
            .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
        window.edit.dirty = true;
        app.commit_property_window();

        let door = app.document.find_entity(id).unwrap();
        assert_eq!(door.get("speed"), Some("250"), "the keyvalue survived");
        assert_eq!(door.connections.len(), 1, "and so did the output");

        // One undo step, not two: the popup writes both halves together.
        app.document.undo();
        let door = app.document.find_entity(id).unwrap();
        assert_eq!(door.get("speed"), None);
        assert!(door.connections.is_empty());
    }

    #[test]
    fn the_popup_refreshes_its_wiring_when_the_document_moves_under_it() {
        // An undo, or an edit made from the docked panel, must reach the
        // popup. Otherwise closing it writes a stale buffer back and quietly
        // undoes the undo.
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        app.document.apply("wire it from elsewhere", |doc| {
            if let Some(e) = doc.find_entity_mut(id) {
                e.connections
                    .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
            }
        });
        app.sync_property_window();

        let window = app.property_window.as_ref().unwrap();
        assert_eq!(
            window.edit.connections.len(),
            1,
            "the popup shows what the map actually says"
        );
    }

    #[test]
    fn the_popup_draws_its_wiring_alongside_the_docked_panel() {
        // Both editors can be open on the same entity at once, and they share
        // their widget-building code. If they also shared widget ids, egui
        // would collapse the two into one and typing in either would move the
        // other's caret.
        let (mut app, root) = app_in("popup-outputs");
        let id = app.document.create_entity("door", Vec3::ZERO);
        if let Some(e) = app.document.find_entity_mut(id) {
            e.connections
                .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
        }
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty());
        assert!(app.property_window.is_some(), "drawing must not dismiss it");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Raw input describing an ordinary display.
    ///
    /// The default test context claims a 10000pt screen, on which nothing ever
    /// looks too big -- so a window that would swallow a real monitor still
    /// passes. Layout rules that depend on the screen have to be measured
    /// against a screen someone might own.
    fn a_real_screen() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        }
    }

    #[test]
    fn the_popup_settles_at_a_size_instead_of_growing_every_frame() {
        // A scroll area that fills the space it is given, inside a window that
        // sizes itself to its contents, is a loop: the area claims what the
        // window offered, the window grows to fit the claim, and next frame the
        // area claims the larger space. Left alone it walks to the edge of the
        // screen a frame at a time.
        let (mut app, root) = app_in("popup-size");
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        // One context across every frame: the runaway is only visible when the
        // window's stored size carries from one frame to the next.
        let ctx = egui::Context::default();
        let window = super::properties::property_window_id();
        let mut sizes = Vec::new();
        for _ in 0..12 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
            if let Some(state) = egui::AreaState::load(&ctx, window) {
                sizes.push(state.rect().size());
            }
        }

        let first = *sizes.first().expect("the popup was laid out");
        let last = *sizes.last().expect("the popup was laid out");
        assert!(
            last.y <= first.y + 1.0,
            "the popup grew taller, {} to {}, over {} frames: {sizes:?}",
            first.y,
            last.y,
            sizes.len()
        );
        assert!(
            last.x <= first.x + 1.0,
            "the popup grew wider, {} to {}, over {} frames: {sizes:?}",
            first.x,
            last.x,
            sizes.len()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Drag the popup's bottom-right corner by `by` points and report the
    /// window's height before and after.
    fn drag_the_resize_corner(app: &mut ChiselApp, by: f32) -> (f32, f32) {
        let ctx = egui::Context::default();
        let window = super::properties::property_window_id();
        let height = |ctx: &egui::Context| {
            egui::AreaState::load(ctx, window)
                .expect("the popup was laid out")
                .rect()
                .height()
        };

        // Settle first: a window that is still finding its size would make any
        // measurement here meaningless.
        for _ in 0..4 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
        }
        let before = height(&ctx);
        let corner = egui::AreaState::load(&ctx, window).unwrap().rect().max - egui::vec2(2.0, 2.0);

        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        let mut grab = a_real_screen();
        grab.events = vec![egui::Event::PointerMoved(corner), press(corner, true)];
        let _ = kerosene_toolui::run_undrawn(&ctx, grab, |ui| app.ui(ui));

        let target = corner + egui::vec2(0.0, by);
        for _ in 0..3 {
            let mut drag = a_real_screen();
            drag.events = vec![egui::Event::PointerMoved(target)];
            let _ = kerosene_toolui::run_undrawn(&ctx, drag, |ui| app.ui(ui));
        }

        let mut release = a_real_screen();
        release.events = vec![press(target, false)];
        let _ = kerosene_toolui::run_undrawn(&ctx, release, |ui| app.ui(ui));
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));

        (before, height(&ctx))
    }

    #[test]
    fn the_value_fields_get_a_usable_width_rather_than_collapsing() {
        // The popup's rows were an `egui::Grid`, and a grid caps each cell at
        // the width its column measured last frame. Every widget in these rows
        // shrinks to the space it is offered, so a narrow column drew narrow
        // contents, which measured narrow, which kept the column narrow. A
        // `targetname` field asking for 190pt was drawing at 48 and staying
        // there -- and nothing about the map was wrong, so only looking at it
        // would tell you.
        let (mut app, root) = app_in("popup-widths");
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        let ctx = egui::Context::default();
        for _ in 0..4 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
        }

        let narrowest = app.property_window.as_ref().unwrap().narrowest_value;
        // A checkbox is legitimately small; anything that takes typing is not.
        assert!(
            narrowest > 20.0,
            "some value field drew at {narrowest}pt, which is nothing at all"
        );

        // And the one that has to hold a name has room for one.
        let window = app.property_window.as_mut().unwrap();
        window.edit.rows.retain(|r| r.key == "targetname");
        for _ in 0..4 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
        }
        let name_field = app.property_window.as_ref().unwrap().narrowest_value;
        assert!(
            name_field > 150.0,
            "the targetname field drew at {name_field}pt, too narrow to read a name in"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_popup_can_be_dragged_taller_and_shorter_again() {
        // A smoke test, and honestly no more than one: it catches a popup whose
        // corner does nothing, which is what a body laid out at a fixed size
        // would give. It did *not* catch the content-hugging version that
        // shipped and had to be reported by hand -- headless, that version
        // resizes to the point, and only a real window showed it pinned. The
        // growth test above is the one with teeth.
        // Enough keys to fill the window: a short entity hides the bug,
        // because a window already smaller than its handle allows can still be
        // dragged. It is the full one that gets pinned to its contents.
        let (mut app, root) = app_in("popup-resize");
        let id = app.document.create_entity("door", Vec3::ZERO);
        if let Some(e) = app.document.find_entity_mut(id) {
            for n in 0..40 {
                e.set(&format!("custom_key_{n}"), "value");
            }
        }
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        let (before, taller) = drag_the_resize_corner(&mut app, 120.0);
        assert!(
            taller > before + 60.0,
            "dragging down 120pt moved the bottom edge from {before} to {taller}"
        );

        let (before, shorter) = drag_the_resize_corner(&mut app, -80.0);
        assert!(
            shorter < before - 40.0,
            "dragging up 80pt moved the bottom edge from {before} to {shorter}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_class_with_more_keys_than_fit_scrolls_rather_than_covering_the_screen() {
        // The other half of the size rule: capping the scroll area is what
        // makes a long entity produce a scrollbar instead of a window taller
        // than the display it is being edited on.
        let (mut app, root) = app_in("popup-tall");
        let id = app.document.create_entity("door", Vec3::ZERO);
        if let Some(e) = app.document.find_entity_mut(id) {
            for n in 0..60 {
                e.set(&format!("custom_key_{n}"), "value");
            }
        }
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        let ctx = egui::Context::default();
        let window = super::properties::property_window_id();
        let mut size = egui::Vec2::ZERO;
        for _ in 0..8 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
            if let Some(state) = egui::AreaState::load(&ctx, window) {
                size = state.rect().size();
            }
        }

        // Not merely "fits on the screen": a popup that fills the display edge
        // to edge hides the map it is describing, which is most of the reason
        // to look at an entity's properties in the first place.
        let screen = ctx.content_rect().height();
        assert!(
            size.y < screen * 0.85,
            "60 keys made a {}pt popup on a {screen}pt screen, leaving nothing behind it",
            size.y
        );

        // And it is the cap doing that rather than luck: the same entity with
        // six keys instead of sixty is not ten times shorter, because past the
        // cap the extra rows go behind a scrollbar instead of into the window.
        let (mut small, small_root) = app_in("popup-short");
        let id = small.document.create_entity("door", Vec3::ZERO);
        if let Some(e) = small.document.find_entity_mut(id) {
            for n in 0..6 {
                e.set(&format!("custom_key_{n}"), "value");
            }
        }
        small.document.selection.clear();
        small.document.selection.entities.insert(id);
        small.open_property_window();

        let ctx = egui::Context::default();
        let mut short = egui::Vec2::ZERO;
        for _ in 0..8 {
            let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| small.ui(ui));
            if let Some(state) = egui::AreaState::load(&ctx, window) {
                short = state.rect().size();
            }
        }
        assert!(
            size.y < short.y * 2.0,
            "ten times the keys made the popup {}pt against {}pt -- it is growing with \
             its content rather than scrolling",
            size.y,
            short.y
        );

        let _ = std::fs::remove_dir_all(&small_root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_popup_closes_when_what_it_was_editing_is_deleted() {
        let (mut app, root) = app_in("popup-deleted");
        let id = app.document.create_entity("door", Vec3::ZERO);
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.open_property_window();

        app.document.delete_selection();
        app.sync_property_window();

        assert!(app.property_window.is_none(), "it edits nothing now");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn material_scanning_falls_back_when_there_is_no_content() {
        let materials = scan_materials(std::path::Path::new("/definitely/not/here"));
        assert!(!materials.is_empty());
        assert!(materials.iter().any(|m| m.starts_with("tools/")));
    }

    #[test]
    fn material_scanning_finds_what_is_there() {
        let dir = std::env::temp_dir().join(format!("chisel-mats-{}", std::process::id()));
        let materials = dir.join("materials/dev");
        std::fs::create_dir_all(&materials).unwrap();
        std::fs::write(materials.join("grid.kmat"), "lit { }").unwrap();
        std::fs::write(materials.join("notes.txt"), "ignored").unwrap();

        let found = scan_materials(&dir);
        assert_eq!(found, vec!["dev/grid"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app_with_shipped_content() -> ChiselApp {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
        ChiselApp::new(root)
    }

    #[test]
    fn the_clip_tool_lays_a_line_and_enter_cuts_along_it() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        app.document.map.world.solids.clear();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.selection.solids.insert(id);

        // Drag a line down the middle of the top view, x = 32.
        app.tool.set_kind(ToolKind::Clip);
        let viewport = app.viewports[1].clone();
        assert_eq!(viewport.kind, ViewportKind::Top);
        let (x0, y0) = viewport.world_to_screen(Vec3::new(32.0, -32.0, 0.0));
        let (x1, y1) = viewport.world_to_screen(Vec3::new(32.0, 96.0, 0.0));
        app.tool.press(&app.document, &viewport, x0, y0);
        app.tool.drag_to(&app.document, &viewport, x1, y1);
        assert!(
            app.tool.release(false).is_none(),
            "a clip drag is not an action yet"
        );
        let line = app.tool.clip_line.expect("the line is laid");
        assert_eq!(
            line.axis, 2,
            "the cut runs along the axis the top view looks down"
        );

        // 6 again cycles the mode; Enter cuts.
        app.tool.set_kind(ToolKind::Clip);
        assert_eq!(app.tool.clip_mode, ClipMode::Front);
        app.tool.set_kind(ToolKind::Clip);
        assert_eq!(app.tool.clip_mode, ClipMode::Back);
        app.tool.set_kind(ToolKind::Clip);
        assert_eq!(app.tool.clip_mode, ClipMode::Both);
        app.apply_clip();
        assert!(app.tool.clip_line.is_none());
        assert_eq!(app.document.map.world.solids.len(), 2);
        let widths: Vec<f32> = app
            .document
            .map
            .world
            .solids
            .iter()
            .map(|s| s.bounds().size().x)
            .collect();
        assert_eq!(widths, vec![32.0, 32.0]);
    }

    #[test]
    fn the_transform_dialog_rotates_the_selection_by_numbers() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        app.document.map.world.solids.clear();
        let id = app
            .document
            .create_block(Vec3::ZERO, Vec3::new(64.0, 32.0, 32.0));
        app.document.selection.solids.insert(id);
        app.transform.mode = TransformMode::Rotate;
        app.transform.value = [0.0, 0.0, 90.0];
        app.transform.about_origin = true;
        app.apply_transform();
        let b = app.document.map.find_solid(id).unwrap().bounds();
        assert!(
            (b.min - Vec3::new(-32.0, 0.0, 0.0)).length() < 1e-2,
            "{b:?}"
        );
        assert!(
            (b.max - Vec3::new(0.0, 64.0, 32.0)).length() < 1e-2,
            "{b:?}"
        );

        app.transform.mode = TransformMode::Scale;
        app.transform.value = [1.0, 1.0, 2.0];
        app.transform.about_origin = true;
        app.apply_transform();
        let z = app.document.map.find_solid(id).unwrap().bounds().max.z;
        assert!((z - 64.0).abs() < 1e-3, "{z}");
    }

    #[test]
    fn the_entity_report_lists_finds_and_flags_dangling_wiring() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let door = app.document.create_entity("door", Vec3::ZERO);
        let button = app
            .document
            .create_entity("button", Vec3::new(64.0, 0.0, 0.0));
        app.document
            .find_entity_mut(door)
            .unwrap()
            .set("targetname", "door1");
        app.document
            .find_entity_mut(button)
            .unwrap()
            .connect(Connection::new("OnPressed", "door1", "Open"))
            .connect(Connection::new("OnPressed", "lift_nobody_made", "Open"))
            .connect(Connection::new("OnPressed", "!activator", "Kill"));

        let rows = app.report_rows();
        assert!(rows.iter().any(|r| r.id == door && r.targetname == "door1"));
        let b = rows.iter().find(|r| r.id == button).unwrap();
        assert_eq!(b.dangling, vec!["OnPressed -> lift_nobody_made"]);

        app.report.filter = "DOOR".into();
        let rows = app.report_rows();
        assert!(rows.iter().all(|r| r.classname.contains("door")));
        app.report.filter.clear();
        app.report.problems_only = true;
        let rows = app.report_rows();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![button]);

        app.go_to_entity(door);
        assert!(app.document.selection.entities.contains(&door));
        assert_eq!(app.document.selection.len(), 1);

        // It draws.
        app.report.open = true;
        app.show_history = true;
        let ctx = Context::default();
        let _ = kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui));
    }

    #[test]
    fn the_history_walks_the_undo_stack_by_depth() {
        let mut app = app_with_shipped_content();
        app.document = starter_document();
        let before = app.document.undo_depth();
        app.document.create_block(Vec3::ZERO, Vec3::splat(16.0));
        app.document.create_block(Vec3::ZERO, Vec3::splat(32.0));
        app.document.create_block(Vec3::ZERO, Vec3::splat(48.0));
        assert_eq!(app.document.undo_labels().len(), before + 3);
        assert_eq!(app.document.undo_to(before + 1), -2);
        assert_eq!(app.document.redo_labels().len(), 2);
        assert_eq!(app.document.undo_to(before + 3), 2);
        assert!(app.document.redo_labels().is_empty());
    }

    #[test]
    fn the_entity_menus_come_from_the_games_definitions() {
        let app = app_with_shipped_content();
        assert!(
            !app.schema.is_empty(),
            "the shipped definitions load: {}",
            app.status
        );

        let points = app.point_classes();
        assert!(points.iter().any(|c| c == "light_spot"));
        assert!(points.iter().any(|c| c == "math_counter"));
        assert!(
            !points.iter().any(|c| c == "door"),
            "a door is not placed as a point"
        );

        let brushes = app.brush_classes();
        assert!(brushes.iter().any(|c| c == "door"));
        assert!(brushes.iter().any(|c| c == "trigger_multiple"));
        assert!(
            !brushes.iter().any(|c| c == "light"),
            "a light is not made of brushes"
        );
        assert!(
            !brushes.iter().any(|c| c == "worldspawn"),
            "the world is not something to tie to"
        );
    }

    #[test]
    fn the_menus_still_offer_something_without_a_content_tree() {
        let app = ChiselApp::new(std::path::PathBuf::from("/definitely/not/here"));
        // The built-in schema is always present, even with no content tree.
        assert!(
            !app.schema.is_empty(),
            "the built-in schema covers a missing tree"
        );
        assert!(
            !app.point_classes().is_empty(),
            "the entity tool must not be dead"
        );
        assert!(!app.brush_classes().is_empty());
        assert!(
            app.status.contains("built in"),
            "and it says so: {}",
            app.status
        );
    }

    #[test]
    fn model_scanning_finds_compiled_models() {
        let dir = std::env::temp_dir().join(format!("chisel-models-{}", std::process::id()));
        let models = dir.join("models/props");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("crate.kmdl"), "").unwrap();
        std::fs::write(models.join("crate.obj"), "").unwrap();
        assert_eq!(scan_models(&dir), vec!["props/crate"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_layout_is_hammers_four_panes() {
        let panes = Viewport::default_layout();
        assert_eq!(panes[0].kind, ViewportKind::Perspective);
        assert_eq!(panes[1].kind, ViewportKind::Top);
        assert_eq!(panes[2].kind, ViewportKind::Front);
        assert_eq!(panes[3].kind, ViewportKind::Right);
    }

    // ---- saving, naming and renaming ------------------------------------

    /// An editor pointed at an empty scratch project.
    fn app_in(name: &str) -> (ChiselApp, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "chisel-app-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("maps")).unwrap();
        let mut app = ChiselApp::new(root.clone());
        app.document = starter_document();
        (app, root)
    }

    #[test]
    fn saving_a_map_that_has_no_name_asks_for_one_instead_of_failing() {
        let (mut app, root) = app_in("save-unnamed");
        app.save(None);

        let prompt = app
            .prompt
            .as_ref()
            .expect("ctrl-S on an unnamed map should ask for a name");
        assert_eq!(prompt.kind, PromptKind::SaveAs);
        assert!(
            app.document.path.is_none(),
            "nothing is written until it has a name"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_typed_name_saves_into_the_projects_maps_directory() {
        let (mut app, root) = app_in("save-named");
        app.save(None);
        app.prompt.as_mut().unwrap().name = "arena".into();
        assert!(app.confirm_prompt());

        let expected = root.join("maps/arena.kmap");
        assert_eq!(app.document.path.as_deref(), Some(expected.as_path()));
        assert!(expected.is_file(), "the map is on disk");
        assert!(
            !app.document.is_modified(),
            "and no longer counts as unsaved"
        );
        assert!(app.prompt.is_none());
        assert!(app.status.contains("maps/arena.kmap"), "{}", app.status);

        // And it is a map, not an empty file.
        let text = std::fs::read_to_string(&expected).unwrap();
        assert!(text.contains("worldspawn"), "{text}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_that_will_not_do_leaves_the_prompt_open_and_says_why() {
        let (mut app, root) = app_in("save-bad-name");
        app.save(None);
        app.prompt.as_mut().unwrap().name = "   ".into();

        assert!(!app.confirm_prompt(), "the prompt stays open");
        let prompt = app.prompt.as_ref().unwrap();
        assert!(prompt.error.is_some(), "and says what is wrong");
        assert!(app.document.path.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_again_writes_the_same_file_without_asking() {
        let (mut app, root) = app_in("save-again");
        app.save(Some(root.join("maps/arena.kmap")));
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        assert!(app.document.is_modified());

        app.save(None);
        assert!(
            app.prompt.is_none(),
            "a map with a name is not asked about again"
        );
        assert!(!app.document.is_modified());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renaming_moves_the_map_and_what_was_compiled_from_it() {
        let (mut app, root) = app_in("rename");
        app.save(Some(root.join("maps/old.kmap")));
        std::fs::write(root.join("maps/old.kbsp"), b"compiled").unwrap();

        app.begin_prompt(PromptKind::Rename);
        assert_eq!(
            app.prompt.as_ref().unwrap().name,
            "old.kmap",
            "filled in with the current name"
        );
        app.prompt.as_mut().unwrap().name = "new".into();
        assert!(app.confirm_prompt());

        assert_eq!(
            app.document.path.as_deref(),
            Some(root.join("maps/new.kmap").as_path())
        );
        assert!(!root.join("maps/old.kmap").exists());
        assert!(
            root.join("maps/new.kbsp").is_file(),
            "the compiled map came too"
        );
        assert!(app.status.contains("renamed"), "{}", app.status);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renaming_over_an_existing_map_is_refused() {
        let (mut app, root) = app_in("rename-clash");
        app.save(Some(root.join("maps/old.kmap")));
        std::fs::write(root.join("maps/taken.kmap"), "someone else's work").unwrap();

        app.begin_prompt(PromptKind::Rename);
        app.prompt.as_mut().unwrap().name = "taken".into();
        assert!(!app.confirm_prompt(), "the prompt stays open");

        assert!(
            app.prompt
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("already exists")
        );
        assert_eq!(
            std::fs::read_to_string(root.join("maps/taken.kmap")).unwrap(),
            "someone else's work",
            "and the map that was there is untouched"
        );
        assert!(root.join("maps/old.kmap").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renaming_a_map_that_was_never_saved_just_saves_it() {
        let (mut app, root) = app_in("rename-unsaved");
        app.begin_prompt(PromptKind::Rename);
        app.prompt.as_mut().unwrap().name = "first".into();
        assert!(app.confirm_prompt());

        assert!(root.join("maps/first.kmap").is_file());
        assert!(!app.document.is_modified());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renaming_carries_unsaved_changes_to_the_new_name() {
        let (mut app, root) = app_in("rename-dirty");
        app.save(Some(root.join("maps/old.kmap")));
        let before = std::fs::read_to_string(root.join("maps/old.kmap")).unwrap();
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));

        app.begin_prompt(PromptKind::Rename);
        app.prompt.as_mut().unwrap().name = "new".into();
        assert!(app.confirm_prompt());

        let after = std::fs::read_to_string(root.join("maps/new.kmap")).unwrap();
        assert_ne!(
            after, before,
            "the file under the new name is the map as it stands"
        );
        assert!(!app.document.is_modified());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn opening_a_map_with_unsaved_changes_asks_first() {
        let (mut app, root) = app_in("discard");
        app.save(Some(root.join("maps/arena.kmap")));
        let other = root.join("maps/other.kmap");
        std::fs::copy(root.join("maps/arena.kmap"), &other).unwrap();
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));

        app.discard_or_ask(Discarding::Open(other.clone()));
        assert_eq!(app.discarding, Some(Discarding::Open(other.clone())));
        assert_eq!(
            app.document.path.as_deref(),
            Some(root.join("maps/arena.kmap").as_path())
        );

        // Answering the question goes through with it.
        app.discarding = None;
        app.discard_now(Discarding::Open(other.clone()));
        assert_eq!(app.document.path.as_deref(), Some(other.as_path()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_map_is_replaced_without_a_question() {
        let (mut app, root) = app_in("no-question");
        app.save(Some(root.join("maps/arena.kmap")));

        app.discard_or_ask(Discarding::New);
        assert!(
            app.discarding.is_none(),
            "nothing would be lost, so nothing is asked"
        );
        assert!(app.document.path.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compiling_an_unnamed_map_asks_for_a_name_rather_than_inventing_one() {
        let (mut app, root) = app_in("compile-unnamed");
        app.compile_now(Quality::Fast);

        assert!(app.compile.is_none(), "nothing is compiled yet");
        assert_eq!(
            app.prompt.as_ref().map(|p| p.kind),
            Some(PromptKind::SaveAs)
        );
        assert!(
            !root.join("maps/untitled.kmap").exists(),
            "and no `untitled` is left behind"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_maps_offered_to_open_are_the_ones_in_the_project() {
        let (mut app, root) = app_in("map-list");
        app.save(Some(root.join("maps/arena.kmap")));
        app.save(Some(root.join("maps/lobby.kmap")));

        let names: Vec<String> = files::maps_in(&root)
            .iter()
            .map(|p| files::label(p, &root))
            .collect();
        assert_eq!(names, vec!["maps/arena.kmap", "maps/lobby.kmap"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Draw one frame with no window, the way the editor would.
    ///
    /// egui does not need a renderer to produce a frame, so the whole UI can
    /// be exercised in a test. It is worth doing: a panel that panics or a
    /// borrow that conflicts only shows up when the code actually runs, and
    /// "it compiled" has never been the same thing as "it opens".
    fn draw_a_frame(app: &mut ChiselApp) -> egui::FullOutput {
        let ctx = egui::Context::default();
        kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui))
    }

    #[test]
    fn the_editor_draws_a_frame() {
        let (mut app, root) = app_in("frame");
        let output = draw_a_frame(&mut app);
        assert!(
            !output.shapes.is_empty(),
            "a frame with nothing in it is not a frame"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_entity_ghost_draws_without_falling_over() {
        // A class with a model key, and one without, in both a 2D pane and
        // the 3D one -- the missing model (nothing was actually shipped at
        // that path) exercises the "failed to load, cache it as None and
        // move on" path the same way a typo'd model key would in real use.
        let schema = r#"
            class { "name" "prop_ghost_test" "kind" "point"
                key { "name" "model" "type" "model" "default" "props/nonexistent" } }
            class { "name" "info_ghost_test" "kind" "point" }
        "#;
        for class in ["prop_ghost_test", "info_ghost_test"] {
            for kind in [ViewportKind::Top, ViewportKind::Perspective] {
                let root = std::env::temp_dir().join(format!(
                    "chisel-app-ghost-{class}-{kind:?}-{}-{:?}",
                    std::process::id(),
                    std::thread::current().id()
                ));
                let _ = std::fs::remove_dir_all(&root);
                std::fs::create_dir_all(root.join("maps")).unwrap();
                let mut app = ChiselApp::with_schema(root.clone(), &[schema]);
                app.tool.set_kind(ToolKind::Entity);
                app.tool.entity_class = class.to_string();
                app.viewports[0].kind = kind;

                let output = draw_a_frame(&mut app);
                assert!(!output.shapes.is_empty(), "{class} {kind:?}");
                let _ = std::fs::remove_dir_all(&root);
            }
        }
    }

    #[test]
    fn the_gizmo_draws_without_falling_over_with_a_selection() {
        // A brush-and-pixel regression test, not a geometry one -- the math
        // itself is `gizmo`'s own. This exists so a field renamed on one side
        // of the `ChiselApp` <-> `viewports` boundary is caught by `cargo
        // test`, not by opening the editor and watching it panic.
        for mode in [
            Some(crate::gizmo::GizmoMode::Move),
            Some(crate::gizmo::GizmoMode::Rotate),
            None,
        ] {
            let (mut app, root) = app_in("frame-gizmo");
            let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
            app.document.selection.solids.insert(id);
            app.gizmo_mode = mode;

            let output = draw_a_frame(&mut app);
            assert!(!output.shapes.is_empty(), "{mode:?}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn the_name_prompt_draws_and_stays_open_until_it_is_answered() {
        let (mut app, root) = app_in("frame-prompt");
        app.begin_prompt(PromptKind::SaveAs);

        draw_a_frame(&mut app);
        assert!(app.prompt.is_some(), "drawing it must not dismiss it");
        // The field takes the keyboard on the frame it opens, and only then.
        assert!(!app.prompt.as_ref().unwrap().fresh);

        draw_a_frame(&mut app);
        assert!(app.prompt.is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_unsaved_changes_question_draws() {
        let (mut app, root) = app_in("frame-discard");
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.discard_or_ask(Discarding::New);

        draw_a_frame(&mut app);
        assert_eq!(
            app.discarding,
            Some(Discarding::New),
            "asked, and still waiting"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_window_title_names_the_map_and_whether_it_is_saved() {
        let (mut app, root) = app_in("title");
        assert_eq!(app.window_title(), "untitled -- Chisel");

        app.save(Some(root.join("maps/arena.kmap")));
        assert_eq!(app.window_title(), "arena.kmap -- Chisel");

        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        assert_eq!(app.window_title(), "arena.kmap * -- Chisel");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_modal_takes_the_keyboard_from_the_shortcuts_behind_it() {
        let (mut app, root) = app_in("modal-keys");
        app.save(Some(root.join("maps/arena.kmap")));
        app.begin_prompt(PromptKind::SaveAs);

        // Ctrl-S with the dialog open must not save under the old name --
        // that is the name the dialog is asking you to replace.
        app.status = "nothing has happened yet".into();
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key: Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        });
        let _ = kerosene_toolui::run_undrawn(&ctx, input, |ui| app.ui(ui));

        assert!(app.prompt.is_some(), "the dialog is still asking");
        assert_eq!(
            app.status, "nothing has happened yet",
            "the shortcut behind the modal fired"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the brush panel -------------------------------------------------

    /// The editor with one world brush selected.
    fn app_with_a_brush(name: &str) -> (ChiselApp, PathBuf) {
        let (mut app, root) = app_in(name);
        app.document.map.world.solids.clear();
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(128.0));
        app.document.selection.clear();
        app.document.selection.solids.insert(id);
        (app, root)
    }

    #[test]
    fn a_world_brush_draws_its_panel() {
        let (mut app, root) = app_with_a_brush("panel-world");
        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn giving_a_brush_a_type_draws_its_settings_in_the_same_panel() {
        // No mode change, no second page: the type is a setting on the brush
        // and everything else follows from it.
        let (mut app, root) = app_with_a_brush("panel-typed");
        assert!(app.document.set_brush_class(Some("trigger_multiple")));
        draw_a_frame(&mut app);

        // The buffer the panel edits is pointed at the entity that now owns
        // the brushes, without anyone having selected it by hand.
        let (id, class) = app.document.selected_brush_class().unwrap();
        assert_eq!(class, "trigger_multiple");
        assert_eq!(
            app.document.selection.entities.iter().copied().next(),
            Some(id)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_brush_class_draws_without_falling_over() {
        // Including the ones with no settings at all, which is the case that
        // used to look identical to a door.
        let (mut app, root) = app_with_a_brush("panel-all");
        for class in app.brush_classes() {
            app.document.set_brush_class(Some(&class));
            let output = draw_a_frame(&mut app);
            assert!(!output.shapes.is_empty(), "{class}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn putting_a_brush_back_in_the_world_draws_too() {
        let (mut app, root) = app_with_a_brush("panel-untied");
        app.document.set_brush_class(Some("door"));
        draw_a_frame(&mut app);
        assert!(app.document.set_brush_class(None));
        draw_a_frame(&mut app);

        assert!(app.document.selected_brush_class().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_entity_that_chooses_draws_both_sides_of_the_choice() {
        let (mut app, root) = app_in("panel-branch");
        let id = app.document.create_entity("logic_branch", Vec3::ZERO);
        if let Some(e) = app.document.find_entity_mut(id) {
            e.connections
                .push(kerosene_map::Connection::new("OnTrue", "gate", "Lock"));
        }
        app.document.selection.clear();
        app.document.selection.entities.insert(id);

        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_game_offers_an_alternative_to_wire_at_all() {
        // Everything else in the game fires a list. Without a class that
        // chooses, a map can say "when X, do Y" and has no way to say
        // "otherwise do Z" -- and no editor can offer what does not exist.
        let app = app_with_shipped_content();
        let spec = app.schema.get("logic_branch").expect("the game defines it");
        let outputs: Vec<&str> = spec.outputs.iter().map(|o| o.name.as_str()).collect();
        assert!(
            outputs.contains(&"OnTrue") && outputs.contains(&"OnFalse"),
            "{outputs:?}"
        );
        assert_eq!(crate::wiring::opposite_of("OnTrue"), Some("OnFalse"));
    }

    // ---- the frame's furniture ------------------------------------------

    #[test]
    fn every_tool_draws_its_strip_options_and_docks() {
        let (mut app, root) = app_in("frame-tools");
        for kind in ToolKind::all() {
            app.tool.set_kind(kind);
            for tab in [OutlinerTab::Outliner, OutlinerTab::VisGroups] {
                for assets in [AssetsTab::Materials, AssetsTab::Models] {
                    app.outliner_tab = tab;
                    app.show_assets = true;
                    app.assets_tab = assets;
                    let output = draw_a_frame(&mut app);
                    assert!(!output.shapes.is_empty(), "{kind:?} on {tab:?}, {assets:?}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_shortcut_sheet_agrees_with_the_tools() {
        let (_, tools) = dialogs::SHORTCUTS[0];
        for kind in ToolKind::all() {
            assert!(
                tools
                    .iter()
                    .any(|(key, what)| *key == kind.shortcut() && what.starts_with(kind.label())),
                "{kind:?} is {} on the sheet",
                kind.shortcut()
            );
        }
    }

    /// A button wired to a door, and a door; `door_name` is what the door
    /// is actually called.
    fn wired(app: &mut ChiselApp, door_name: &str) -> (u32, u32) {
        let button = app.document.create_entity("button", Vec3::ZERO);
        app.document
            .find_entity_mut(button)
            .unwrap()
            .connect(kerosene_map::Connection::new("OnPressed", "door", "Open"));
        let door = app.document.create_entity("door", Vec3::X * 64.0);
        app.document
            .find_entity_mut(door)
            .unwrap()
            .set("targetname", door_name);
        (button, door)
    }

    #[test]
    fn a_wire_to_a_name_nobody_has_is_broken_until_somebody_has_it() {
        let (mut app, root) = app_in("io-status");
        let (button, _) = wired(&mut app, "gate");
        let connections = app
            .document
            .find_entity(button)
            .unwrap()
            .connections
            .clone();
        let io = app.io_data(button, &connections);
        assert!(io.statuses[0].is_broken(), "{:?}", io.statuses);
        assert!(io.targets.iter().any(|t| t == "gate"));
        assert!(
            io.targets.iter().any(|t| t == "!activator"),
            "specials are offered"
        );

        let (mut app, _) = app_in("io-status-ok");
        let (button, _) = wired(&mut app, "Door");
        let connections = app
            .document
            .find_entity(button)
            .unwrap()
            .connections
            .clone();
        let io = app.io_data(button, &connections);
        assert_eq!(
            io.statuses[0],
            crate::wiring::Status::Ok,
            "names ignore case"
        );
        assert!(
            io.inputs_for[0].iter().any(|i| i.name == "Open"),
            "the door's inputs are offered"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_entitys_outputs_and_inputs_tabs_draw() {
        let (mut app, root) = app_in("io-tabs");
        let (button, door) = wired(&mut app, "door");
        for (id, tab) in [
            (button, EntityTab::Outputs),
            (door, EntityTab::Inputs),
            (door, EntityTab::Properties),
        ] {
            app.document.selection.clear();
            app.document.selection.entities.insert(id);
            app.entity_tab = tab;
            assert!(!draw_a_frame(&mut app).shapes.is_empty(), "{tab:?}");
            assert_eq!(app.entity_tab, tab, "the tab stays where it was put");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_selected_entitys_wiring_is_drawn_both_ways() {
        let (mut app, root) = app_in("io-lines");
        let (button, door) = wired(&mut app, "door");
        let lines = |app: &ChiselApp| {
            app.entity_helpers()
                .into_iter()
                .filter(|h| matches!(h, crate::helpers::Helper::Lines { xray: true, .. }))
                .count()
        };
        app.document.selection.clear();
        assert_eq!(lines(&app), 0, "nothing selected, no wires");
        app.document.selection.entities.insert(button);
        assert_eq!(lines(&app), 1, "the button's output");
        app.document.selection.clear();
        app.document.selection.entities.insert(door);
        assert_eq!(lines(&app), 1, "the door's input");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_pane_layout_draws() {
        let (mut app, root) = app_in("frame-layouts");
        for layout in PaneLayout::all() {
            app.set_pane_layout(layout);
            assert_eq!(app.pane_layout(), layout);
            assert!(!draw_a_frame(&mut app).shapes.is_empty(), "{layout:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_model_picked_in_the_asset_dock_arms_the_entity_tool() {
        let (mut app, root) = app_in("frame-model-pick");
        app.tool.entity_class = "light".into();
        app.apply_browsed(
            &Browsing::Model {
                row: None,
                current: String::new(),
            },
            "props/crate",
        );
        assert_eq!(app.tool.kind, ToolKind::Entity);
        assert_eq!(app.tool.entity_class, "prop_static", "a light has no model");
        assert_eq!(app.placement_model().as_deref(), Some("props/crate"));

        // And what it places carries the model, as one undo step.
        let keys = app.tool.entity_keys.clone();
        let depth = app.document.undo_depth();
        let id = app
            .document
            .create_entity_with("prop_static", Vec3::ZERO, &keys);
        assert_eq!(app.document.undo_depth(), depth + 1);
        assert_eq!(
            app.document.find_entity(id).unwrap().get("model"),
            Some("props/crate")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pane_can_be_maximised_and_put_back() {
        let (mut app, root) = app_in("frame-maximise");
        app.active = 2;
        app.toggle_maximised();
        assert_eq!(app.maximised, Some(2));
        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty());
        app.toggle_maximised();
        assert_eq!(app.maximised, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_materials_tab_applies_to_the_selection() {
        let (mut app, root) = app_with_a_brush("materials-tab");
        let material = app.materials[1].clone();
        app.apply_browsed(&Browsing::Material, &material);
        assert_eq!(app.document.current_material, material);
        let faces = app.document.map.world.solids[0].sides.iter();
        assert!(
            faces.clone().all(|s| s.material == material),
            "applied to every face"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn starting_a_compile_closes_the_settings_and_feeds_the_output_panel() {
        let (mut app, root) = app_in("compile-output");
        app.save(Some(root.join("maps/arena.kmap")));
        app.show_compile = true;
        app.compile_now(Quality::Fast);
        assert!(
            !app.show_compile,
            "the dialog is done once the compile starts"
        );
        assert!(app.compiling() || app.compile_failed().is_some());
        // Whatever the compilers made of it, the log is readable as lines.
        for _ in 0..50 {
            if let Some(job) = &mut app.compile {
                job.poll();
                if job.finished {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = app.output_lines();
        app.compile = None;
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- clipboard and autosave ------------------------------------------

    #[test]
    fn copy_then_paste_adds_a_copy_a_step_over_and_a_cut_pastes_in_place() {
        let (mut app, root) = app_with_a_brush("clipboard");
        app.copy();
        app.paste();
        assert_eq!(app.document.map.world.solids.len(), 2);
        let step = app.document.grid.size;
        let moved = app.document.map.world.solids[1].bounds().min;
        assert_eq!(moved, Vec3::new(step, step, 0.0));

        app.cut();
        assert_eq!(app.document.map.world.solids.len(), 1);
        app.paste();
        assert_eq!(app.document.map.world.solids.len(), 2);
        assert_eq!(
            app.document.map.world.solids[1].bounds().min,
            moved,
            "a cut goes back where it came from"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ctrl_c_and_ctrl_v_reach_the_clipboard_as_egui_events() {
        let (mut app, root) = app_with_a_brush("clipboard-keys");
        let ctx = egui::Context::default();
        let run = |app: &mut ChiselApp, event: egui::Event| {
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = kerosene_toolui::run_undrawn(&ctx, input, |ui| app.shortcuts(ui.ctx()));
        };
        run(&mut app, egui::Event::Copy);
        run(&mut app, egui::Event::Paste(String::new()));
        assert_eq!(app.document.map.world.solids.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_edited_map_is_autosaved_once_and_a_save_clears_it() {
        let (mut app, root) = app_in("autosave");
        assert!(!app.write_autosave(), "an untouched map is not written");

        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        assert!(app.write_autosave());
        let copy = root.join("maps/untitled.kmap~");
        assert!(copy.exists());
        assert!(!app.write_autosave(), "nothing changed since");

        app.save(Some(root.join("maps/a.kmap")));
        let beside = root.join("maps/a.kmap~");
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        assert!(app.write_autosave());
        assert!(beside.exists());
        app.save(None);
        assert!(!beside.exists(), "saving is what the copy was guarding");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_autosave_is_offered_and_recovering_it_marks_the_map_modified() {
        let (mut app, root) = app_in("recovery");
        let map = root.join("maps/a.kmap");
        app.save(Some(map.clone()));
        let saved_solids = app.document.map.world.solids.len();

        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        assert!(app.write_autosave());
        // The mtime granularity of some filesystems is coarse.
        std::thread::sleep(std::time::Duration::from_millis(50));
        crate::autosave::write(&app.document.map, &root.join("maps/a.kmap~")).unwrap();

        app.open(map);
        assert!(app.recovery.is_some(), "a newer autosave is offered");
        assert_eq!(app.document.map.world.solids.len(), saved_solids);

        let path = app.recovery.take().unwrap();
        app.recover(&path);
        assert_eq!(app.document.map.world.solids.len(), saved_solids + 1);
        assert!(app.document.is_modified());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bookmark_brings_a_pane_back_to_where_it_was_taken() {
        let (mut app, root) = app_in("bookmarks");
        app.active = 0;
        app.viewports[0].eye = Vec3::new(100.0, 200.0, 300.0);
        app.set_bookmark(2);
        app.viewports[0].eye = Vec3::ZERO;
        app.viewports[0].size = (640.0, 480.0);

        app.go_to_bookmark(2);
        assert_eq!(app.viewports[0].eye, Vec3::new(100.0, 200.0, 300.0));
        assert_eq!(
            app.viewports[0].size,
            (640.0, 480.0),
            "the pane keeps its size"
        );

        app.go_to_bookmark(5);
        assert!(app.status.contains("empty"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn go_to_selects_and_frames() {
        let (mut app, root) = app_with_a_brush("goto");
        let id = app.document.map.world.solids[0].id;
        app.document.selection.clear();
        assert!(app.go_to(&id.to_string()));
        assert!(app.document.selection.solids.contains(&id));
        assert!(!app.go_to("zzz"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_autosave_timer_starts_on_the_first_frame_whatever_the_clock_says() {
        let (mut app, root) = app_in("autosave-clock");
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        let ctx = egui::Context::default();
        // A host whose clock is the time of day, not the time since start.
        let at = |t: f64| egui::RawInput {
            time: Some(t),
            ..Default::default()
        };
        let _ = kerosene_toolui::run_undrawn(&ctx, at(1.7e9), |ui| app.tick_autosave(ui.ctx()));
        assert!(!root.join("maps/untitled.kmap~").exists());
        let _ =
            kerosene_toolui::run_undrawn(&ctx, at(1.7e9 + 61.0), |ui| app.tick_autosave(ui.ctx()));
        assert!(root.join("maps/untitled.kmap~").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
