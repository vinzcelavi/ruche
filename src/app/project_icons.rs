//! The projects' icons in the sidebar, in place of the folder. Each is looked
//! for once, in the background, when its project shows up.

use std::path::Path;
use std::sync::Arc;

use gpui::{AnyElement, Context, ObjectFit, RenderImage, Rgba, div, img, prelude::*, px, svg};
use image::{Frame, RgbaImage};

use super::assets;
use super::workspace::Workspace;
use crate::groups::Project;
use crate::project_icon;

/// Side of a project's icon, and of the folder shown without one.
pub(super) const PROJECT_ICON_SIZE: f32 = 18.0;
const FOLDER_SIZE: f32 = 16.0;

/// Many icons are full squares: the corners are rounded a little.
const CORNER_RADIUS: f32 = 4.0;

/// What the plate behind an icon that needs one leaves around it.
const PLATE_PADDING: f32 = 2.0;

/// Shades an icon's pixels are sorted in.
const SHADES: usize = 32;

/// A pixel shows when it is that far from the background, from 0 to 1, and an
/// icon when that share of its pixels does.
const VISIBLE_CONTRAST: f32 = 0.2;
const VISIBLE_SHARE: f32 = 0.08;

fn brightness(red: f32, green: f32, blue: f32) -> f32 {
    0.299 * red + 0.587 * green + 0.114 * blue
}

pub(super) struct ProjectIcon {
    image: Arc<RenderImage>,
    /// How many of its solid pixels are in each shade, from black to white.
    shades: [u32; SHADES],
}

impl ProjectIcon {
    fn new(mut picture: RgbaImage) -> ProjectIcon {
        let mut shades = [0; SHADES];
        for pixel in picture.pixels_mut() {
            let [red, green, blue] = [0, 1, 2].map(|channel| f32::from(pixel[channel]) / 255.0);
            if pixel[3] >= 128 {
                let shade = brightness(red, green, blue) * SHADES as f32;
                shades[(shade as usize).min(SHADES - 1)] += 1;
            }
            // GPUI wants the blue first.
            pixel.0.swap(0, 2);
        }
        ProjectIcon {
            image: Arc::new(RenderImage::new(vec![Frame::new(picture)])),
            shades,
        }
    }

    /// Whether the icon can be seen on `background`. A black logo without a
    /// background of its own cannot, on a dark sidebar.
    fn shows_on(&self, background: Rgba) -> bool {
        let behind = brightness(background.r, background.g, background.b);
        let total: u32 = self.shades.iter().sum();
        let visible: u32 = self
            .shades
            .iter()
            .enumerate()
            .filter(|(shade, _)| {
                let shade = (*shade as f32 + 0.5) / SHADES as f32;
                (shade - behind).abs() >= VISIBLE_CONTRAST
            })
            .map(|(_, count)| count)
            .sum();
        visible as f32 >= total as f32 * VISIBLE_SHARE
    }
}

impl Workspace {
    /// Looks for the icons of the projects that just appeared, and forgets
    /// those of the projects that are gone.
    pub(super) fn load_project_icons(&mut self, cx: &mut Context<Self>) {
        let Some(groups) = &self.groups else {
            return;
        };
        self.project_icons
            .retain(|path, _| groups.project(path).is_some());
        for project in &groups.projects {
            let path = project.path.clone();
            if self.project_icons.contains_key(&path) {
                continue;
            }
            self.project_icons.insert(path.clone(), None);
            let folder = path.clone();
            let found = cx
                .background_executor()
                .spawn(async move { project_icon::load(Path::new(&folder)).map(ProjectIcon::new) });
            cx.spawn(async move |workspace, cx| {
                let icon = found.await;
                let _ = workspace.update(cx, |workspace, cx| {
                    if let Some(known) = workspace.project_icons.get_mut(&path) {
                        *known = icon;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// The icon found in the project's folder, else a folder, open or not.
    pub(super) fn render_project_icon(&self, project: &Project) -> AnyElement {
        let theme = &self.theme;
        let slot = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(PROJECT_ICON_SIZE));
        let Some(Some(icon)) = self.project_icons.get(&project.path) else {
            let folder = if project.collapsed {
                assets::FOLDER
            } else {
                assets::FOLDER_OPEN
            };
            let folder = svg()
                .flex_none()
                .path(folder)
                .size(px(FOLDER_SIZE))
                .text_color(theme.icon_muted);
            return slot.child(folder).into_any_element();
        };
        let picture = img(icon.image.clone()).object_fit(ObjectFit::Contain);
        if icon.shows_on(self.surfaces().sidebar) {
            return slot
                .child(
                    picture
                        .size(px(PROJECT_ICON_SIZE))
                        .rounded(px(CORNER_RADIUS)),
                )
                .into_any_element();
        }
        slot.rounded(px(CORNER_RADIUS))
            .bg(theme.text)
            .child(picture.size(px(PROJECT_ICON_SIZE - 2.0 * PLATE_PADDING)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use image::Rgba as Pixel;

    use super::*;
    use crate::app::workspace::test_support::*;

    #[test]
    fn an_icon_that_melts_into_the_sidebar_is_told() {
        let black = Pixel([0, 0, 0, 255]);
        let white = Pixel([255, 255, 255, 255]);
        let clear = Pixel([255, 255, 255, 0]);
        // A logo over nothing: what is transparent does not count.
        let logo = |color: Pixel<u8>| {
            ProjectIcon::new(RgbaImage::from_fn(64, 64, |x, _| {
                if x < 32 { color } else { clear }
            }))
        };
        let (dark, light) = (gpui::rgb(0x15181e), gpui::rgb(0xe4e6ea));
        assert!(!logo(black).shows_on(dark));
        assert!(logo(black).shows_on(light));
        assert!(logo(white).shows_on(dark));
        assert!(!logo(white).shows_on(light));
        // A white mark on black shows everywhere.
        let badge = ProjectIcon::new(RgbaImage::from_fn(64, 64, |x, _| {
            if x < 10 { white } else { black }
        }));
        assert!(badge.shows_on(dark) && badge.shows_on(light));
    }

    #[gpui::test]
    fn a_projects_icon_comes_and_goes_with_it(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("project-icon");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let with_icon = config.state_dir.join("site");
        let without = config.state_dir.join("notes");
        std::fs::create_dir_all(with_icon.join("public")).unwrap();
        std::fs::create_dir_all(&without).unwrap();
        RgbaImage::from_pixel(32, 32, Pixel([255, 0, 0, 255]))
            .save(with_icon.join("public/favicon.png"))
            .unwrap();
        let [with_icon, without] = [with_icon, without].map(|path| path.display().to_string());

        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.add_project(with_icon.clone()), cx);
            workspace.edit_groups(|groups| groups.add_project(without.clone()), cx);
        });
        wait_until(&workspace, cx, |workspace, _| {
            matches!(workspace.project_icons.get(&with_icon), Some(Some(_)))
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| {
            assert!(matches!(workspace.project_icons.get(&without), Some(None)));
            workspace.edit_groups(|groups| groups.remove_project(&with_icon), cx);
            assert!(!workspace.project_icons.contains_key(&with_icon));
        });

        // The app relaunched looks for them again.
        let (again, cx) = open_workspace(&config, cx);
        wait_until(&again, cx, |workspace, _| {
            workspace.project_icons.contains_key(&without)
        });
        daemon.shutdown();
    }
}
