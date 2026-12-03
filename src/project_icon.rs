//! A project's icon, found in its folder: the app's icon or the favicon.

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};

use image::{ImageBuffer, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};

/// Longest side of the icon handed out, in pixels: it is shown smaller.
const ICON_SIZE: u32 = 64;

/// Bounds on the search: how deep it goes and how many folders it opens.
const MAX_DEPTH: usize = 6;
const MAX_FOLDERS: usize = 3000;

/// More than this is not an icon.
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;

/// Folders that hold nothing of the project's own.
const SKIPPED: [&str; 11] = [
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    "vendor",
    "venv",
    "coverage",
    "Pods",
    "Carthage",
    "DerivedData",
];

/// Where a site or an app keeps its icon. Elsewhere, `icon.png` may be
/// anything.
const ICON_FOLDERS: [&str; 22] = [
    "app",
    "apps",
    "assets",
    "brand",
    "branding",
    "client",
    "frontend",
    "icon",
    "icons",
    "images",
    "img",
    "landing",
    "logos",
    "public",
    "resources",
    "site",
    "src",
    "src-tauri",
    "static",
    "web",
    "website",
    "www",
];

/// The project's icon, at most `ICON_SIZE` on each side. Reads the disk: not
/// for the main thread.
pub fn load(project: &Path) -> Option<RgbaImage> {
    candidates(project).iter().find_map(|path| decode(path))
}

/// The files that may be the project's icon, the best first.
fn candidates(project: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = VecDeque::from([(project.to_path_buf(), 0)]);
    let mut opened = 0;
    while let Some((folder, depth)) = folders.pop_front() {
        opened += 1;
        if opened > MAX_FOLDERS {
            break;
        }
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            // Links are not followed: they may loop, or lead anywhere.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let skipped = name.starts_with('.')
                    || name.ends_with("Tests")
                    || SKIPPED.contains(&name.as_ref());
                if !skipped && depth < MAX_DEPTH {
                    folders.push_back((path, depth + 1));
                }
            } else if kind.is_file()
                && let Some(rank) = path.strip_prefix(project).ok().and_then(rank)
            {
                let size = entry.metadata().map_or(0, |metadata| metadata.len());
                if size <= MAX_FILE_SIZE {
                    found.push((rank, depth, Reverse(size), path));
                }
            }
        }
    }
    found.sort();
    found.into_iter().map(|(.., path)| path).collect()
}

/// How good an icon a file of the project may be, 0 being the best; `None`
/// when it is no icon.
fn rank(file: &Path) -> Option<u8> {
    let stem = file.file_stem()?.to_str()?.to_lowercase();
    let extension = file.extension()?.to_str()?.to_lowercase();
    let folders: Vec<&str> = file
        .parent()?
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let picture = matches!(extension.as_str(), "png" | "webp" | "jpg" | "jpeg");
    let last = folders.last().copied().unwrap_or_default();

    // Xcode's: every file of the set is the icon, in some size or variant.
    if last.ends_with(".appiconset") {
        let variant = stem.contains("dark") || stem.contains("tinted");
        return (picture && !variant).then_some(if last == "AppIcon.appiconset" { 1 } else { 2 });
    }
    // Android's, in a folder per density.
    if last.starts_with("mipmap-") && stem == "ic_launcher" {
        return picture.then_some(3);
    }
    if !folders.iter().all(|folder| ICON_FOLDERS.contains(folder)) {
        return None;
    }
    // `icon1`, `icon-512`, `favicon-32x32`: the size is not the name.
    let name = stem.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, 'x' | '-' | '_'));
    match (name, extension.as_str()) {
        ("favicon", "svg") => Some(0),
        ("icon" | "app-icon" | "appicon", "svg") => Some(1),
        ("icon" | "app-icon" | "appicon" | "icon-source", _) if picture => Some(2),
        ("apple-touch-icon" | "apple-icon", _) if picture => Some(3),
        ("favicon", _) if picture => Some(4),
        ("favicon" | "icon", "ico") => Some(5),
        _ => None,
    }
}

/// Reads an icon and brings it to size. `None` when it cannot be read, or
/// shows nothing.
fn decode(path: &Path) -> Option<RgbaImage> {
    let bytes = std::fs::read(path).ok()?;
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    let icon = if is_svg {
        draw_svg(&bytes)?
    } else {
        shrink(image::load_from_memory(&bytes).ok()?.into_rgba8())
    };
    icon.pixels().any(|pixel| pixel[3] > 16).then_some(icon)
}

