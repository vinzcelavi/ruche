//! What git says of each tab's folder, shown under its title: the branch, and
//! who made its last commit, unless Claude. The branch
//! is read again every two seconds, as a checkout or a `cd` in a tab changes
//! it without a word to Ruche; the author every minute, as it takes running
//! git.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, RenderImage};
use image::Frame;

use super::workspace::Workspace;
use crate::git_author;
use crate::git_branch;
use crate::protocol::SessionId;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const AUTHOR_INTERVAL: Duration = Duration::from_secs(60);

/// How long a picture not found waits before it is looked for again: the
/// author's first commits may not be on GitHub yet.
const PICTURE_RETRY: Duration = Duration::from_secs(10 * 60);

/// What git says of a tab's folder, when it is in a repository.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabGit {
    pub branch: String,
    pub author: Option<Author>,
}

/// Who made the last commit, the user included, unless Claude.
#[derive(Debug, Clone)]
pub(super) struct Author {
    pub name: String,
    pub initials: String,
    /// Their picture on GitHub, when there is one.
    pub picture: Option<Arc<RenderImage>>,
}

impl PartialEq for Author {
    fn eq(&self, other: &Author) -> bool {
        let same_picture = match (&self.picture, &other.picture) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (one, other) => one.is_none() && other.is_none(),
        };
        self.name == other.name && same_picture
    }
}

/// What the reading keeps from one round to the next.
#[derive(Default)]
struct Known {
    /// By folder: when its author was read, on which branch, and who it was.
    authors: HashMap<String, (Instant, String, Option<Author>)>,
    /// By address: the picture, or none found and when it was looked for.
    pictures: HashMap<String, (Instant, Option<Arc<RenderImage>>)>,
}

/// What git says of each folder, by tab; tabs outside a repository are left
/// out.
fn read(
    folders: Vec<(SessionId, String)>,
    known: &mut Known,
    pictures: &Path,
) -> HashMap<SessionId, TabGit> {
    folders
        .into_iter()
        .filter_map(|(id, cwd)| {
            let branch = git_branch::current(Path::new(&cwd))?;
            let author = match known.authors.get(&cwd) {
                Some((at, read_on, author))
                    if *read_on == branch && at.elapsed() < AUTHOR_INTERVAL =>
                {
                    author.clone()
                }
                _ => {
                    let author = author(Path::new(&cwd), known, pictures);
                    let entry = (Instant::now(), branch.clone(), author.clone());
                    known.authors.insert(cwd, entry);
                    author
                }
            };
            Some((id, TabGit { branch, author }))
        })
        .collect()
}

fn author(folder: &Path, known: &mut Known, pictures: &Path) -> Option<Author> {
    let author = git_author::last_author(folder)?;
    let picture = match known.pictures.get(&author.email) {
        Some((at, picture)) if picture.is_some() || at.elapsed() < PICTURE_RETRY => picture.clone(),
        _ => {
            let picture = picture(folder, &author, pictures);
            let entry = (Instant::now(), picture.clone());
            known.pictures.insert(author.email.clone(), entry);
            picture
        }
    };
    Some(Author {
        initials: git_author::initials(&author.name),
        name: author.name,
        picture,
    })
}

/// The author's picture, downloaded once into `pictures` and kept there.
fn picture(
    folder: &Path,
    author: &git_author::Author,
    pictures: &Path,
) -> Option<Arc<RenderImage>> {
    let mut hasher = DefaultHasher::new();
    author.email.to_lowercase().hash(&mut hasher);
    let file: PathBuf = pictures.join(format!("{:016x}.img", hasher.finish()));
    if !file.exists() {
        let url = git_author::picture_url(folder, author)?;
        std::fs::create_dir_all(pictures).ok()?;
        if !git_author::download(&url, &file) {
            return None;
        }
    }
    let mut image = image::load_from_memory(&std::fs::read(&file).ok()?)
        .ok()?
        .to_rgba8();
    // GPUI wants the blue first.
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![Frame::new(image)])))
}

impl Workspace {
    /// Reads what git says of the tabs' folders, now and every two seconds,
    /// off the main thread. Tests start it themselves: their folders are in
    /// Ruche's own repository, which would give every tab a second line.
    pub(super) fn watch_git(&mut self, cx: &mut Context<Self>) {
        let pictures = self.daemon.state_dir.join("pictures");
        self.git_task = cx.spawn(async move |workspace, cx| {
            let mut known = Known::default();
            loop {
                let Ok(folders) = workspace.read_with(cx, |workspace, _| {
                    let sessions = workspace.sessions.iter();
                    sessions
                        .map(|session| (session.id, session.cwd.clone()))
                        .collect::<Vec<_>>()
                }) else {
                    return;
                };
                let pictures = pictures.clone();
                let (git, kept) = cx
                    .background_executor()
                    .spawn(async move {
                        let git = read(folders, &mut known, &pictures);
                        (git, known)
                    })
                    .await;
                known = kept;
                let updated = workspace.update(cx, |workspace, cx| {
                    if workspace.git != git {
                        workspace.git = git;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        });
    }
}
