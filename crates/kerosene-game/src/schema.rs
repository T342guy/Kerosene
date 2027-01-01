// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The game's entity schema, embedded in the crate.
//!
//! Chisel used to read this out of a `.kdef` file in the content tree --
//! the same relationship Hammer has with an FGD. That split had a failure
//! mode: an editor pointed at a tree with no definitions file showed a blank
//! property inspector for every freshly placed entity, and there was nothing
//! for the editor to fall back on.
//!
//! So the schema for this game now lives here, compiled into the crate that
//! defines the classes it describes. Chisel parses [`BUILTIN`] first and only
//! then merges any `.kdef` files it finds on disk, so a mod can still
//! override a class by dropping its own file beside the game's -- and a tree
//! with no such file loses nothing, because the built-in schema is always
//! there.
//!
//! The text is the `.kdef` format described in `docs/formats.md`, kept as
//! data rather than constructed in code so it stays readable and reviewable.

/// The schema Chisel shows: [`BUILTIN`], with every key the game's
/// components declare that the text does not already give.
///
/// The text says what only text can -- a class's help, its inputs and
/// outputs, and how a key is worded for that class; a key's type and
/// default come from the component, and `kerosene_entity::schema::check`
/// holds any the text repeats to what the component says.
pub fn schema() -> kerosene_entity::Schema {
    kerosene_entity::Schema::parse(BUILTIN)
        .expect("the built-in schema parses; a test sees to it")
        .with_component_keys(&crate::registry())
}

/// The shipped entity schema, in `.kdef` text form.
///
/// Parsed with `kerosene_entity::Schema::parse`. This is the canonical copy:
/// `content/kerosene.kdef` mirrors it and doubles as the content-root
/// marker, but Chisel no longer needs that file to describe a class.
pub const BUILTIN: &str = r#"
// Kerosene entity class definitions.
//
// This is what Chisel shows in its property inspector: for every class the
// game implements, which keys it reads, which inputs it answers to, and which
// outputs it fires. The engine ignores this file entirely -- it reads whatever
// keys a map carries. The schema exists so a designer does not have to know
// them by heart.
//
// It is checked against the game's class registry by a test in kerosene-game, so
// it cannot quietly drift out of date.

// ---------------------------------------------------------------- bases ----

base
{
    "name" "Entity"
    key {
        "name" "targetname" "label" "Name" "type" "target_source"
        "help" "What other entities call this one when wiring an output to it. In a prefab, each copy puts its own name and a dash in front; a name that starts with @ is left alone."
    }
    key {
        "name" "parent" "label" "Parent" "type" "target_destination"
        "help" "What this hangs from, and moves with. It stays as far from it as it is placed here."
    }
    input  { "name" "Kill" "help" "Remove this entity from the map, and whatever hangs from it." }
    input  { "name" "SetParent" "parameter" "<name>" "help" "Hang this from another entity, as far from it as it is now." }
    input  { "name" "ClearParent" "help" "Let go of it, where it is." }
    input  {
        "name" "AddOutput" "parameter" "<output> <target>,<input>,<param>,<delay>,<times>"
        "help" "Wire up a new output at runtime."
    }
    input  { "name" "FireUser1" "help" "Fire OnUser1. Means whatever you wire it to." }
    input  { "name" "FireUser2" "help" "Fire OnUser2." }
    input  { "name" "FireUser3" "help" "Fire OnUser3." }
    input  { "name" "FireUser4" "help" "Fire OnUser4." }
    output { "name" "OnUser1" "help" "Fired by the FireUser1 input." }
    output { "name" "OnUser2" "help" "Fired by the FireUser2 input." }
    output { "name" "OnUser3" "help" "Fired by the FireUser3 input." }
    output { "name" "OnUser4" "help" "Fired by the FireUser4 input." }
    output { "name" "OnDamaged" "help" "Something damaged it: a shot, a point_hurt. The parameter is how much." }
}

base
{
    "name" "Point"
    key { "name" "origin" "label" "Position" "type" "vec3" "default" "0 0 0" }
}

base
{
    "name" "Angles"
    key {
        "name" "angles" "label" "Angles (pitch yaw roll)" "type" "angles" "default" "0 0 0"
        "help" "Degrees. Pitch is positive downward, as it is everywhere in this engine."
    }
}

base
{
    "name" "Switchable"
    key {
        "name" "startdisabled" "label" "Start disabled" "type" "bool" "default" "0"
        "help" "Begin switched off, waiting for an Enable input."
    }
    input { "name" "Enable" }
    input { "name" "Disable" }
    input { "name" "Toggle" }
}

// Physical object properties shared by everything with a rigid body. These
// are the reason a crate is heavy and a sheet of ice is not: the game reads
// them rather than hardcoding what a prop feels like.
base
{
    "name" "PhysicsBody"
    key {
        "name" "mass" "label" "Mass (kg)" "type" "float"
        "help" "How heavy it is. Left blank, its mass is derived from the model's size at a wood-like density."
    }
    key {
        "name" "friction" "label" "Friction" "type" "float" "default" "0.8"
        "help" "How much it resists sliding. 0 is ice, 1 is rubber."
    }
    key {
        "name" "elasticity" "label" "Bounciness" "type" "float" "default" "0.1"
        "help" "How much it bounces. 0 drops dead, 1 rebounds almost fully."
    }
    key {
        "name" "pickable" "label" "Can be picked up" "type" "bool" "default" "1"
        "help" "Whether the pick-up tool can grab it. A prop glued down should set this to 0."
    }
}

