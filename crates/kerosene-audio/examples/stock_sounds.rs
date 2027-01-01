// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Make the engine's stock footsteps and impacts, in `content/sound`.
//!
//! ```text
//! cargo run -p kerosene-audio --no-default-features --example stock_sounds
//! scripts/build-content.sh
//! ```
//!
//! They are worked out rather than recorded, so they are the engine's own and
//! there is no one to credit. A thing being struck is a few notes dying away
//! (what it is made of ringing), a hiss dying away faster (the surfaces
//! scraping), and a thump (the weight behind it). What sets metal from wood
//! from snow is how much of each there is and how long it lasts.
//!
//! The files are kept in the repository, so this only needs running to change
//! them.

use std::f32::consts::TAU;
use std::path::Path;

const RATE: u32 = 22_050;

/// One note of a struck thing.
struct Note {
    hz: f32,
    /// Seconds to fall to a third.
    lasts: f32,
    level: f32,
}

const fn note(hz: f32, lasts: f32, level: f32) -> Note {
    Note { hz, lasts, level }
}

/// What a surface sounds like when something meets it.
struct Surface {
    name: &'static str,
    notes: &'static [Note],
    hiss: Hiss,
    /// The weight behind it, as a note that drops in pitch.
    thump: Note,
}

struct Hiss {
    /// The band the noise is kept to, in hertz.
    from: f32,
    to: f32,
    lasts: f32,
    level: f32,
    /// How many separate grains a second it breaks up into, or 0 for a smooth
    /// one. Gravel, grass and snow are many small sounds and not one.
    grains: f32,
}

/// Surfaces with footsteps, four of each.
const STEPS: &[Surface] = &[
    Surface {
        name: "default",
        notes: &[note(410.0, 0.012, 0.25), note(960.0, 0.006, 0.15)],
        hiss: Hiss {
            from: 500.0,
            to: 4200.0,
            lasts: 0.018,
            level: 0.55,
            grains: 0.0,
        },
        thump: note(92.0, 0.035, 0.8),
    },
    Surface {
        name: "metal",
        notes: &[
            note(286.0, 0.07, 0.35),
            note(741.0, 0.09, 0.25),
            note(1384.0, 0.06, 0.16),
            note(2217.0, 0.04, 0.1),
        ],
        hiss: Hiss {
            from: 900.0,
            to: 6000.0,
            lasts: 0.012,
            level: 0.4,
            grains: 0.0,
        },
        thump: note(110.0, 0.03, 0.5),
    },
    Surface {
        name: "wood",
        notes: &[
            note(168.0, 0.035, 0.6),
            note(342.0, 0.025, 0.4),
            note(655.0, 0.014, 0.2),
        ],
        hiss: Hiss {
            from: 300.0,
            to: 2600.0,
            lasts: 0.014,
            level: 0.35,
            grains: 0.0,
        },
        thump: note(84.0, 0.045, 0.7),
    },
    Surface {
        name: "dirt",
        notes: &[],
        hiss: Hiss {
            from: 250.0,
            to: 2400.0,
            lasts: 0.045,
            level: 0.7,
            grains: 420.0,
        },
        thump: note(74.0, 0.04, 0.7),
    },
    Surface {
        name: "grass",
        notes: &[],
        hiss: Hiss {
            from: 1400.0,
            to: 7000.0,
            lasts: 0.065,
            level: 0.5,
            grains: 650.0,
        },
        thump: note(70.0, 0.035, 0.45),
    },
    Surface {
        name: "snow",
        notes: &[],
        hiss: Hiss {
            from: 700.0,
            to: 3800.0,
            lasts: 0.085,
            level: 0.65,
            grains: 240.0,
        },
        thump: note(66.0, 0.05, 0.4),
    },
    Surface {
        name: "carpet",
        notes: &[],
        hiss: Hiss {
            from: 120.0,
            to: 900.0,
            lasts: 0.03,
            level: 0.5,
            grains: 0.0,
        },
        thump: note(68.0, 0.045, 0.6),
    },
    Surface {
        name: "water",
        notes: &[note(520.0, 0.03, 0.2), note(830.0, 0.025, 0.14)],
        hiss: Hiss {
            from: 500.0,
            to: 5200.0,
            lasts: 0.11,
            level: 0.6,
            grains: 180.0,
        },
        thump: note(88.0, 0.06, 0.45),
    },
];

