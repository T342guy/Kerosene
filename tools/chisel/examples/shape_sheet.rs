// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Every shape the shape tool draws, built and rendered, in one picture.
//!
//! ```text
//! cargo run -p kerosene-chisel --example shape_sheet -- shapes.png
//! ```
//!
//! Geometry has a way of being valid and still wrong -- an arch whose
//! segments meet at the wrong radius passes every assertion about closed
//! edges and still looks like a broken fan. A test can tell you a mesh has no
//! holes in it. Only a picture can tell you it is an arch.
use chisel::raster::{Settings, Shading, render_with};
use kerosene_map::shapes::{self, Options, Shape};
use kerosene_math::{Aabb, Vec3};

fn main() -> anyhow::Result<()> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "shapes.png".into());

    let mut document = chisel::Document::new();
    document.map.world.meshes.clear();

    // A floor to stand them on, so the shapes read as objects in a room
    // rather than as diagrams floating in the dark.
    document.create_block(
        Vec3::new(-128.0, -128.0, -16.0),
        Vec3::new(3500.0, 1000.0, 0.0),
    );

    // Two rows: drawn from the top, and drawn from the front. Which pane a
    // shape is drawn in decides which way it stands, and that rule is far
    // easier to check in a picture than in an assertion about a bounding box.
    let mut x = 0.0;
    for shape in Shape::ALL {
        for (row, axis) in [(0.0, 2usize), (620.0, 1usize)] {
            let min = Vec3::new(x, row, 0.0);
            // A ring is drawn flat: filling a tall box makes a wall of it.
            let mut size = Vec3::splat(256.0);
            let mut options = Options::default();
            if shape == Shape::Torus {
                size[axis] = 64.0;
                options.wall = 64.0;
            }
            let bounds = Aabb::new(min, min + size);
            let mesh = shapes::build(shape, bounds, axis, &options, "dev/grid")
                .expect("the box is big enough for any of them");
            if row == 0.0 {
                println!("{:12} {} faces", shape.label(), mesh.faces.len());
            }
            document.create_mesh(mesh, shape.label());
        }
        x += 340.0;
    }
    document.selection.clear();

    // Framed on the row rather than aimed by hand: the shapes are laid out
    // in a line of known length, so the camera can be put where the whole
    // line fits and pointed at the middle of it.
    let middle = Vec3::new((x - 340.0 + 256.0) * 0.5, 440.0, 60.0);
    let back = x * 0.5;
    let eye = Vec3::new(middle.x, middle.y - back, middle.z + back * 0.5);
    let angles = kerosene_math::Angles::from_direction(middle - eye);

    let mut settings = Settings {
        shading: Shading::Flat,
        resolve: None,
        ghost: None,
    };
    let image = render_with(
        &document,
        eye,
        angles.vectors(),
        75.0,
        1400,
        600,
        &mut settings,
    );

    let mut buffer = image::RgbaImage::new(image.width as u32, image.height as u32);
    for (i, p) in image.pixels.iter().enumerate() {
        buffer.put_pixel(
            (i % image.width) as u32,
            (i / image.width) as u32,
            image::Rgba(*p),
        );
    }
    buffer.save(&out)?;
    println!("wrote {out}");
    Ok(())
}