// -------------------------------------------------------------- the world --

class
{
    "name" "worldspawn"
    "kind" "any"
    "base" "Entity"
    "help" "The world itself. One per map, holding settings that apply to all of it."
    key {
        "name" "skyname" "label" "Sky material" "type" "material" "default" "dev/sky_kero"
        "help" "The sky: the material drawn wherever a face has tools/skybox. It is tinted by the sun's colour, and how much light comes from it is light_environment's to say."
    }
    key { "name" "message" "label" "Level title" "type" "string" }
    key {
        "name" "fogenable" "label" "Fog" "type" "bool" "default" "0"
        "help" "Fade what is far away into a colour. The horizon of the sky fades with it."
    }
    key {
        "name" "fogcolor" "label" "Fog colour" "type" "color" "default" "150 165 180"
        "help" "What distant things fade to. Close to the sky's colour at the horizon reads as air; much darker reads as smoke."
    }
    key { "name" "fogstart" "label" "Fog starts at" "type" "float" "default" "256" "help" "Units from the eye. Nothing nearer is fogged." }
    key { "name" "fogend" "label" "Fog ends at" "type" "float" "default" "4096" "help" "Units from the eye. From here on it is as thick as it gets." }
    key {
        "name" "fogmaxdensity" "label" "Thickest fog" "type" "float" "default" "1"
        "help" "How much of a distant thing the fog hides: 1 is all of it, 0.5 is half."
    }
}

// ------------------------------------------------------------ placement ----

class
{
    "name" "info_player_start"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "Where the player appears. A map needs exactly one."
    helper { "type" "direction" }
}

class
{
    "name" "info_target"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "A named position with no behaviour, for other entities to point at."
    helper { "type" "direction" }
}

class
{
    "name" "prop_static"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "A model placed in the world that never moves. Drawn instanced -- a hundred copies of one model cost about what one does -- and solid to the player and to physics. Its shadow is baked with the light."
    key { "name" "model" "label" "Model" "type" "model" "default" "props/cube" }
    helper { "type" "model" }
}

class
{
    "name" "prop_dynamic"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "An animated model: a turret, a fan, a character at a console. Plays its default animation, switches on SetAnimation, and goes back to the default when a clip that does not loop ends. Solid, and does not move by itself."
    key { "name" "model" "label" "Model" "type" "model" "default" "props/cube" }
    key { "name" "defaultanim" "label" "Default animation" "type" "string" "default" ""
          "help" "The clip it plays from the start and returns to. Empty holds the model's rest pose." }
    input  { "name" "SetAnimation" "help" "Play the named clip, fading from the current one." }
    input  { "name" "SetDefaultAnimation" "help" "Change the clip it returns to." }
    input  { "name" "SetPlaybackRate" "help" "Play faster or slower: 1 is as authored, 0 freezes." }
    output { "name" "OnAnimationDone" "help" "Fired when a clip that does not loop reaches its end." }
    helper { "type" "model" }
}

class
{
    "name" "prop_physics"
    "base" "Entity" "base" "Point" "base" "Angles" "base" "PhysicsBody"
    "help" "A model with a rigid body: it falls, bounces off walls and settles. Spawned by a prop_dynamic_spawner, or dropped in with phys_spawn."
    key { "name" "model" "label" "Model" "type" "model" "default" "props/cube" }
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Start asleep" }
    }
    input  { "name" "Break" "help" "Remove this prop, as Source's Break does." }
    input  { "name" "Wake"  "help" "Nudge it so it reacts." }
    input  { "name" "Sleep" "help" "Stop it dead." }
    output { "name" "OnBreak" "help" "Fired when it breaks." }
    helper { "type" "model" }
}

class
{
    "name" "prop_dynamic_spawner"
    "base" "Entity" "base" "Point" "base" "Angles" "base" "PhysicsBody"
    "help" "Spawns physics props on demand. The engine's way to rain crates or drop a barrel when something fires it, with no scripting. Its object properties are copied onto every prop it spawns."
    key { "name" "model" "label" "Prop model" "type" "model" "default" "props/cube"
          "help" "The model each spawned prop uses." }
    key { "name" "spawncount" "label" "Props per trigger" "type" "float" "default" "1"
          "help" "How many it spawns each time it fires." }
    key { "name" "maxprops" "label" "Maximum total" "type" "float" "default" "-1"
          "help" "Total props it will ever spawn. -1 is unlimited." }
    key { "name" "spread" "label" "Spread" "type" "float" "default" "0"
          "help" "Random-looking scatter radius, in kerosene units." }
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Spawn on map start" }
    }
    input  { "name" "Trigger" "help" "Spawn a batch of props." }
    input  { "name" "Spawn" "help" "The same as Trigger." }
    output { "name" "OnSpawned" "help" "Fired after spawning a batch." }
    helper { "type" "model" }
    helper { "type" "sphere" "radius" "spread" "color" "160 210 140" }
}

// --------------------------------------------------------------- lights ----
//
// Lights are read by Radiance at compile time and do not exist at runtime,
// which is why a lit map needs no light entities in the engine at all.