fn draw_svg(bytes: &[u8]) -> Option<RgbaImage> {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = ICON_SIZE as f32 / width.max(height);
    let side = |length: f32| (length * scale).round().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(side(width), side(height))?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let pixels = pixmap.pixels().iter().flat_map(|pixel| {
        let color = pixel.demultiply();
        [color.red(), color.green(), color.blue(), color.alpha()]
    });
    ImageBuffer::from_raw(pixmap.width(), pixmap.height(), pixels.collect())
}

/// Brings a picture down to `ICON_SIZE`; a smaller one stays as it is.
fn shrink(mut picture: RgbaImage) -> RgbaImage {
    let (width, height) = picture.dimensions();
    let longest = width.max(height);
    if longest <= ICON_SIZE {
        return picture;
    }
    // Weighted by their opacity, so that the color hidden in transparent
    // pixels does not spill over the edges.
    for pixel in picture.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = (u16::from(pixel[channel]) * alpha / 255) as u8;
        }
    }
    let side = |length: u32| (length * ICON_SIZE / longest).max(1);
    let mut icon = imageops::resize(
        &picture,
        side(width),
        side(height),
        imageops::FilterType::Triangle,
    );
    for pixel in icon.pixels_mut() {
        let alpha = u16::from(pixel[3]).max(1);
        for channel in 0..3 {
            pixel[channel] = (u16::from(pixel[channel]) * 255 / alpha).min(255) as u8;
        }
    }
    icon
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);

    fn project(name: &str) -> PathBuf {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("icon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(project: &Path, file: &str, bytes: &[u8]) {
        let path = project.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn png(width: u32, height: u32, color: Rgba<u8>) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(width, height, color)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn icons_are_told_from_other_pictures() {
        let rank = |file: &str| rank(Path::new(file));
        for file in [
            "favicon.ico",
            "public/favicon.svg",
            "public/favicon-96x96.png",
            "public/apple-touch-icon.png",
            "app/icon0.svg",
            "src/app/icon1.png",
            "apps/web/public/favicon.ico",
            "src-tauri/icons/icon.png",
            "assets/images/icon.png",
            "Some App/Assets.xcassets/AppIcon.appiconset/Icon-1024.png",
            "android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.webp",
        ] {
            assert!(rank(file).is_some(), "{file}");
        }
        for file in [
            "public/logo.svg",
            "public/iconography.png",
            "public/icon-cart.svg",
            "sites/client-a/public/favicon.ico",
            "captures/icon.png",
            "public/favicon.txt",
            "icon",
            "App/Assets.xcassets/AppIcon.appiconset/Contents.json",
            "App/Assets.xcassets/AppIcon.appiconset/AppIcon-Dark.png",
            "App/Assets.xcassets/Cart.imageset/icon.png",
        ] {
            assert_eq!(rank(file), None, "{file}");
        }
        assert!(rank("public/favicon.svg") < rank("public/favicon.ico"));
        assert!(rank("app/icon1.png") < rank("app/favicon.ico"));
    }

    #[test]
    fn the_best_readable_icon_is_taken_and_brought_to_size() {
        let project = project("best");
        assert_eq!(load(&project), None);
        assert_eq!(load(&project.join("missing")), None);

        write(&project, "node_modules/x/favicon.svg", b"<svg/>");
        write(&project, "public/favicon.svg", b"not an svg");
        write(&project, "public/icon.png", &png(8, 8, Rgba([0, 0, 0, 0])));
        assert_eq!(load(&project), None);
        // Neither the broken one nor the empty one, better as they are.
        write(&project, "public/apple-touch-icon.png", &png(180, 90, RED));
        let icon = load(&project).unwrap();
        assert_eq!(icon.dimensions(), (64, 32));
        assert!(icon.pixels().all(|pixel| *pixel == RED));

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#00ff00"/></svg>"##;
        write(&project, "public/favicon.svg", svg.as_bytes());
        let icon = load(&project).unwrap();
        assert_eq!(icon.dimensions(), (64, 64));
        assert_eq!(*icon.get_pixel(32, 32), Rgba([0, 255, 0, 255]));
        std::fs::remove_dir_all(&project).unwrap();
    }

    #[test]
    fn shrinking_keeps_the_color_of_the_edges() {
        // Half red, half transparent black.
        let picture = RgbaImage::from_fn(
            256,
            256,
            |x, _| {
                if x < 130 { RED } else { Rgba([0, 0, 0, 0]) }
            },
        );
        let icon = shrink(picture);
        for pixel in icon.pixels().filter(|pixel| pixel[3] > 40) {
            assert!(pixel[0] > 240, "{pixel:?}");
        }
        let small = RgbaImage::from_pixel(16, 16, RED);
        assert_eq!(shrink(small.clone()), small);
    }
}
