//! Ruche's sign of a Claude, in the Dock and in the tabs: a sphere of pixels,
//! like LEDs lit from the top left. Those of a Claude at work light up and
//! fade back, each on a beat of its own. The `>_` of the other tabs is in
//! pixels as big.

/// So many pixels a side, with that much room between them, against their
/// own side, those of the corners left out for a disc.
const PIXELS: usize = 5;
const PIXEL_GAP: f64 = 0.25;

/// Where the light comes from, toward the viewer: the top left. And how dark
/// the far side of the sphere gets, a little, for its colors to stay neon,
/// and how far its shine goes to white.
const LIGHT: [f32; 3] = [-0.45, 0.55, 0.7];
const SHADE_FLOOR: f32 = 0.88;
pub(super) const SHINE: f32 = 0.9;

/// How lit a pixel of a Claude at work is at least: a little, its dark
/// already bright.
const LIGHT_FLOOR: f32 = 0.12;

/// A pixel of a sphere: its column and row, from the top left, and how the
/// sphere's light falls on it, from `SHADE_FLOOR` on its far side to 1
/// facing the light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pixel {
    column: usize,
    row: usize,
    shade: f32,
    /// How far toward white its shine takes it, from 0 to 1.
    shine: f32,
}

impl Pixel {
    /// Where it goes in a sphere of side `side`, from the sphere's top left:
    /// its left, its top and its side.
    pub(super) fn square(self, side: f64) -> (f64, f64, f64) {
        square(self.column, self.row, side)
    }
}

/// Where the pixel at `column` and `row` goes in a grid of pixels as big as
/// those of a sphere of side `side`, from the grid's top left: its left, its
/// top and its side.
pub(super) fn square(column: usize, row: usize, side: f64) -> (f64, f64, f64) {
    let count = PIXELS as f64;
    let pixel = side / (count + (count - 1.0) * PIXEL_GAP);
    let step = pixel * (1.0 + PIXEL_GAP);
    (column as f64 * step, row as f64 * step, pixel)
}

/// The pixels of a sphere, row by row from the top: a disc, shaded as a
/// sphere lit from the top left.
pub(super) fn pixels() -> Vec<Pixel> {
    let middle = (PIXELS as f32 - 1.0) / 2.0;
    let [x, y, z] = LIGHT;
    let length = (x * x + y * y + z * z).sqrt();
    (0..PIXELS * PIXELS)
        .filter_map(|index| {
            let (column, row) = (index % PIXELS, index / PIXELS);
            // From the middle, -1 to 1 on each axis, up being up.
            let u = (column as f32 - middle) / middle;
            let v = (middle - row as f32) / middle;
            let reach = u * u + v * v;
            if reach > 1.3 {
                return None;
            }
            let depth = (1.0 - reach.min(1.0)).sqrt();
            let facing = ((u * x + v * y + depth * z) / length).max(0.0);
            Some(Pixel {
                column,
                row,
                shade: SHADE_FLOOR + (1.0 - SHADE_FLOOR) * facing,
                shine: SHINE * facing.powi(8),
            })
        })
        .collect()
}

/// `color` as the sphere's light falls on a pixel.
pub(super) fn lit(color: u32, pixel: Pixel) -> u32 {
    let [_, red, green, blue] = color.to_be_bytes();
    let channel = |value: u8| {
        let shaded = f32::from(value) * pixel.shade;
        (shaded + (255.0 - shaded) * pixel.shine).round().min(255.0) as u32
    };
    channel(red) << 16 | channel(green) << 8 | channel(blue)
}

/// Two numbers from 0 to 1 that stay with a pixel of a sphere.
fn seeds(sphere: usize, pixel: usize) -> (f32, f32) {
    let mut hash =
        (sphere as u32).wrapping_mul(0x9e37_79b1) ^ (pixel as u32).wrapping_mul(0x85eb_ca77);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2c1b_3c6d);
    hash ^= hash >> 12;
    let unit = |bits: u32| (bits & 0xffff) as f32 / 65535.0;
    (unit(hash), unit(hash >> 16))
}