class
{
    "name" "light"
    "base" "Entity" "base" "Point"
    "help" "An omnidirectional light. Compile-time only."
    key {
        "name" "_light" "label" "Colour and brightness" "type" "color" "default" "255 255 255 200"
        "help" "Red green blue, then brightness."
    }
    key { "name" "_constant_attn"  "label" "Constant falloff"  "type" "float" "default" "0" }
    key { "name" "_linear_attn"    "label" "Linear falloff"    "type" "float" "default" "0" }
    key { "name" "_quadratic_attn" "label" "Quadratic falloff" "type" "float" "default" "1"
          "help" "The physical default. Leave the three at 0 0 1 unless you want a light that carries further than it should." }
    helper { "type" "lightradius" }
}

class
{
    "name" "light_spot"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "A cone of light. Compile-time only."
    key { "name" "_light" "label" "Colour and brightness" "type" "color" "default" "255 255 255 200" }
    key { "name" "pitch" "label" "Pitch override" "type" "float" "default" "0"
          "help" "Overrides the pitch in Angles when non-zero, as Source does it." }
    key { "name" "_cone"       "label" "Outer cone angle" "type" "float" "default" "45" }
    key { "name" "_inner_cone" "label" "Inner cone angle" "type" "float" "default" "30" }
    key { "name" "_exponent"   "label" "Edge falloff"     "type" "float" "default" "1" }
    key { "name" "_constant_attn"  "type" "float" "default" "0" }
    key { "name" "_linear_attn"    "type" "float" "default" "0" }
    key { "name" "_quadratic_attn" "type" "float" "default" "1" }
    helper { "type" "lightcone" }
    helper { "type" "lightradius" }
}

class
{
    "name" "light_environment"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "The sun and the sky. One per map. Compile-time only."
    key { "name" "_light"   "label" "Sun colour"  "type" "color" "default" "255 255 255 200" }
    key { "name" "_ambient" "label" "Sky ambient" "type" "color" "default" "60 70 90 20"
          "help" "Fills shadows. Without it, anything the sun cannot reach is black." }
    key { "name" "pitch" "label" "Sun pitch" "type" "float" "default" "-45"
          "help" "Negative points downward. Overrides the pitch in Angles when non-zero." }
    helper { "type" "direction" "length" "128" }
}

class
{
    "name" "light_dynamic"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "A light drawn live rather than baked: it can be switched, moved and parented, and casts real-time shadows. Costs a slot in the renderer's budget of 32 and, with shadows, part of its 16 shadow layers -- use a baked light for anything that never changes. Reads the same keys as light and light_spot, so one swaps for the other."
    key {
        "name" "_light" "label" "Colour and brightness" "type" "color" "default" "255 255 255 200"
        "help" "Red green blue, then brightness, exactly as a baked light's."
    }
    key { "name" "distance" "label" "Maximum distance" "type" "float" "default" "0"
          "help" "Stops the light short of where its falloff would carry it. 0 lets the falloff decide." }
    key { "name" "_cone" "label" "Outer cone angle" "type" "float" "default" "0"
          "help" "Above 0 makes it a spot, aimed by Angles. 0 shines every way." }
    key { "name" "_inner_cone" "label" "Inner cone angle" "type" "float" "default" "0" }
    key { "name" "_exponent"   "label" "Edge falloff"     "type" "float" "default" "1" }
    key { "name" "pitch" "label" "Pitch override" "type" "float" "default" "0"
          "help" "Overrides the pitch in Angles when non-zero, as for light_spot." }
    key { "name" "_constant_attn"  "type" "float" "default" "0" }
    key { "name" "_linear_attn"    "type" "float" "default" "0" }
    key { "name" "_quadratic_attn" "type" "float" "default" "1" }
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Start off" }
        choice { "value" "2" "label" "No shadows" }
    }
    input  { "name" "TurnOn"  "help" "Switch it on." }
    input  { "name" "TurnOff" "help" "Switch it off." }
    input  { "name" "Toggle"  "help" "Switch it the other way." }
    output { "name" "OnTurnedOn"  "help" "Fired when it comes on." }
    output { "name" "OnTurnedOff" "help" "Fired when it goes off." }
    helper { "type" "lightcone" }
    helper { "type" "lightradius" }
}

// ----------------------------------------------------------- reflections ---
//
// Read by Radiance at compile time, like the lights.

class
{
    "name" "env_cubemap"
    "base" "Entity" "base" "Point"
    "help" "A reflection probe. Radiance records what the lit world looks like from here, and every smooth or metal surface near it reflects that. Put one in the middle of each room, at head height; a room without one reflects an even glow instead. Compile-time only."
}

// ------------------------------------------------------------ acoustics ----
//
// Read by Resonance at compile time. The probe measures every room from its
// shape and materials; this is for the room that has to sound a particular
// way regardless.

