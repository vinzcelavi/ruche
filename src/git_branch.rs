//! The git branch of a folder, read from the repository's files.

use std::path::{Path, PathBuf};

/// The branch checked out in `folder`, or the commit's short id when there is
/// none. `None` outside a repository.
pub fn current(folder: &Path) -> Option<String> {
    let git_dir = folder
        .ancestors()
        .find_map(|ancestor| git_dir(&ancestor.join(".git")))?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(reference) => Some(
            reference
                .strip_prefix("refs/heads/")
                .unwrap_or(reference)
                .to_string(),
        ),
        None => head.get(..7).map(str::to_string),
    }
}

/// Where a repository keeps its files: `.git` itself, or, in a worktree or a
/// submodule, the folder that file names.
fn git_dir(dot_git: &Path) -> Option<PathBuf> {
    if dot_git.is_dir() {
        return Some(dot_git.to_path_buf());
    }
    let content = std::fs::read_to_string(dot_git).ok()?;
    let target = content.trim().strip_prefix("gitdir: ")?;
    // An absolute path replaces the other.
    Some(dot_git.parent()?.join(target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_of_repositories_and_worktrees() {
        let root = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("branch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, content: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        write("repo/.git/HEAD", "ref: refs/heads/feat/new-thing\n");
        write("repo/src/deep/file", "");
        assert_eq!(current(&root.join("repo")).unwrap(), "feat/new-thing");
        assert_eq!(
            current(&root.join("repo/src/deep")).unwrap(),
            "feat/new-thing"
        );

        let worktree = root.join("repo/.git/worktrees/fix");
        write("repo/.git/worktrees/fix/HEAD", "ref: refs/heads/fix\n");
        write("fix/.git", &format!("gitdir: {}\n", worktree.display()));
        assert_eq!(current(&root.join("fix")).unwrap(), "fix");
        write("repo/sub/.git", "gitdir: ../.git/modules/sub\n");
        write(
            "repo/.git/modules/sub/HEAD",
            "90a7928c1f6e0000000000000000000000000000\n",
        );
        assert_eq!(current(&root.join("repo/sub")).unwrap(), "90a7928");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(current(Path::new("/nowhere/at/all")), None);
    }
}
