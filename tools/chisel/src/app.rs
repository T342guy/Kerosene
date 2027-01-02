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
mod mesh_tools;
mod modelling;
mod navigate;
mod options_bar;
mod outliner;
mod panel;
mod properties;
mod report;
mod shortcuts;
mod status;
#[cfg(test)]
mod tests;
mod toolbar;
mod transform;
mod viewports;
mod visgroups;
mod widgets;
pub use crate::document::SelectMode;
pub use hover::Hovered;
pub use layout::LAYOUT_FILE;
pub use mesh_tools::{MeshNumbers, MeshTool};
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
    "tools/skybox",
];

/// What the asset browser is being used to pick.
#[derive(Clone, Debug, PartialEq)]
pub enum Browsing {
    /// The material new meshes wear, and what a click paints onto the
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
/// menu item with the answer baked in. "save as maps/untitled.kscene" was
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
    /// Corners, edges or faces being dragged.
    part_drag: Option<modelling::PartDrag>,
    /// A box being dragged around some, to pick them.
    marquee: Option<modelling::Marquee>,
    /// How far, how wide and how many, for the mesh tools.
    pub mesh_numbers: MeshNumbers,
    /// The mesh tool being pointed at, whose result the panes draw.
    trying: Option<MeshTool>,
    /// Whether the smoothing angle is being dragged.
    smoothing_drag: bool,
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
    /// The meshes picked out of an entity: their own keys, edited under the
    /// entity's in the same tab.
    mesh_properties: Option<PropertyEdit>,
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
                TargetId::Mesh(id) => document.map.editor_data(ObjectId::Mesh(id)),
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
                        TargetId::Mesh(id) => Some(ObjectId::Mesh(id)),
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
/// key can be added to any mesh, face or entity from the row at the bottom.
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
            part_drag: None,
            marquee: None,
            mesh_numbers: MeshNumbers::default(),
            trying: None,
            smoothing_drag: false,
            show_assets: false,
            assets_tab: AssetsTab::Materials,
            two_panes: false,
            layout_file: None,
            saved_layout: String::new(),
            pointer_world: None,
            content_note: String::new(),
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
            mesh_properties: None,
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
        // `worldspawn` is `kind any` because its meshes are the world. It is
        // not something anyone places.
        names
            .into_iter()
            .filter(|n| *n != "worldspawn")
            .map(str::to_string)
            .collect()
    }

    /// Classes that are made of meshes.
    pub fn mesh_classes(&self) -> Vec<String> {
        let names = self.schema.names_of_kind(ClassKind::Mesh);
        if names.is_empty() {
            return vec!["detail".into(), "wall".into(), "trigger_multiple".into()];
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
                if self.document.path.as_ref() != Some(&path) {
                    // It was made of meshes, and is not any more.
                    self.status = match &self.document.path {
                        Some(new) => format!("opened as meshes; saving writes {}", new.display()),
                        None => "opened as meshes; saving asks for a name, since there is a \
                                 .kscene of this one already"
                            .into(),
                    };
                }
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