class
{
    "name" "env_acoustic_override"
    "base" "Entity" "base" "Point"
    "help" "Sets how the room this sits in sounds, in place of what Resonance measured. Compile-time only. Any figure left blank keeps the measured one."
    key { "name" "radius" "label" "Radius" "type" "float" "default" "0"
          "help" "Also applies to every room within this many units. 0 is only the room this is in." }
    key { "name" "rt60" "label" "Decay (seconds)" "type" "string" "default" ""
          "help" "How long sound takes to fade by 60 dB: four numbers for 125, 500, 2000 and 8000 Hz, or one for all. A bathroom is about 1; a cathedral about 6." }
    key { "name" "wet" "label" "Reverb level" "type" "float" "default" "-1"
          "help" "0 to 1: how loud the room is next to the sound itself. Negative keeps the measured level." }
    key { "name" "predelay" "label" "Pre-delay (seconds)" "type" "float" "default" "-1"
          "help" "Time before the first echo, up to 0.1. Longer sounds bigger. Negative keeps the measured value." }
    key { "name" "openness" "label" "Openness" "type" "float" "default" "-1"
          "help" "0 to 1: how much of the sky the room sees. Over 0.35 counts as outdoors. Negative keeps the measured value." }
    helper { "type" "sphere" "radius" "radius" "color" "120 230 220" }
}

// ------------------------------------------------------------- brushwork ---

class
{
    "name" "detail"
    "kind" "brush"
    "base" "Entity"
    "help" "Brushes that are part of the world, kept apart in the editor. They compile to exactly what world brushes do."
}

class
{
    "name" "brush"
    "kind" "brush"
    "base" "Entity" "base" "Switchable"
    "help" "A brush that can be switched on and off. Off means neither drawn nor solid."
}

class
{
    "name" "rotating"
    "kind" "brush"
    "base" "Entity"
    "help" "A brush that spins in place -- a fan, a turntable, a rotating door. It turns about the centre of its own geometry, so no origin brush is needed."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Start turning" }
        choice { "value" "2" "label" "Turn about the forward axis" }
        choice { "value" "4" "label" "Turn about the left axis" }
    }
    key { "name" "maxspeed" "label" "Speed" "type" "float" "default" "100"
          "help" "Degrees per second. Negative turns the other way." }
    input { "name" "Start" }
    input { "name" "Stop" }
    input { "name" "Toggle" }
    input { "name" "Reverse" "help" "Turn the other way, at the same speed." }
    input { "name" "SetSpeed" "parameter" "degrees per second" }
}

class
{
    "name" "ladder"
    "kind" "brush"
    "base" "Entity"
    "help" "A volume the player climbs. Not solid -- you walk into it and then go up. Look up and hold forward, or hold jump. Texture the brush with anything; the class is what makes it a ladder."
}

class
{
    "name" "door"
    "kind" "brush"
    "base" "Entity"
    "help" "A brush that slides open and shut. It moves by its own size along the movement axis, so resizing a door keeps it working."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Starts open" }
    }
    key { "name" "movedir" "label" "Movement direction" "type" "vec3" "default" "0 0 1"
          "help" "Which way it opens. Normalised; 0 0 1 is straight up." }
    key { "name" "speed" "label" "Speed" "type" "float" "default" "100" "help" "Units per second." }
    key { "name" "lip"   "label" "Lip"   "type" "float" "default" "8"
          "help" "How much of the door stays showing when it is open." }
    key { "name" "locked" "label" "Locked" "type" "bool" "default" "0"
          "help" "A locked door fires OnLockedUse instead of opening." }
    key { "name" "wait" "label" "Wait before closing" "type" "float" "default" "4"
          "help" "Seconds it stays open before closing itself. -1 to stay open until told otherwise." }
    key { "name" "noise_move" "label" "Sound: moving" "type" "string" "default" "door/move"
          "help" "Played as it starts to move. Empty for silence." }
    key { "name" "noise_stop" "label" "Sound: stopped" "type" "string" "default" ""
          "help" "Played when it reaches either end." }
    key { "name" "noise_locked" "label" "Sound: locked" "type" "string" "default" ""
          "help" "Played when something tries it while it is locked." }
    input { "name" "Open" }
    input { "name" "Close" }
    input { "name" "Toggle" }
    input { "name" "Use" "help" "What the player's use key sends. Toggles, like Toggle." }
    input { "name" "Lock" }
    input { "name" "Unlock" }
    input { "name" "SetSpeed" "parameter" "units per second" }
    output { "name" "OnOpen"        "help" "Starts opening." }
    output { "name" "OnClose"       "help" "Starts closing." }
    output { "name" "OnFullyOpen"   "help" "Finished opening." }
    output { "name" "OnFullyClosed" "help" "Finished closing." }
    output { "name" "OnLockedUse"   "help" "Something tried to open it while locked." }
}