/// How lit a pixel of a Claude at work is, `time` seconds in: it lights up
/// and fades back on a beat of its own, between one and two seconds long,
/// never below `LIGHT_FLOOR`. Its `sphere` and `pixel` pick the beat.
pub(super) fn pixel_light(sphere: usize, pixel: usize, time: f64) -> f32 {
    let (beat, phase) = seeds(sphere, pixel);
    // In turns of its beat, whole ones left out: for days of `time`, too
    // many for an `f32`.
    let turn = (time / f64::from(1.0 + beat) + f64::from(phase)).fract() as f32;
    let wave = (std::f32::consts::TAU * turn).sin().max(0.0);
    LIGHT_FLOOR + (1.0 - LIGHT_FLOOR) * wave * wave
}

/// The color of a pixel of a Claude at work, lit `light` from 0 to 1, from
/// `dark` to `bright`: its dark as the sphere's light falls on it, its light
/// its own, as an LED's, which no shade dims: shaded, a near white turns
/// gray.
pub(super) fn working_pixel(dark: u32, bright: u32, light: f32, pixel: Pixel) -> u32 {
    mix(lit(dark, pixel), bright, light)
}

/// The color `amount` of the way from `from` to `to`, 0 to 1.
pub(super) fn mix(from: u32, to: u32, amount: f32) -> u32 {
    let [from, to] = [from, to].map(u32::to_be_bytes);
    let channel = |index: usize| {
        let (from, to) = (f32::from(from[index]), f32::from(to[index]));
        (from + (to - from) * amount).round() as u32
    };
    channel(1) << 16 | channel(2) << 8 | channel(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sphere_is_a_disc_of_pixels_lit_from_the_top_left() {
        let disc = pixels();
        // Its corners left out, all of it inside the sphere.
        assert_eq!(disc.len(), PIXELS * PIXELS - 4);
        assert!(disc.iter().all(|pixel| {
            let (left, top, side) = pixel.square(11.0);
            left >= 0.0 && top >= 0.0 && left + side <= 11.0 + 1e-9 && top + side <= 11.0 + 1e-9
        }));
        // Brighter toward the light, darker away from it.
        let at = |column, row| {
            disc.iter()
                .find(|pixel| pixel.column == column && pixel.row == row)
                .copied()
                .unwrap()
        };
        assert!(at(1, 1).shade > at(3, 3).shade);
        assert!(
            disc.iter()
                .all(|pixel| (SHADE_FLOOR..=1.0).contains(&pixel.shade))
        );
        // The shine takes the brightest toward white, and darkens nothing.
        let brightest = *disc
            .iter()
            .max_by(|a, b| a.shade.total_cmp(&b.shade))
            .unwrap();
        let unshone = Pixel {
            shine: 0.0,
            ..brightest
        };
        assert!(lit(0xffd400, brightest) >= lit(0xffd400, unshone));
        let full = Pixel {
            shade: 1.0,
            ..unshone
        };
        assert_eq!(lit(0xffffff, full), 0xffffff);
    }

    #[test]
    fn the_pixels_of_a_claude_at_work_light_up_each_on_its_own_beat() {
        let lights: Vec<f32> = (0..40)
            .map(|step| pixel_light(0, 4, f64::from(step) * 0.05))
            .collect();
        assert!(
            lights
                .iter()
                .all(|light| (LIGHT_FLOOR..=1.0).contains(light))
        );
        assert!(lights.iter().any(|light| *light > 0.9));
        assert!(lights.iter().any(|light| *light < LIGHT_FLOOR + 0.05));
        // Not all together.
        let at = |pixel| pixel_light(0, pixel, 0.7);
        assert!((0..PIXELS * PIXELS).any(|pixel| (at(pixel) - at(0)).abs() > 0.2));
        // Its dark shaded as the sphere, its light its own, even on the far
        // side.
        let facing = Pixel {
            column: 2,
            row: 2,
            shade: 1.0,
            shine: 0.0,
        };
        let far = Pixel {
            shade: SHADE_FLOOR,
            ..facing
        };
        let (dark, bright) = (0xff5000, 0xfff3c0);
        assert_eq!(working_pixel(dark, bright, 0.0, facing), dark);
        assert_eq!(working_pixel(dark, bright, 0.0, far), lit(dark, far));
        assert_eq!(working_pixel(dark, bright, 1.0, facing), bright);
        assert_eq!(working_pixel(dark, bright, 1.0, far), bright);
    }
}
