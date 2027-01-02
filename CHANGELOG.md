# Changelog

Every notable change to Kerosene. The version is the `kerosene` crate's and
follows [Semantic Versioning](https://semver.org) on that crate's public API;
[Versioning](src/docs/versioning.md) says exactly what that covers. The
format is [Keep a Changelog](https://keepachangelog.com).

Until `1.0.0`, pre-releases (`-aN` alpha, `-bN` beta, `-rc.N`) may break
the API between one another. Breaking changes are listed under **Changed**
with what to do about them.

## [Unreleased]

### Added
- `bench <seconds> [name] [quit]`, a console command that turns once round
  while timing every frame and writes the frame, CPU and GPU times under
  `bench/` in the player's directory. `r_speeds` shows CPU and GPU time too.
- `cargo xtask bench`, in the repository: builds, plays and draws two levels
  and reports how long all of it took, beside an earlier run's numbers if
  there are any.
- `kerosene::lifecycle`, the start/stop manager. Anything that runs its own
  threads is a `Module`; the manager starts modules in phases (the engine's,
  then module crates', then the game's), preloading all of them before
  starting any, and stops them in exactly the reverse order, signalling and
  joining each module's named threads (`kerosene-<module>-<thread>`) and
  giving up on one that will not stop rather than hanging the exit.
- `Game::modules`, so a game can bring modules of its own. It is optional,
  and a game that does not implement it is unchanged.
- `Engine::spawn_job` and a bounded pool of streaming workers (at most four,
  fewer on a small machine; `KEROSENE_THREADS` overrides the count) in place
  of one unnamed, unjoined thread per level section.
- `TrackingAllocator`, a counting global allocator, and the `mem` console
  command: live and peak bytes, allocation counts, and a breakdown by module.
  Install it with a `#[global_allocator]` line in `main.rs`; `kerosene-tools
  new` puts it in new games, and without it `mem` says tracking is off.
- `kerror::EngineError::Thread`, a fatal error for a managed thread that
  panics.
- Bloom: bright things glow. `r_bloom` turns it off, as does the new switch
  in the options menu, and `r_bloom_intensity` says how much (0.1).
- Fog, set on a map's `worldspawn`: `fogenable`, `fogcolor`, `fogstart`,
  `fogend` and `fogmaxdensity`. Chisel lists them with the rest of its keys.
  `r_fog 0` draws without it, and is a cheat.
- Demos: `record`, `stop`, `playdemo` and `demos`, and `--playdemo` to play one
  with no window and fail if it comes out differently. `Engine::record_demo`,
  `play_demo`, `stop_demo` and `demo_result` are the same for a game, and
  `Engine::state_fingerprint` is the checksum they compare. Mark a game's own
  command or convar `ConVarFlags::DONT_RECORD` if it has no business in one.
- Wallruns, double jumps and slides, each off until `sv_wallrun`,
  `sv_airjumps` or `sv_slide` turns it on. The numbers behind them are convars
  too. `engine.player.moved` tells a game which of them happened this tick.
- Sounds for footsteps, landings and props knocking into things, by
  `$surfaceprop`. The engine played footsteps before and shipped none.
  `impact/<surface>/1` to `3` is the new name to give a file, and
  `phys_impact_min_speed` how hard a knock has to be.
- `Engine::set_view_model` draws a model in the player's hands: in front of
  every wall, with a field of view of its own (`cl_viewmodel_fov`).
- `ModelRole::Drawn`, for a class whose model is seen and not collided with.
- `wait` takes a number of frames: `wait 60`.
- `$selfillumscale`, how many times brighter than its texture a
  `$selfillummask` glows, for bloom to spread.
- `r_speeds` counts the props drawn, and the props there are.
- `smoothing`, a key of a mesh in a `.kscene`: the angle, in degrees, under which
  two of its faces that meet are shaded as one curve. Without it they are flat.
- A mesh in a level is solid, lit and hides what is behind it, as it is. It
  collided as a stack of 8-unit slabs, and hid nothing.
- **Scenes in scenes.** Any number can be loaded beside the one the game is in:
  `Engine::add_scene`, `remove_scene`, `scenes` and `preload_scene`. Files are
  read on the worker threads, so bringing one in does not stop the game, and
  `Game::scene_added` says when it is there. What is in one is solid, drawn,
  walked over by NPCs, saved, recorded in demos and reloaded when it is rebuilt,
  like anything else.
- **Prefabs.** A scene with `prefab` set on its `worldspawn` can be put down as
  often as it is wanted, with the new `instance` entity. Each copy has names and
  wiring of its own: what the prefab calls `door` is `gate1-door` in the copy
  called `gate1`. Keys of what is in it are set from outside as `door.speed`,
  and it reaches out by firing `FireUser1` at `!parent`, which comes out of the
  `instance` as `OnUser1`. One in a map is built and lit as part of it, unless
  its `mode` is `live` or the game made it with `Engine::spawn_prefab`.
- **Parents.** Any entity hangs from another with the `parent` key, the
  `SetParent` and `ClearParent` inputs or `EntityWorld::set_parent`, and goes
  where that goes. `origin` and `angles` are still where it is in the world;
  `local_pose` is where it is from its parent. What hangs from something that is
  removed goes with it.
- `Engine::set_persistent` keeps an entity, or the whole of a scene that was
  added, when the game moves on to another scene. `new_game` keeps nothing.
- All of it from scripts, as `load_scene`, `add_scene`, `spawn_prefab`,
  `remove_scene` and an entity's `set_persistent`, and from the console, as
  `scene_add`, `prefab`, `scene_remove` and `scenes`.
- `Pose::place`, `locate` and `direction_to_local`.
- **Things are lit by where they are.** Radiance lights points all through a
  level's open space as well as its surfaces, and props, what the player holds
  and prefabs that are not baked in are each lit by the points around them: from
  the side the lamp is on, in its colour, and in the dark when they are in the
  dark. They all had one fixed light before, in every level. It fades as a thing
  moves. Radiance takes 5 to 15 per cent longer over it.
- Static props cast shadows, baked with the rest of the light, and light comes
  back off them. One that is `$translucent` or `$alphatest`, or has a `parent`,
  casts none. Radiance reads their models from the content tree, which
  `--content` says the whereabouts of as it does for the other compilers.
- **Chisel edits meshes.** The select tool picks corners, edges and faces as
  well as whole things (`shift-1` to `shift-4`), in the 3D view as in the flat
  ones, and what is picked is dragged where it should go. A face follows the way
  it looks, and with `shift` held it grows new faces behind it. Dragging from
  empty space picks what is in the box. The gizmo moves and turns what is
  picked.
- Tools for what is picked: extrude, inset, bevel, loop cut, split, connect,
  bridge, merge and flip. They are in the strip under the toolbar, in the new
  *Mesh* menu and on `alt` and a letter, and pointing at one draws what it would
  do. `ctrl-A` picks every corner, edge or face of what is selected.
- The smoothing angle is beside them while whole meshes are being picked, and the
  3D view shades a mesh by it, as the game does.
- Ten shapes to draw, each one mesh: box, wedge, cylinder, cone, sphere, torus,
  pipe, arch, curved ramp and stairs. What is round is shaded as round.
- Chisel says whether a mesh collides as one solid piece or face by face.

### Changed
- **Maps are made of meshes, in `.kscene` files.** Brushes are gone. Chisel
  opens a `.kmap`, makes meshes of what is in it and saves it as a `.kscene`
  beside it; do that once for each map, and delete the old one. Kiln builds only
  `.kscene` files, and names any `.kmap` it finds without one.
- In class definitions, `"kind" "brush"` is `"kind" "mesh"`, and `ClassKind` and
  `ClassKind::takes_meshes` say the same. The `brush` class, a wall that can be
  switched off, is `wall`.
- Chisel's *Tie to entity* and *Convert to mesh* are gone. What a mesh is -- part
  of the world, a door, a trigger -- is chosen at the top of its panel. *Merge*
  is *Join*.
- **The engine has scenes, not a map**, and its Rust API says so. Rename these:

  | Was | Is |
  |---|---|
  | `Engine::load_map`, `request_map`, `unload_map` | `load_scene`, `request_scene`, `unload_scene` |
  | `Engine::has_level`, `map_name` | `has_scene`, `scene_name` |
  | `Engine::level` | `main_scene`, `sky_color`, `fog` and `nav` |
  | `Engine::brush_model_poses`, `interpolated_brush_model_poses` | `drawn_geometry` |
  | `Game::map_loaded`, `map_unloading` | `scene_loaded`, `scene_unloading` |
  | `Entity::brush_model` | `scene_model` |

  What a player or a map sees keeps its name: `map` and `changelevel`, the
  `map_loaded` UI event, `on_map_start`.
- Compiled levels, saved games and demos are in a new format each. Build maps
  again with `kerosene-tools kiln`, which now does so by itself when the engine
  has moved on; old saves and demos are refused.
- A visgroup cannot be streamed any more. Give what should be loaded apart from
  the rest a `section`, or put it in a prefab whose `mode` is `streamed`.
- `EntityWorld::load_from_kv` returns how many entities it made, and cannot
  fail: `SpawnError` and `load_from_lump` are gone. `EntityWorld::load`, with a
  `Placing`, puts a scene's entities anywhere, under any prefix.
- `TraceHit` and `DecalRequest` say which scene was hit.
- In `kerosene::internals`: the GPU is told where things are from the camera,
  and not from the middle of the world, so nothing shakes a long way out. Depth
  runs from 1 at the eye to 0 far off. Materials are shared by everything that
  wears them, in `Renderer::materials`, and levels upload from any thread.
- **A level is no longer a BSP.** Cleave compiles a map to a `.kscene_c`,
  which holds its triangles in chunks, its collision as convex solids and
  triangles in a bounding-box tree, and its open space as cells. The `.kbsp`,
  `.kprt`, `.kwalk` and `.kleak` files are gone: delete them, and build a
  project's maps again with `kerosene-tools kiln`. A level of 200 rooms builds
  in 12 seconds and loads in 0.06, from 245 and 1.2.
- A level does not have to be sealed. `--ignore-leaks`, `--no-fill`,
  `--portals` and Umbra's `--fast` are gone with leaks, as are the editor's
  leak line and its check box. `tools/hint`, `tools/skip` and `areaportal` do
  nothing, and nothing needs them: take them out.
- A level may reach 131072 units from its middle, up from 16384.
- The `origin` of a door, a platform or anything else with a shape is where it
  is: the middle of its meshes, or where its `origin` key puts its hinge. It was how
  far it had moved from where it was built, so a shut door was at `0 0 0`. Code
  that compared one with zero asks `Mover::closed` instead. A turned one turns
  about that place.
- Light bounces off a surface by how bright its own texture is, tinted by
  `$color`. Every surface bounced half before, so rooms are lighter or darker
  than they were; change their lamps if it shows.
- A prop in a level with no lights, or out of them, is as dark as the walls. It
  looked the same everywhere; give a level that relied on it a lamp.
- In `kerosene::internals::render`, `ModelUniform::with_probe` and
  `with_transform` are `ModelUniform::new`, which like `ModelInstance::new`
  takes `Surroundings`: a probe, and the light around the thing.
- Glass lets light and sight through: any material that is `$translucent` or
  `$alphatest`. So does a grate.
- A cordon keeps every shape that reaches into it whole, where it cut them.
- Props stop the player, and shots, with their real shape: a barrel is round,
  and a crate on its corner leans. The box around them did.
- `kerosene::internals::bsp` is `kerosene::internals::world`, and `Bsp` is
  `World`. `Engine::level().bsp` is `.world`.
- `kerosene::vfs::ext` loses `BSP`, `WALK`, `PORTALS` and `LEAK` and gains
  `SCENE_COMPILED`. `toolchain::MapStages` loses `ignore_leaks`.
- `FrameStats::cluster` is an `Option<u16>`, and so is every other cluster;
  `None` is inside a wall. In `kerosene::internals::render`, `WorldMesh` and
  `LightmapAtlas` are gone: the compiler does what they did.
- `kerosene::math` loses what only the BSP compiler used: `PlaneSet`,
  `Pose::about` and `Pose::pivot`, `Aabb::longest_axis` and `rounded_out`, and
  `Winding::base_for_plane` and `is_huge`. `Winding::faces_of` takes the place
  of the last two.
- `snd_acoustics_debug` counts a room's cells, where it counted its leaves.
- Radiance leaves out a lamp where it is too far off to light anything by half
  of one step of brightness. It was tracing shadow rays for a room's lamp a
  kilometre away. Levels look as they did and bake sooner.
- Bloom is on by default, so every map looks a little different. Set
  `r_bloom 0` in `Game::setup` for a game that should look as it did.
- Props out of sight are not drawn, and a light's shadow map is drawn only
  with the props that light can see. A map with 700 crates, seen side-on,
  went from 415 to 880 frames a second on an RTX 3060.
- A physics prop is the shape of its model and no longer the box around it, so
  a barrel rolls. Its mass is over that shape's volume. Static props likewise.
- Ducking brings the view down over a seventh of a second. It used to jump.
  `sv_duck_view_speed 0` has it jump.
- Footsteps are 96 units apart, up from 32, which was ten a second at a run.
- Console commands that act on the game take effect at the start of the next
  tick, rather than between frames. A game handling its own in
  `Game::console_request` may be called more than once a frame.
- A `trigger_teleport` turns the player to face the way its destination does,
  as `point_teleport` already did. Set the destination's `angles` if a map
  relied on the player keeping the facing they walked in with.
- Rust 1.95 or later is required, up from 1.94.
- `Game::ui` is given the window's `egui::Ui` instead of the `egui::Context`.
  egui's panels now go inside a `Ui`. Change the signature to
  `fn ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui)`, show panels on
  `ui`, and show an `Area` or `Window` on `ui.ctx()`.
- The libraries a game sees through `kerosene` are upgraded: `egui` 0.32 to
  0.38, `glam` 0.32 to 0.33, `bevy_ecs` and `bevy_reflect` 0.19 to 0.20. A
  game that calls them directly follows their own changelogs. Underneath,
  `wgpu` goes from 25 to 30, `taffy` from 0.9 to 0.17 and `box3d-rust` from
  0.2 to 0.5.

### Fixed
- A trigger that has been turned is touched where it is. The box around it was.
- A map whose textures, models or prefabs are read while the game runs does not
  stop it: they are read on the worker threads.
- Loading a large level is quick. Working out where NPCs can walk compared
  every piece of floor with every other.
- A small mesh face a long way from the middle of the map faces the way it
  should. Its direction was rounded, by enough to shade it wrongly.
- The sky is the one a map's `skyname` names. Nothing read it: every map had
  the engine's own. It is a material's path, so a map that still says
  `sky_kero`, as every new one did, should say `dev/sky_kero`; the console says
  so when it will not load.
- A sky has no thin line down it where its picture's two ends meet.
- More than 512 props and brush models can be drawn at once, and more than 64
  animated ones. The ones past the limit were left out.
- The same input gives the same game. Props were simulated in whatever order a
  hash map had them in, so a heap of crates fell differently each time.
- `wait` works in a config file and in an alias. It held up only commands
  queued one at a time, and did nothing in either.
- A `detail` brush is solid to the player and to shots. It was solid only to
  props: the player walked through it.
- Props fall through a `breakable` once it breaks, and pass a `wall_toggle`
  while it is hidden. Every brush class the map compiler does not know by
  name -- those two, and any a game defines -- was fixed in place as far as
  props were concerned, so one that moved did not move for them either. Maps
  do not need compiling again.
- A game module that fails to start no longer stops streamed sections from
  ever loading. The workers that build them had been stopped with it, and
  work sent to them was dropped.
- A map whose entities do not parse leaves the running level as it was. It
  used to leave the old level on screen with nothing in it.
- A `kerosene::lifecycle::Manager` that was stopped can be started again; its
  threads used to be told to stop as they began.
- Ctrl+C cannot allocate from inside the signal handler.
- `gap` in a `.kcss` file is respected beside an automatic margin. The bar at
  the bottom of the stock `status.kui` panel sat 40 pixels short of it.
- Chisel's asset browser shows every swatch. The last ones in a full row were
  laid out past the edge of the dock, under the inspector.
- Tool windows rest when nothing is happening. Every frame asked for the
  next, so the toolset drew as fast as the machine allowed for as long as it
  was open. Timed redraws -- tooltips, and Chisel's autosave -- come when they
  are due.
- In Chisel, `ctrl-shift-Z` redoes and `alt-enter` opens the properties. Each
  was taken for the same key without its modifiers: redo undid a second step,
  and `alt-enter` applied the clip tool.
- In Chisel, `ctrl-V` pastes what `ctrl-C` copied. Only the Edit menu did.
- A text field in Chisel gets the keys pressed in it: `ctrl-A` selects its
  text, where the editor's shortcuts used to swallow it.
- `kerosene-tools new --kerosene-path` takes the repository, as it says it
  does. The game it made would not build: it depended on the workspace and not
  on the crate inside it.
- The Models tab's rescan button is on the panel; the filter field pushed it
  off the edge.

## [1.0.0-a4] - 2026-09-28

### Added
- The toolset window is rebuilt around a sidebar of seven tabs -- Home,
  Assets, Editor, Models, Sound, Build, Archive (`ctrl-1`..`ctrl-7`) -- a top
  bar with a search box, Play and the running jobs, and a refreshed theme
  that Chisel, Timbre and Loupe share.
- A command palette (`ctrl-P` or `ctrl-K`): fuzzy search over every tab,
  job, map, model, sound and recent project.
- An Assets tab: every file in the content tree by category, searchable and
  sortable, with whether each source's compiled form is there and up to
  date; double-click opens a map, model or sound in its tool.
- A start page: recent projects, and forms to open a project, start a new
  game (`new`) or make a project of a folder (`init`) without a terminal.
  Projects can be switched without restarting; an unsaved map is asked
  about first.
- Build jobs can be cancelled, and show their elapsed time. The Build tab
  offers *rebuild everything*, *ignore leaks* and *dry run*, and a Clean
  button. The Archive tab lists the archive's contents as a table and says
  when it is older than what it packs.
- The output panel counts each log's errors and warnings, filters by text or
  to problems only, copies a whole log, and draws only the rows on screen.
- `kerosene-tools --example shot` renders any tab off screen to a PNG.
- Chisel's 3D view renders on the GPU, through a paint callback in the
  toolset's own window: it keeps up with a whole level while flying, props
  are drawn as their models, and a selection is outlined faintly through
  walls. The software rasteriser remains for tests and thumbnails.
- Entity helpers, declared in a `.kdef` with `helper { "type" ... }`:
  `model`, `lightradius`, `lightcone`, `sphere`, `frustum`, `direction`,
  `line` and `rect`, drawn in the 3D and flat views for the selection, every
  entity, or none. The stock classes declare theirs -- light cones and
  radii, sound radii, panel rectangles, facing arrows. `ClassSpec::helpers`,
  `HelperSpec` and `HelperKind` in `kerosene::entity::schema`.
- Chisel's layout follows Hammer 5: a toolbar for what applies everywhere,
  an options bar for the tool in hand, an outliner above the properties, and
  the asset browser docked along the bottom -- whose Models tab arms the
  entity tool with the model clicked. One, two or four views. The layout is
  remembered between sessions (`chisel.layout` in the user data directory).
- Hover cards in every view: what an entity is, its name, keys and wiring;
  a brush's size and the face's material.
- Entities can be picked in the 3D view (they could not be), and a
  double-click opens the properties of what it selected.
- Entity I/O in Hammer's form: an Outputs list with a green, yellow or red
  light on every connection saying whether it will do anything and why, a
  form for the picked one that offers the target's actual inputs with their
  help, copy and paste of connections, and an Inputs tab listing everything
  that fires at the entity. The selected entity's wiring is drawn in the
  views. `Map → Check for problems` lists every broken wire.
- Brush modelling: the select tool's vertex, edge and face modes
  (`Shift+2`..`Shift+4`), with handles dragged in the flat views, extrude,
  and merge; an edit that would make a brush concave is refused with the
  reason. `F` frames the selection; `F1` shows every shortcut.
- `kerosene_toolui::App::gpu_ready`, telling an app the window has a GPU and
  what egui renders into.
- Chisel examples `gpu_shot` and `ui_shot`: the GPU 3D view, and the whole
  editor window, rendered off screen to a PNG.

- `kiln --watch` builds again whenever a source changes, and
  `play --watch` does it while the game runs. The engine's new
  `map_autoreload` convar, which `play --watch` turns on, reloads a rebuilt
  map with the player where they stood.
- `kerosene::vfs::toolchain::MapStages`: the compilers a map goes through
  and what each is told, shared by Chisel's compile and Kiln so the two
  cannot build a map two ways.
- `Engine::teleport_player`, and `Vfs::disk_path` for the loose file behind
  a virtual path.
- Developer commands: `god`, `buddha`, `notarget`, `kill`, `give`,
  `getpos`, `setpos`, `setang`, `ent_fire` (by name, class or `!picker`),
  `ent_create`, `ent_remove`, `ent_info`, `restart`, `maps`, `revert`,
  `host_writeconfig`, `host_timescale` and `screenshot`. See the new
  [console](src/docs/console.md) page.
- Tab completes arguments as well as commands: maps, saves, sounds, classes
  and convars. `Console::register_completer` gives a game's commands the
  same, and `Console::complete_line` is what the overlay asks.
- The console's history is kept between sessions, in
  `cfg/console_history.txt`.
- `r_fullscreen` (window, borderless, exclusive), in the options menu too,
  and the launch flags `-w`, `-h`, `-fullscreen` and `-windowed`.
- `Engine::kill_player`, `Engine::aimed_entity`, `Engine::write_config`,
  `Engine::save_console_history`, and `god`, `buddha` and `notarget` for a
  game to read.
- A front end. A windowed game opens on a main menu (`ui/menus/main.kui`,
  named by `ui_mainmenu`) with New Game, Load, Options and Quit, behind a
  two-second "Made with Kerosene" splash (`ui_splash`, `-nosplash`). New
  Game loads the project's start map. A `+map`, `-nomenu`, a headless run and
  `kerosene-tools play` go straight in as before.
- The pause menu has Save and Load pages listing the saves, and Quit to
  menu. The options page is `ui/menus/options.kui` and the save list
  `ui/menus/saves.kui`, each included by both menus.
- A loading screen (`ui/menus/loading.kui`, `ui_loading`), drawn for the
  frame before a map or save loads so the window does not freeze on the last
  picture.
- A map that fails to load says why on the main menu (`error.message`), not
  only in the console.
- `newgame` and `disconnect`; `Engine::new_game`, `new_game_map`,
  `unload_map`, `end_game`, `show_splash`, `set_loading_screen` and
  `publish_saves`; `EngineConfig::new_game_map`.
- Gameplay classes: `func_breakable`, `func_wall_toggle`, `point_hurt`,
  `point_teleport`, `item_healthkit`, `item_generic`, `player_speedmod` and
  `game_end`, with their schema for Chisel. `FireUser3`/`FireUser4` and
  `OnUser3`/`OnUser4` on every entity.
- Damage and touch for classes: `ClassDef::on_damage` and
  `ClassDef::on_touch`, with `Engine::damage_entity`, which also fires
  `OnDamaged` on anything it hits. The stock weapons damage what they shoot,
  so glass breaks.
- A trigger with spawnflag 8 notices physics props as well as the player.
- `kerosene-resource`: the one compiled resource container (a header with
  the kind and a hash of the source, then typed blocks: the payload, the
  other resources it needs, and how it was compiled), `Resource<T>`
  handles with a cache that loads now or later and reloads in place, and
  the table of asset types. See `src/docs/formats.md`.
- `cargo xtask layers`, run by CI: every crate depends only on the layers
  below it, and subsystems never on each other (`src/devnotes/crate-map.md`).

- `kerosene-reflect` and `kerosene-ecs`: entity fields are declared once, as
  fields of a component with `Key`, `Label`, `Help`, `Widget`, `Hidden`,
  `Transient` and `Networked` attributes. The map loader, saves, the
  editor's keys and scripts all read that declaration. Entities live in a
  pinned `bevy_ecs` behind `kerosene_ecs::prelude`.
- `EntityWorld::keyvalue`, `keyvalue_f32`/`_i32`/`_bool`/`_text`,
  `set_keyvalue`, `keyvalues` and `is_disabled`: a key wherever it lives.

### Changed

- **Breaking:** the brush-entity classes lose their `func_` prefix: `door`,
  `detail`, `brush`, `button`, `ladder`, `breakable`, `wall_toggle`, `rotating`,
  `illusionary`, `areaportal`, `occluder`, `water`, `liquid`, `door_rotating`,
  `movelinear`, `platform`, `tracktrain`, `physbox`. Maps and `.kdef` files that
  name the old ones need the same edit; there is no shim.
- `kerosene-render`'s camera, world mesh, lightmap, lights, probes, decals
  and BRDF tables moved to `kerosene-scene`. `kerosene::internals::render`
  still exports them.
- `kerosene-rigid` is folded into `kerosene-physics` as `physics::rigid`, and
  `RigidWorld` is now `PhysicsWorld`. `kerosene::internals::rigid` is gone.
- Device creation, surface configuration and frame read-back moved into
  `kerosene-rhi`.
- New `kerosene-material` holds material loading and binding, out of
  `kerosene-render`. `kerosene::internals::material` exposes it.
- `PhysicsWorld` builds a map's world and mover bodies from a `Bsp`.
- `kerosene-render`'s `gpu`, and the engine's `engine` and `host`, are split
  into modules, and the host's frame is a handful of steps rather than one
  function. No behaviour changed.
- `render`, `material`, `engine` and `toolui` reach wgpu as
  `kerosene_rhi::wgpu`; only `kerosene-rhi` depends on the crate, and
  `cargo xtask layers` checks it.
- **Entity classes are components.** `ClassDef::component` gives a class the
  components its entities carry; the stock game's classes keep their keys
  and state in them rather than in loose fields. Read a key with
  `EntityWorld::keyvalue*`, not `Entity::fields`, when the class may be a
  component's. Scripts' `set` and `ent_info` go through the same path.
- **Materials are compiled.** Alchemy (and so `kiln` and Chisel) compiles
  each `.kmat` to a `.kmat_c` beside it, and the engine loads that; `.kmat_c`
  is packed instead of `.kmat`. A project not rebuilt since still runs from
  its `.kmat` files, with a warning each. `kerosene_asset::material_path`
  now names the `.kmat_c`; `material_source_path` names the source.
- `.ktex` and `.kmdl` are written in the resource container. Files written
  before still load.
- **Breaking:** `EntityWorld::load_from_bsp(&Bsp)` is
  `load_from_lump(&KeyValues, &[Aabb])`: pass `bsp.entities_kv()?` and
  `bsp.model_bounds()`.
- **Breaking:** `UiRenderer::upload_atlas` takes the atlas's pixels, and
  the caller checks its `dirty` flag. `kerosene_config::gpu` is
  `kerosene_rhi::gpu`. The UI draw list is in `kerosene-scene`, and
  `Connection` in `kerosene-kv`; `kerosene-ui` and `kerosene-map` re-export
  them.
- CI is five jobs that must all pass: checks and tests on Linux, a build on
  Windows and macOS, the bundled crate with a new game played headless, the
  book, and `cargo deny`. The MSRV and semver jobs are release steps now
  (`src/docs/releasing.md`).
- A windowed game with no `+map` opens on the main menu rather than on the
  project's start map. `-nomenu` restores the old behaviour.
- `game.title` is published to the UI, and the pause menu shows it rather
  than "Kerosene".
- `cl_fov` takes 50 to 130.
- Turning `sv_cheats` off puts every cheat convar back to its default.
- **Breaking:** `kerosene::tools::Tab::Project` is `Tab::Home`, and the tabs'
  `ctrl` digits follow their new order. `ProjectAction` is replaced by
  `kerosene::tools::Action`.
- **Breaking:** every file extension is shorter -- a `k` and what the file
  is -- and the old names are no longer read. Rename existing files:

  | old | new | old | new |
  |---|---|---|---|
  | `.keromap` | `.kmap` | `.kerodef` | `.kdef` |
  | `.kerobsp` | `.kbsp` | `.keroaud` | `.kaud` |
  | `.keromdl` | `.kmdl` | `.kerosnd` | `.ksnd` |
  | `.keromat` | `.kmat` | `.kerosave` | `.ksav` |
  | `.kerotex` | `.ktex` | `.kerowalk` | `.kwalk` |
  | `.keroproj` | `.kproj` | `.keroprt` | `.kprt` |
  | `.keroui` | `.kui` | `.keroleak` | `.kleak` |
  | `.kerocss` | `.kcss` | `.kerobuild` | `.kbuild` |
  | `.keroscript` | `.kscr` | `.kconfig` | `.kcfg` |

  Compiled files (`.kbsp`, `.ktex`, `.kaud`, ...) are simply rebuilt by
  `kerosene-tools kiln`; hand-written ones and saves need renaming, and a
  `.kui` that includes a stylesheet or script by name needs the name inside
  it changed too. `.vault` is unchanged. Every extension is now in one table,
  `kerosene::vfs::ext`.
- **Breaking:** `kerosene::entity::schema::ClassSpec` has a `helpers` field,
  so a `ClassSpec` built with a struct literal needs `..Default::default()`.
- Chisel's inspector tabs are gone: tool settings moved to the options bar,
  materials to the asset dock, visgroups beside the outliner. `M` shows the
  asset dock rather than a window.
- The old "when this happens, do, then" wiring editor is replaced by the
  Outputs list and form.
- Entity names are written beside their icons in the flat views only when
  zoomed in far enough to read, or when selected.

### Fixed
- `cargo xtask bundle` no longer mangles a crate path after `..` (a struct
  update like `..kerosene_vfs::toolchain::MapStages::new(..)`), which broke
  the bundle.
- The release workflow stops with a clear message when a release for the
  tag already exists, rather than failing part-way through an upload.
- The link checker reads `[text](<path with spaces>)` links.
- Timbre's settings are `sound/timbre.kcfg`. They were `timbre.kerobuild`,
  which `kiln --clean` deleted as a build stamp and `.gitignore` kept out of
  version control.
- Chisel matched output targets to entity names case-sensitively when
  offering inputs; the engine does not, and neither does the editor now.
- `condump` wrote to any path it was given, and scripts can run console
  commands, so a map could overwrite a file of the player's. It takes a name
  and writes into the player's directory through the VFS.
- `math_counter` crashed on `min` above `max`, or a limit that is not a
  number. Such limits are swapped or ignored.
- A spawn's, a loaded save's or a level change's facing was lost on the
  frame it happened, overwritten by the view the host had read before it.
- A screen shake or view punch begun late in one map lasted into the next,
  for as long as the old map's clock had run.
- Entities' sound handles were saved with them, so a loaded save stopped
  the wrong sounds. The engine keeps them, and forgets them on a load.
- A door reopened by hand before its `wait` ran out was shut early by the
  return its first opening had queued.
- An entity killed mid-tick still took inputs and ran its think until the
  end of the tick.
- A save written by `logic_autosave` recorded the clock one tick ahead of
  the physics it held; it is made at the end of the tick now.
- A save listing a free slot twice was loaded, and handed that slot to two
  entities.
- A clamped convar took `inf` and `nan`. It keeps its value instead.
- An alias defined as `alias hi echo "one; two"` lost its quotes and ran as
  two commands. A single quoted body (`alias go "a; b"`) still runs as two.
- `rand_int` panicked on a range wider than `i64` holds.
- A layout's inline script or style with a non-ASCII character in it could
  crash the UI parser.
- One sound placed at a position that was not a number silenced every other
  sound until it stopped.
- A Steam stat store that failed was never tried again.
- A map with more than 42 `env_cubemap`s crashed the renderer. The first 42
  are used, and Radiance warns about the rest.
- A texture claiming more mip levels than its size allows was accepted and
  then refused by the GPU; it is refused on load.
- Kiln:
  - Editing a material or texture now rebuilds the maps; it used to leave
    them "up to date" with the old face sizes and acoustics.
  - A leak trace left by an earlier build made any later failure look like
    a leak and hid its error.
  - `--ignore-leaks` always ended in a failed build.
  - `--ship` could refuse an archive `pack` had just called up to date.
  - A pack cut short left a truncated archive that the next build called up
    to date. Archives are now written to a scratch file and renamed into
    place, and an archive counts as current only if it holds exactly what
    the tree would pack, so deleted files leave it too.
  - A map rebuild that stopped part way kept the last build's stamp and was
    skipped next time.
  - `--clean` missed compiled files with capitalised extensions, and
    followed symlinked directories out of the project.
- An archive whose header claimed more entries than its directory holds
  could make a tool try to allocate hundreds of gigabytes.
- `Vfs::list` found nothing in archives for a directory or extension typed
  with capitals.
- `vault pack --list` passed a list line whose only match was excluded,
  leaving a hole in the archive with no error.
- The Assets tab looked for meshes under `models/`; Kiln builds them from
  `art/` into `models/`, and the tab says so now.
- `toggle` and `incrementvar` changed cheat convars with `sv_cheats 0`.
- A disabled `func_brush` stopped being solid but was still drawn.
- A style binding that read something not yet published applied a broken
  value and warned (the base HUD's dash ring did this in any game without a
  dash). It is left alone until there is a value, and the dash panel is
  hidden when there is no dash.
- In the toolset, New map did nothing when the open map had unsaved changes,
  and opening a map from the palette or Assets threw them away. Both ask
  first, as switching projects already did.

## [1.0.0-a3] - 2026-09-26

### Added
- `cargo xtask publish`, from the repository root: refuses a version already
  on crates.io, warns about uncommitted or unpushed work, a forgotten version
  bump or a missing changelog section, then bundles, publishes and offers to
  tag the release. `--dry-run` does everything but the upload.
- Traces for games: `Engine::trace`, `trace_ray` and `trace_view` return a
  `TraceHit` that says which entity was hit -- a door, a prop -- as well as
  where and the surface's normal.
- `ClassDef::model(ModelRole)`: any class can have a model the engine draws,
  animates and collides with, not only `prop_static`, `prop_physics` and
  `prop_dynamic`. `ClassRegistry::model_role` answers for a class.
- `Game` hooks, all with defaults: `frame` (every frame, paused or not),
  `player_damaged` (how much a hit takes), `player_died` (take a death
  over), `player_spawned`, `can_save` (refuse a save), `map_unloading` and
  `shutdown`. `Engine::respawn_player`, `player_alive`,
  `player_max_health` and `set_player_max_health`.
- Camera control: `Engine::view_punch`, `screen_shake`, `set_fov_override`,
  `set_view_angles`, and `set_camera` with a `CameraOverride` for a cutscene
  or a death camera; `Engine::view_camera` is what gets drawn. The stock
  weapons kick, and push the props they hit.
- `Engine::spawn_entity(class, &[(key, value)])` and
  `EntityWorld::spawn_with`: an entity with keyvalues, read as a map's are,
  and spawned. `EntityWorld::apply_keyvalue`.
- `Engine::debug_line`, `debug_box` and `debug_point`, drawn for a number of
  seconds while `r_debugdraw` is on.
- A seeded random number generator, `kerosene::math::Rng`: `Engine::rng()`
  is seeded by the map and kept in saved games. Scripts get `rand()`,
  `rand_range(lo, hi)`, `rand_int(lo, hi)` and `pick(array)`.
- Navigation at run time: the engine loads each map's `.kerowalk`;
  `Engine::nav` and `Engine::find_path` answer with waypoints.
- Saves and `config.cfg` go to the player's own directory
  (`~/.local/share/<game>`, `%APPDATA%\<game>`,
  `~/Library/Application Support/<game>`); `--portable` keeps them in the
  content tree. Saves already in the content tree are still found.
  `EngineConfig::user_dir` and `with_user_dir`,
  `kerosene::vfs::user_data_dir`.
- Pausing holds every sound in the world where it is; the interface's play
  on.
- Doors and buttons make noises: `noise_move`, `noise_stop` and
  `noise_locked`, with `door/move` for a door by default. An entity sound on
  a brush entity comes from the middle of the brush.
- More keys can be bound: arrows, the numpad, punctuation, the editing keys,
  `mouse4`, `mouse5`, and the wheel as `mwheelup` and `mwheeldown` (the
  stock game puts `invprev` and `invnext` there).
- The bindings are `Engine::input`, so a game can read and change them;
  `InputSystem::keys_for` for a rebinding screen, and
  `InputSystem::action_held` for a game's own `+action`. `bind` works in a
  headless run.
- Materials: `$alphatest` cuts a surface out (`$alphatestreference`, 0.5 by
  default), `$translucent` blends it back to front after everything solid,
  and `$nocull` draws both sides. `Material::is_blended`,
  `is_alpha_tested` and `alpha_test_reference`.
- `mat_gamma` and `r_vsync`, applied at once, and both in the stock options
  menu as Brightness and Vertical sync.
- `kerosene-tools doctor` checks the machine: Rust, the Linux sound
  headers, the GPU, the project and the toolchain.
- `kerosene-tools clean` and `kiln --clean` delete what the content build
  wrote, and nothing else. `kerosene::vfs::COMPILED_EXTENSIONS` says what
  that is, and `kerosene::vfs::up_to_date` is the build's freshness check.
- `kerosene-tools new` runs `git init` (not with `--no-git`) and writes a CI
  workflow that tests and plays the game on three platforms,
  `.gitattributes`, `rust-version`, and a test of the game's class.
- An unknown `kerosene-tools` command is answered with the one it nearly
  was.
- "Check for problems" in Chisel lists every problem in the output panel.
- `kerosene_map::starter::room`, the room a new game starts with and the
  engine falls back to.

### Changed
- **Breaking:** the demo level has moved to its own repository,
  [kerosene-demo](https://github.com/t342guy/kerosene-demo), as a game crate
  on the published `kerosene`. The base content's map is now a plain room:
  `kerosene::engine::base::DEMO_MAP` is `FALLBACK_MAP`, `"kerosene_room"`.
  A game that opened `kero_start` by name should ship its own map.
- **Breaking:** `Engine::trace_view` returns `Option<TraceHit>` instead of
  a tuple: `hit.pos`, `hit.normal` and `hit.distance` for what were its
  three parts.
- **Breaking:** `ClassDef` is `#[non_exhaustive]`: build it with
  `ClassDef::new` and its methods, as every example does.
- **Breaking:** where saves and `config.cfg` are written; see Added. Nothing
  is lost -- old saves are still read -- but a game's player will find new
  saves in a new place.
- `point_worldpanel`'s default layout is `ui/panels/status.keroui`.
- Footstep sounds a game does not have are skipped quietly rather than
  warned about.
- A game called "Kerosene" (or "test", "core"...) gets a package name that
  does not collide: `kerosene-game`.
- The engine's console commands are registered in their own module; the
  seven smaller stable crates (`math`, `physics`, `script`, `vfs`, `game`,
  `console`, `platform`) are fully documented and warn on anything new that
  is not.

### Fixed
- `Angles::slerp` returns its endpoints exactly, so an interpolated door on
  a tick boundary is where it is on every platform (it was a hair off on
  macOS).
- The base vault's freshness test passes on a Windows checkout with CRLF
  line endings, and `.gitattributes` keeps text LF everywhere.
- Pathfinding linked only faces that shared a whole edge; a compiled floor
  meets itself at T-junctions, so real maps had no links at all. Faces that
  share part of an edge are linked through the middle of it.
- CI's new-game job read the log from stdout; the engine logs to stderr.
- The release workflow makes a draft release, since the repository's
  releases are immutable and cannot take assets once published.
- `cargo xtask bundle --out <dir>` refuses to empty a directory that is not
  a bundle; `cargo xtask help` exits 0; the bundle's README and changelog
  link to GitHub rather than to files that are not in the package.
- `scripts/install-desktop.sh` finds the 256px icon;
  `scripts/bump-version.sh` works with macOS's sed and moves the
  changelog's comparison links.
- Chisel refuses a flag it does not know rather than ignoring it.
- Broken links in the crates' own docs, and in the book.

## [1.0.0-a2] - 2026-09-26

### Added
- `kerosene-tools new <dir>` makes a game: a Cargo package depending on
  `kerosene`, a `Game` with a class of its own, the game's own toolset
  binary, a project file and a starter map. `cargo play`, `cargo tools` and
  `cargo ship` are set up as aliases. `--content-only` makes a project with
  no Rust.
- `kerosene-tools play`: build whatever content changed, then build and run
  the game. It is what `cargo play` runs.
- The engine's base content, compiled into every game: developer and tool
  textures, the stock props, sounds, HUD and menus, and the `kero_start`
  demo map. A game with no content of its own starts and runs; a game's own
  files override it.
- Kiln skips models, maps and the archive when they are newer than their
  sources, as it already did for textures and sounds. It also takes
  `-j/--jobs` and `-q/--quiet`, and `--force` now rebuilds every stage.
- `vault pack --list <file>` packs only what a list names.
- `pause` command, and `sv_pause_on_menu` (default on): the world stops
  while the pause menu, the console or the Steam overlay is open, or the
  window is in the background. `snd_mute_losefocus` (default on) silences
  a game in the background. Nothing is drawn while the window is minimised.
- The window's title and desktop app id are the game's, from
  `LaunchOptions`. The `version` command and the log name the game and its
  version beside Kerosene's.
- A native error box when the renderer cannot start, and when a windowed
  game crashes.
- `kerosene::VERSION`, `Engine::time`, `tick_count`, `quit`,
  `quit_requested`, `has_level`, `map_name` and `vfs`.
- `EngineConfig` setters: `with_content`, `with_map`, `with_command`,
  `with_audio`, `with_log`, `with_platform`, `with_base_content`.
- `Archive::from_static` and `Vfs::mount_static`, for archives compiled into
  a program.
- `CHANGELOG.md`, the Versioning page, and `scripts/bump-version.sh`.

### Changed
- **Breaking:** `LaunchOptions` is built with
  `LaunchOptions::new(name, version)`, and `.app_id()`, `.extra_help()`,
  `.args()`. It no longer implements `Default`, so a game always states its
  own version. Replace `LaunchOptions { name, version, ..Default::default() }`
  with `LaunchOptions::new(name, version)`.
- **Breaking:** `kerosene_tools::Options` likewise:
  `Options::new(name, version).schema(..).game(..)`.
- **Breaking:** `EngineConfig` is `#[non_exhaustive]`. Start from
  `EngineConfig::default()` and use the setters, or assign fields.
- **Breaking:** `Engine`'s `time`, `tick_count` and `should_quit` fields are
  now the methods above. `level`, `physics`, `animations`, `script`, `vfs`
  and `log` are no longer public fields. `vfs()` is the stable way to reach
  the content; the others are `#[doc(hidden)]` accessors, outside the SemVer
  promise.
- **Breaking:** the engine's inner crates moved to `kerosene::internals`:
  `asset`, `audio`, `bsp`, `config`, `kv`, `map`, `render`, `rigid` and
  `walk`. `kerosene::internals::bsp` where it was `kerosene::bsp`.
- **Breaking:** `#[non_exhaustive]` on `PlatformAction`, `StatKind`,
  `ScriptError`, `SpawnError`, `SchemaError`, `VfsError` and `ArchiveError`,
  so later releases can add to them.
- Kerosene is published as one crate, `kerosene`: `cargo xtask bundle` folds
  every workspace crate into it as a module, with the tools behind the
  `tools` feature and the licence texts included. `cargo install kerosene
  --features tools` installs the toolset. The workspace's packages are
  `publish = false`; the tool packages are named `kerosene-chisel`,
  `kerosene-kiln` and so on, their libraries keeping their short names.
- Every Kerosene crate names its siblings at exactly the same version.
- A launch with no content tree runs on the base content instead of warning,
  and a launch with no map opens the demo map.

### Fixed
- The console's own log lines are recognised by an explicit log target
  rather than by module path, so they are not echoed twice in the published
  crate.
- The licence identifier is now
  `GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0`, in `Cargo.toml`
  and every source file. `LicenseRef-` is not allowed after `WITH` in SPDX,
  so crates.io and licence auditors could not read the old spelling, and the
  Exception's permission to link Kerosene statically went unseen. The terms
  are unchanged.
- Opening the pause menu, the console or the Steam overlay did not pause the
  game: the world kept running underneath.

## [1.0.0-a1] - 2026-09-25

The first version numbered by the `kerosene` crate's API.

### Added
- Steamworks, behind the `steam` feature: achievements, stats,
  leaderboards, rich presence, cloud files, DLC and Workshop mounting. Map
  scripts, UI scripts and entities (`logic_achievement`, `logic_stat`,
  `logic_leaderboard`, `logic_richpresence`, `logic_platform`) reach it all.
  `kiln --ship --steam` installs Valve's redistributable beside the game.
- Saved games and level changes: `save`, `load`, F5/F9, `changelevel`,
  `trigger_changelevel`, `info_landmark`, `logic_autosave`, autosave on
  arrival, and saves mirrored to the store's cloud. `Game::save` and
  `Game::load` keep a game's own state.
- The game UI framework: layouts, stylesheets, a data store, UI scripts,
  world panels, and the stock HUD and pause menu.
- Skeletal animation: glTF import, GPU skinning, `prop_dynamic`.
- Mesh world geometry, instanced static props, dynamic lights with clustered
  shading and shadow maps, HDR, MSAA, GGX/metalness shading and cubemap
  probes.

[Unreleased]: https://github.com/t342guy/kerosene/compare/1.0.0-a4...HEAD
[1.0.0-a4]: https://github.com/t342guy/kerosene/compare/1.0.0-a3...1.0.0-a4
[1.0.0-a3]: https://github.com/t342guy/kerosene/compare/1.0.0-a2...1.0.0-a3
[1.0.0-a2]: https://github.com/t342guy/kerosene/compare/1.0.0-a1...1.0.0-a2
[1.0.0-a1]: https://github.com/t342guy/kerosene/releases/tag/1.0.0-a1