class
{
    "name" "button"
    "kind" "brush"
    "base" "Entity"
    "help" "A brush the player presses. The same mover as a door -- it travels by its own size along the movement axis -- but it announces being pressed rather than being open, and pops back out after its wait."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Starts pressed in" }
    }
    key { "name" "movedir" "label" "Movement direction" "type" "vec3" "default" "0 0 -1"
          "help" "Which way it travels when pressed. Into the wall it sits in." }
    key { "name" "speed" "label" "Speed" "type" "float" "default" "40" "help" "Units per second." }
    key { "name" "lip"   "label" "Lip"   "type" "float" "default" "4"
          "help" "How much of the button still stands proud when fully pressed." }
    key { "name" "locked" "label" "Locked" "type" "bool" "default" "0"
          "help" "A locked button fires OnUseLocked instead of pressing." }
    key { "name" "wait" "label" "Wait before returning" "type" "float" "default" "1"
          "help" "Seconds it stays in before popping back out. -1 to stay in until told otherwise." }
    key { "name" "noise_move" "label" "Sound: pressed" "type" "string" "default" ""
          "help" "Played as it moves in, and out again." }
    key { "name" "noise_stop" "label" "Sound: stopped" "type" "string" "default" ""
          "help" "Played when it reaches either end." }
    key { "name" "noise_locked" "label" "Sound: locked" "type" "string" "default" ""
          "help" "Played when something presses it while it is locked." }
    input { "name" "Press" "help" "Press it, as though the player had." }
    input { "name" "Use" "help" "What the player's use key sends." }
    input { "name" "Unpress" "help" "Send it back out early." }
    input { "name" "Lock" }
    input { "name" "Unlock" }
    output { "name" "OnPressed"    "help" "Pressed. Fires as it starts moving, not when it arrives -- wire the door here." }
    output { "name" "OnIn"         "help" "Finished travelling in." }
    output { "name" "OnOut"        "help" "Finished travelling back out." }
    output { "name" "OnUseLocked"  "help" "Someone pressed it while locked." }
}

// -------------------------------------------------------------- triggers ---

base
{
    "name" "Trigger"
    "kind" "brush"
    output { "name" "OnStartTouch" "help" "Something entered the volume." }
    output { "name" "OnEndTouch"   "help" "The last thing left it." }
    output { "name" "OnTrigger"    "help" "Fired alongside OnStartTouch." }
}

class
{
    "name" "trigger_multiple"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Fires every time something enters it."
}

class
{
    "name" "trigger_once"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Fires the first time something enters it, then removes itself."
}

class
{
    "name" "trigger_hurt"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Damages whatever is standing in it."
}

class
{
    "name" "trigger_push"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Shoves whatever enters it. An impulse on the way in, not a force while inside, so a launch pad throws you and a player can still walk back out of one."
}

class
{
    "name" "trigger_teleport"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Moves whatever enters it to the entity it targets. The view is left alone -- you arrive facing the way you were going."
    helper { "type" "line" "key" "target" }
}

class
{
    "name" "trigger_changelevel"
    "kind" "brush"
    "base" "Entity" "base" "Switchable" "base" "Trigger"
    "help" "Moves the player to another map when they walk in, keeping their health and whatever the game carries -- an inventory, say. With a landmark, they arrive where they stood relative to it, so a corridor that crosses the seam is walked straight through."
    input { "name" "ChangeLevel" "help" "Go now, whether or not the player is inside." }
    helper { "type" "line" "key" "landmark" }
}

class
{
    "name" "info_landmark"
    "base" "Entity" "base" "Point"
    "help" "A point two maps share, for a level change to line them up by. Give it the same name and the same place, relative to the geometry either side of the seam, in both."
}

// ----------------------------------------------------------------- logic ---

class
{
    "name" "logic_autosave"
    "base" "Entity" "base" "Point"
    "help" "A checkpoint: saves the game when told to. Wire a trigger_once to its Save input."
    input { "name" "Save" "help" "Save the game now." }
}

class
{
    "name" "logic_relay"
    "base" "Entity" "base" "Point" "base" "Switchable"
    "help" "Passes a signal on. The joint that lets one output drive many things, and the place to put a delay."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Remove itself after firing once" }
    }
    input  { "name" "Trigger" "help" "Fire OnTrigger, passing the activator along." }
    output { "name" "OnTrigger" }
}

class
{
    "name" "logic_branch"
    "base" "Entity" "base" "Point"
    "help" "Remembers a yes or no, and fires one of two outputs depending on which it is. The way a map says \"otherwise\": everything else here fires a list, this one chooses."
    input  { "name" "SetValue" "parameter" "0 or 1"
             "help" "Remember this, without testing it yet." }
    input  { "name" "SetValueTest" "parameter" "0 or 1"
             "help" "Remember this and immediately fire the matching output." }
    input  { "name" "Toggle" "help" "Flip it, without testing." }
    input  { "name" "ToggleTest" "help" "Flip it and fire the matching output." }
    input  { "name" "Test" "help" "Fire OnTrue or OnFalse for what it currently holds." }
    output { "name" "OnTrue"  "help" "Fired by a test while it holds true." }
    output { "name" "OnFalse" "help" "Fired by a test while it holds false." }
}

class
{
    "name" "logic_auto"
    "base" "Entity" "base" "Point"
    "help" "Fires once when the map starts, then removes itself. How a level does anything before the player touches something."
    output { "name" "OnMapSpawn" }
}

class
{
    "name" "instance"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "Another scene placed in this one: a prefab. To set a key of something in it, add the key as name.key: door.speed sets the speed of what the prefab calls door. Something in the prefab reaches out by firing FireUser1 at !parent, which fires OnUser1 here."
    key { "name" "scene" "label" "Scene" "type" "string"
          "help" "The scene to place, by its path under maps, without the extension: prefabs/gate." }
    key { "name" "mode" "label" "How" "type" "choices" "default" "baked"
          "help" "Baked costs nothing to draw and is lit with the level. Streamed is the same, loaded only when the player could come across it. Live is put there while the game runs, and can be moved, cleared and spawned again."
          choice { "value" "baked" "label" "Baked into this scene" }
          choice { "value" "streamed" "label" "Baked, and streamed" }
          choice { "value" "live" "label" "Live" } }
    key { "name" "startdisabled" "label" "Wait for Spawn" "type" "bool" "default" "0"
          "help" "Live only: nothing is there until the Spawn input." }
    input  { "name" "Spawn" "help" "Live only: put it there, if it is not." }
    input  { "name" "Clear" "help" "Live only: take it away again." }
    output { "name" "OnSpawned" "help" "Live only: it is there." }
}