/// Surfaces with impacts, three of each.
const IMPACTS: &[Surface] = &[
    Surface {
        name: "default",
        notes: &[note(228.0, 0.03, 0.4), note(512.0, 0.016, 0.25)],
        hiss: Hiss {
            from: 300.0,
            to: 3600.0,
            lasts: 0.03,
            level: 0.6,
            grains: 0.0,
        },
        thump: note(78.0, 0.07, 1.0),
    },
    Surface {
        name: "metal",
        notes: &[
            note(197.0, 0.22, 0.4),
            note(463.0, 0.28, 0.35),
            note(871.0, 0.2, 0.25),
            note(1493.0, 0.13, 0.16),
            note(2371.0, 0.08, 0.1),
        ],
        hiss: Hiss {
            from: 900.0,
            to: 7000.0,
            lasts: 0.02,
            level: 0.5,
            grains: 0.0,
        },
        thump: note(86.0, 0.06, 0.7),
    },
    Surface {
        name: "wood",
        notes: &[
            note(124.0, 0.06, 0.7),
            note(263.0, 0.05, 0.5),
            note(489.0, 0.03, 0.3),
            note(905.0, 0.016, 0.16),
        ],
        hiss: Hiss {
            from: 300.0,
            to: 3000.0,
            lasts: 0.018,
            level: 0.45,
            grains: 0.0,
        },
        thump: note(70.0, 0.07, 0.8),
    },
    Surface {
        name: "glass",
        notes: &[
            note(1870.0, 0.1, 0.3),
            note(2940.0, 0.08, 0.25),
            note(4410.0, 0.05, 0.18),
            note(6230.0, 0.03, 0.1),
        ],
        hiss: Hiss {
            from: 2000.0,
            to: 9000.0,
            lasts: 0.01,
            level: 0.4,
            grains: 0.0,
        },
        thump: note(120.0, 0.025, 0.3),
    },
    Surface {
        name: "dirt",
        notes: &[],
        hiss: Hiss {
            from: 180.0,
            to: 1900.0,
            lasts: 0.06,
            level: 0.6,
            grains: 500.0,
        },
        thump: note(62.0, 0.08, 1.0),
    },
];

/// Noise that is the same every time it is made.
struct Noise(u32);

impl Noise {
    /// -1 to 1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// A number within `by` of 1.
    fn about_one(&mut self, by: f32) -> f32 {
        1.0 + self.next() * by
    }
}

/// Add one knock to `out`, `at` seconds in.
fn knock(out: &mut [f32], surface: &Surface, at: f32, level: f32, noise: &mut Noise) {
    let start = (at * RATE as f32) as usize;
    let notes: Vec<Note> = surface
        .notes
        .iter()
        .map(|n| Note {
            hz: n.hz * noise.about_one(0.06),
            lasts: n.lasts * noise.about_one(0.15),
            level: n.level * noise.about_one(0.3),
        })
        .collect();
    let (thump, hiss) = (&surface.thump, &surface.hiss);
    let thump_hz = thump.hz * noise.about_one(0.1);
    // One pole each way: soft enough edges for noise this short.
    let smooth = |hz: f32| 1.0 - (-TAU * hz / RATE as f32).exp();
    let (low, high) = (smooth(hiss.to), smooth(hiss.from));
    let (mut kept, mut rumble, mut grain) = (0.0, 0.0, 1.0);
    let mut phase = 0.0;

    for (i, sample) in out.iter_mut().skip(start).enumerate() {
        let t = i as f32 / RATE as f32;
        let dying = |lasts: f32| (-t / lasts).exp();
        let mut v = 0.0;
        for n in &notes {
            v += (TAU * n.hz * t).sin() * dying(n.lasts) * n.level;
        }
        // It lands at twice the pitch it ends on, which is what makes a low
        // note read as a blow.
        phase += TAU * thump_hz * (1.0 + dying(0.012)) / RATE as f32;
        v += phase.sin() * dying(thump.lasts) * thump.level;

        if hiss.grains > 0.0 {
            grain *= 1.0 - 900.0 / RATE as f32;
            if noise.next().abs() < hiss.grains / RATE as f32 {
                grain = 0.4 + 0.6 * noise.next().abs();
            }
        }
        kept += (noise.next() - kept) * low;
        rumble += (kept - rumble) * high;
        v += (kept - rumble) * grain * dying(hiss.lasts) * hiss.level * 2.5;

        // Half a millisecond to start, so it is a knock and not a click.
        *sample += v * level * (t / 0.0005).min(1.0);
    }
}

/// Bring it to `peak`, and cut it where it has died away.
fn finish(mut out: Vec<f32>, peak: f32) -> Vec<f32> {
    let loudest = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    for v in &mut out {
        *v *= peak / loudest;
    }
    let heard = out.iter().rposition(|v| v.abs() > 0.004).unwrap_or(0) + 1;
    out.truncate(heard);
    let fade = 128.min(out.len());
    let from = out.len() - fade;
    for (i, v) in out[from..].iter_mut().enumerate() {
        *v *= 1.0 - (i + 1) as f32 / fade as f32;
    }
    out
}

/// 16-bit mono.
fn wav(samples: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect();
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // channels
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes a second
    out.extend_from_slice(&2u16.to_le_bytes()); // bytes a frame
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

fn main() -> std::io::Result<()> {
    let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/sound");
    let mut noise = Noise(0x6b65_726f);
    let second = || vec![0.0; RATE as usize];

    for surface in STEPS {
        let dir = content.join("footstep").join(surface.name);
        std::fs::create_dir_all(&dir)?;
        for step in 1..=4 {
            // A foot lands twice, heel and then toe.
            let mut out = second();
            knock(&mut out, surface, 0.0, 1.0, &mut noise);
            let toe = 0.055 * noise.about_one(0.25);
            knock(&mut out, surface, toe, 0.45, &mut noise);
            let path = dir.join(format!("{step}.wav"));
            std::fs::write(path, wav(&finish(out, 0.6)))?;
        }
    }
    for surface in IMPACTS {
        let dir = content.join("impact").join(surface.name);
        std::fs::create_dir_all(&dir)?;
        for take in 1..=3 {
            let mut out = second();
            knock(&mut out, surface, 0.0, 1.0, &mut noise);
            let path = dir.join(format!("{take}.wav"));
            std::fs::write(path, wav(&finish(out, 0.9)))?;
        }
    }
    println!("wrote footsteps and impacts under {}", content.display());
    Ok(())
}