class
{
    "name" "logic_timer"
    "base" "Entity" "base" "Point" "base" "Switchable"
    "help" "Fires on a repeating interval."
    output { "name" "OnTimer" }
}

class
{
    "name" "math_counter"
    "base" "Entity" "base" "Point"
    "help" "Counts, clamps, and fires when it reaches a limit. The usual way to build 'do this after three of those'."
    input  { "name" "Add"      "parameter" "amount (default 1)" }
    input  { "name" "Subtract" "parameter" "amount (default 1)" }
    input  { "name" "SetValue" "parameter" "new value" }
    input  { "name" "GetValue" "help" "Fire OutValue with the current value." }
    output { "name" "OutValue" "help" "The value, whenever it changes." }
    output { "name" "OnHitMax" "help" "Reached the maximum. Fires on the transition only." }
    output { "name" "OnHitMin" "help" "Reached the minimum." }
}

class
{
    "name" "ambient_generic"
    "base" "Entity" "base" "Point"
    "help" "A sound placed in the world. A hum in a generator room, a drip in a cave. Positioned by default, so it gets quieter and pans as you move around it."
    key { "name" "sound" "label" "Sound" "type" "string"
          "help" "The name of a sound, as a .ksnd script defines it -- or a path under sound/ if nothing does. Source spells this `message`, which is still read." }
    key { "name" "volume" "label" "Volume" "type" "float" "default" "1"
          "help" "0 to 1. Source spells this `health`, which is still read." }
    key { "name" "pitch" "label" "Pitch" "type" "float" "default" "1"
          "help" "Playback rate. 2 is an octave up and half the length." }
    key { "name" "radius" "label" "Audible radius" "type" "float" "default" "0"
          "help" "How far it carries, in kerosene units. 0 uses whatever the sound script says." }
    key { "name" "looping" "label" "Loops" "type" "bool" "default" "1" }
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Starts silent" }
        choice { "value" "2" "label" "Heard everywhere (not positioned)" }
    }
    input  { "name" "PlaySound" }
    input  { "name" "StopSound" }
    input  { "name" "Toggle" }
    input  { "name" "Volume" "parameter" "0 to 1" }
    output { "name" "OnPlay" }
    helper { "type" "sphere" "radius" "radius" "color" "120 230 220" }
}

class
{
    "name" "point_sound"
    "base" "Entity" "base" "Point"
    "help" "Plays a sound once, when something fires it. The counterpart to ambient_generic: that one is the bed a room sits in, this one is the noise an event makes. It keeps no state and never loops, so there is nothing to configure wrong."
    key { "name" "sound" "label" "Sound" "type" "string"
          "help" "The name of a sound, as a .ksnd script defines it -- or a path under sound/ if nothing does." }
    key { "name" "volume" "label" "Volume" "type" "float" "default" "1" "help" "0 to 1." }
    key { "name" "pitch" "label" "Pitch" "type" "float" "default" "1"
          "help" "Playback rate. 2 is an octave up and half the length." }
    key { "name" "radius" "label" "Audible radius" "type" "float" "default" "0"
          "help" "How far it carries, in kerosene units. 0 uses whatever the sound script says." }
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "2" "label" "Heard everywhere (not positioned)" }
    }
    input  { "name" "Play" "help" "Play it, once." }
    input  { "name" "PlaySound" "help" "The same, spelt as ambient_generic spells it." }
    input  { "name" "Volume" "parameter" "0 to 1" }
    output { "name" "OnPlay" }
    helper { "type" "sphere" "radius" "radius" "color" "120 230 220" }
}

class
{
    "name" "logic_script"
    "base" "Entity" "base" "Point"
    "help" "Runs a script. The seam between entity wiring, which is a graph, and the things that are not graphs -- arithmetic, conditions, anything that has to remember more than a counter."
    key { "name" "scriptfile" "label" "Script file" "type" "string"
          "help" "Loaded from scripts/<name>.kscr when the map starts. A function in it can then be called by name." }
    key { "name" "function" "label" "Default function" "type" "string"
          "help" "What CallScriptFunction runs when the input carries no parameter of its own." }
    key { "name" "code" "label" "Inline code" "type" "string"
          "help" "What RunScriptCode runs when the input carries no parameter. For one-liners not worth a file." }
    input  { "name" "RunScriptCode" "parameter" "script source" }
    input  { "name" "CallScriptFunction" "parameter" "function name" }
    input  { "name" "RunScriptFile" "parameter" "file name" }
    output { "name" "OnScriptRun" "help" "Fired whenever this entity runs something." }
}

class
{
    "name" "point_message"
    "base" "Entity" "base" "Point"
    "help" "Prints to the console. Useful while building a level and wiring it up."
    input  { "name" "Show" }
    input  { "name" "Display" "help" "The same as Show." }
    output { "name" "OnShowMessage" }
}
// ------------------------------------------------------------------- ui ----

class
{
    "name" "logic_ui"
    "base" "Entity" "base" "Point"
    "help" "Wiring into the game UI. Send its HUD an event, publish a value a layout binds to, or show and hide a layer."
    input  { "name" "Emit" "parameter" "<event> [data]"
             "help" "An event every UI document hears: on:<event> handlers and on_event() run." }
    input  { "name" "SetValue" "parameter" "<key> <value>"
             "help" "Publish a value, e.g. objective.text Find the key. Layouts bound to it update." }
    input  { "name" "ShowLayer" "parameter" "<layer> <file>" "help" "e.g. overlay ui/overlays/intro.kui" }
    input  { "name" "HideLayer" "parameter" "<layer>" }
}

class
{
    "name" "point_worldpanel"
    "base" "Entity" "base" "Point"
    "help" "A UI layout shown on a surface in the level: a screen, a keypad, a sign. It faces along its angles; place it just in front of a wall."
    key { "name" "angles" "label" "Facing (pitch yaw roll)" "type" "angles" "default" "0 0 0" }
    key { "name" "layout" "label" "Layout" "type" "string" "default" "ui/panels/status.kui"
          "help" "The .kui file to show." }
    key { "name" "width" "label" "Width (units)" "type" "float" "default" "32" }
    key { "name" "height" "label" "Height (units)" "type" "float" "default" "32" }
    key { "name" "resolution" "label" "Pixels tall" "type" "integer" "default" "512"
          "help" "The texture's height; its width follows the panel's shape." }
    key { "name" "brightness" "label" "Brightness" "type" "float" "default" "1"
          "help" "How brightly the screen glows. 1 is a surface lit to full." }
    key { "name" "interactive" "label" "Interactive" "type" "boolean" "default" "0"
          "help" "Whether the player can point at it and press use to click." }
    key { "name" "startdisabled" "label" "Start hidden" "type" "boolean" "default" "0" }
    input  { "name" "Enable" "help" "Show the panel." }
    input  { "name" "Disable" "help" "Hide the panel." }
    input  { "name" "Emit" "parameter" "<event> [data]" "help" "An event for the panel's layout." }
    output { "name" "OnPanelEvent" "help" "Fired for every event the panel's script emits, with the event's name as the parameter. An event whose name starts with On also fires the output of that name, with its data." }
    helper { "type" "rect" "width" "width" "height" "height" }
}

class
{
    "name" "infodecal"
    "base" "Entity" "base" "Point"
    "help" "A decal -- a sign, a stain, a crack -- projected onto the surface nearest to it when the map starts."
    key { "name" "texture" "label" "Material" "type" "material" "default" "decals/crack" }
    key { "name" "size" "label" "Size (units)" "type" "float" "default" "32" }
    helper { "type" "rect" "width" "size" "height" "size" }
}

class
{
    "name" "logic_achievement"
    "base" "Entity" "base" "Point"
    "help" "Awards one achievement: on Steam in a Steam build, kept for the session otherwise. The id must be listed in the project's \"achievements\" block."
    key { "name" "achievement" "label" "Achievement id" "type" "string" "default" ""
          "help" "The API name, as set up in Steamworks and the .kproj, e.g. ACH_FIRST_DOOR." }
    key { "name" "progressmax" "label" "Progress out of" "type" "integer" "default" "0"
          "help" "What SetProgress counts toward. Reaching it unlocks." }
    input  { "name" "Unlock" "help" "Award the achievement. Does nothing if it already is." }
    input  { "name" "Clear" "help" "Take it back. For testing." }
    input  { "name" "SetProgress" "parameter" "<current> [max]" "help" "Show progress toward it, as a store toast." }
    output { "name" "OnUnlocked" "help" "Fired when the achievement is awarded, by this entity or anything else." }
}

class
{
    "name" "logic_stat"
    "base" "Entity" "base" "Point"
    "help" "Sets or adds to a stat. Fires when it changes and when it reaches a threshold; can award an achievement there. The stat must be listed in the project's \"stats\" block."
    key { "name" "stat" "label" "Stat name" "type" "string" "default" "" }
    key { "name" "threshold" "label" "Threshold" "type" "float" "default" "0"
          "help" "OnThreshold fires when the stat reaches this. 0 for none." }
    key { "name" "achievement" "label" "Achievement at threshold" "type" "string" "default" ""
          "help" "Awarded when the threshold is reached, with progress shown on the way." }
    input  { "name" "Set" "parameter" "<value>" }
    input  { "name" "Add" "parameter" "[amount]" "help" "Add to the stat; 1 with no parameter." }
    input  { "name" "Increment" "help" "Add 1." }
    input  { "name" "Store" "help" "Send changed stats to the store now rather than with the next batch." }
    output { "name" "OnChanged" "help" "The stat changed. The parameter is its new value." }
    output { "name" "OnThreshold" "help" "The stat reached the threshold." }
}

class
{
    "name" "logic_leaderboard"
    "base" "Entity" "base" "Point"
    "help" "Posts scores to a leaderboard, created on first use. The result arrives a moment later."
    key { "name" "leaderboard" "label" "Leaderboard" "type" "string" "default" "" }
    key { "name" "sort" "label" "Better is" "type" "choices" "default" "desc"
          choice { "value" "desc" "label" "Higher (points)" }
          choice { "value" "asc" "label" "Lower (times)" } }
    input  { "name" "Submit" "parameter" "<score>" "help" "Post a score. The player's best is kept." }
    output { "name" "OnSubmitted" "help" "The score was posted. The parameter is the score." }
    output { "name" "OnRankImproved" "help" "It beat the player's best. The parameter is the new global rank." }
    output { "name" "OnFailed" "help" "The store could not be reached." }
}

class
{
    "name" "logic_richpresence"
    "base" "Entity" "base" "Point"
    "help" "What the player's friends see them doing. On Steam, the status key shows in the friends list's game info."
    key { "name" "status" "label" "Status at start" "type" "string" "default" ""
          "help" "Set when the map starts. Empty for none." }
    input  { "name" "SetStatus" "parameter" "<text>" }
    input  { "name" "SetKey" "parameter" "<key> <value>" "help" "Any rich presence key, e.g. steam_display #Status_Atrium." }
    input  { "name" "Clear" "help" "Clear every key." }
}

// ------------------------------------------------------------ gameplay ----

class
{
    "name" "breakable"
    "kind" "brush"
    "base" "Entity"
    "help" "A brush with health: glass, a crate, a boarded window. Shoot it, or fire Break, and it is gone."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Break on trigger only" }
    }
    input  { "name" "Break" "help" "Break it now." }
    input  { "name" "SetHealth" "parameter" "<health>" "help" "0 or less breaks it." }
    input  { "name" "AddHealth" "parameter" "<amount>" }
    input  { "name" "RemoveHealth" "parameter" "<amount>" }
    output { "name" "OnBreak" "help" "It broke. The activator is what broke it." }
    output { "name" "OnHealthChanged" "help" "The parameter is its health now." }
}

class
{
    "name" "wall_toggle"
    "kind" "brush"
    "base" "Entity"
    "help" "A wall that is there or is not: seen and solid, or neither."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Start invisible" }
    }
    input { "name" "Toggle" }
    input { "name" "Show" }
    input { "name" "Hide" }
}

class
{
    "name" "point_hurt"
    "base" "Entity" "base" "Point"
    "help" "Hurts the player near it: once when told, or every so often while on. Less the further away they are."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Start on" }
    }
    input  { "name" "Hurt" "help" "Hurt once, now." }
    input  { "name" "TurnOn" }
    input  { "name" "TurnOff" }
    input  { "name" "Toggle" }
    output { "name" "OnHurtPlayer" "help" "Fired each time it hurts." }
    helper { "type" "sphere" "radius" "damageradius" "color" "255 90 60" }
}

class
{
    "name" "point_teleport"
    "base" "Entity" "base" "Point" "base" "Angles"
    "help" "Moves the player here, facing the way it faces, when told to."
    input  { "name" "Teleport" }
    output { "name" "OnTeleport" }
}

class
{
    "name" "item_healthkit"
    "base" "Entity" "base" "Point"
    "help" "Heals the player who walks into it, and goes. A player at full health leaves it where it is."
    output { "name" "OnPlayerHealed" "help" "The parameter is how much." }
    output { "name" "OnHealthFull" "help" "Walked into at full health." }
}

class
{
    "name" "item_generic"
    "base" "Entity" "base" "Point"
    "help" "Anything else a player picks up -- a key, a note, ammunition for a game's own weapons: fires OnPlayerTouch when walked into, and goes."
    key {
        "name" "spawnflags" "label" "Flags" "type" "flags" "default" "0"
        choice { "value" "1" "label" "Stay after pickup" }
    }
    output { "name" "OnPlayerTouch" }
}

class
{
    "name" "player_speedmod"
    "base" "Entity" "base" "Point"
    "help" "Makes the player faster or slower: a limp, a sprint zone, mud."
    input  { "name" "ModifySpeed" "parameter" "<multiplier>" "help" "1 is normal speed, 0.5 half." }
    output { "name" "OnModified" "help" "The parameter is the multiplier." }
}

class
{
    "name" "game_end"
    "base" "Entity" "base" "Point"
    "help" "Ends the game: back to the main menu."
    input { "name" "EndGame" }
}

class
{
    "name" "logic_platform"
    "base" "Entity" "base" "Point"
    "help" "The store itself: whether it is there, its overlay, and DLC."
    key { "name" "dlc" "label" "DLC app id" "type" "integer" "default" "0"
          "help" "What CheckDlc asks about when given no parameter." }
    input  { "name" "Refresh" "help" "Fire OnAvailable or OnUnavailable again." }
    input  { "name" "OpenOverlay" "parameter" "[dialog]" "help" "friends, achievements, stats, community, players, settings." }
    input  { "name" "OpenUrl" "parameter" "<url>" "help" "Open a web page in the overlay." }
    input  { "name" "OpenStore" "parameter" "[app id]" "help" "This game's store page, or another app's." }
    input  { "name" "CheckDlc" "parameter" "[app id]" "help" "Ask whether a DLC is installed." }
    output { "name" "OnAvailable" "help" "At map start: a store is connected." }
    output { "name" "OnUnavailable" "help" "At map start: no store; achievements and stats are kept locally." }
    output { "name" "OnOverlayOpened" }
    output { "name" "OnOverlayClosed" }
    output { "name" "OnDlcOwned" "help" "The parameter is the app id." }
    output { "name" "OnDlcNotOwned" "help" "The parameter is the app id." }
}
"#;
