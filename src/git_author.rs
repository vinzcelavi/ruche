//! Who made the last commit of a folder's branch, when it is neither the user
//! nor Claude, and where their picture is on GitHub.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The address of Claude's own commits.
const CLAUDE_EMAIL: &str = "noreply@anthropic.com";

/// The side a picture is asked for at, in pixels: twice what the sidebar
/// shows, for Retina screens, and then some.
const PICTURE_SIZE: u32 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub email: String,
    /// The commit, for GitHub to tell who made it.
    pub sha: String,
}

/// The author of the last commit in `folder`, unless it is the user, as git's
/// `user.email` there says, or Claude.
pub fn last_other_author(folder: &Path) -> Option<Author> {
    let log = git(folder, &["log", "-1", "--format=%H%x00%an%x00%ae"])?;
    let mut fields = log.split('\0');
    let (sha, name, email) = (fields.next()?, fields.next()?, fields.next()?);
    let me = git(folder, &["config", "user.email"]).unwrap_or_default();
    if email.eq_ignore_ascii_case(&me) || email.eq_ignore_ascii_case(CLAUDE_EMAIL) {
        return None;
    }
    Some(Author {
        name: name.to_string(),
        email: email.to_string(),
        sha: sha.to_string(),
    })
}

/// What stands for an author without a picture: the first letters of the
/// first and last words of their name.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = |word: Option<&&str>| word.and_then(|word| word.chars().next());
    match words.len() {
        0 => "?".to_string(),
        1 => first(words.first()).into_iter().collect(),
        _ => [first(words.first()), first(words.last())]
            .into_iter()
            .flatten()
            .collect(),
    }
    .to_uppercase()
}

/// Where the author's picture is on GitHub: from a GitHub no-reply address
/// alone, else from the commit as GitHub knows it, through `gh`. `None` when
/// the repository is not on GitHub, or `gh` is missing or not signed in.
pub fn picture_url(folder: &Path, author: &Author) -> Option<String> {
    if let Some(url) = noreply_picture(&author.email) {
        return Some(url);
    }
    let remote = git(folder, &["remote", "get-url", "origin"])?;
    let (owner, repository) = github_repository(&remote)?;
    let commit = format!("repos/{owner}/{repository}/commits/{}", author.sha);
    let url = run(Command::new(find_program("gh")?).args([
        "api",
        &commit,
        "--jq",
        ".author.avatar_url",
    ]))?;
    if !url.starts_with("https://") {
        return None;
    }
    let separator = if url.contains('?') { '&' } else { '?' };
    Some(format!("{url}{separator}s={PICTURE_SIZE}"))
}

/// Downloads `url` to `file`, whole or not at all.
pub fn download(url: &str, file: &Path) -> bool {
    let partial = file.with_extension("part");
    let fetched = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--fail",
            "--location",
            "--max-time",
            "10",
            "--output",
        ])
        .arg(&partial)
        .arg(url)
        .status()
        .is_ok_and(|status| status.success());
    fetched && std::fs::rename(&partial, file).is_ok()
}

/// The picture of a GitHub no-reply address: `<id>+<login>@…` or, for older
/// accounts, `<login>@…`.
fn noreply_picture(email: &str) -> Option<String> {
    let user = email.strip_suffix("@users.noreply.github.com")?;
    Some(match user.split_once('+') {
        Some((id, _)) if id.chars().all(|c| c.is_ascii_digit()) => {
            format!("https://avatars.githubusercontent.com/u/{id}?s={PICTURE_SIZE}")
        }
        _ => format!("https://github.com/{user}.png?size={PICTURE_SIZE}"),
    })
}

/// The owner and name of a repository on GitHub, from the URL of a remote.
fn github_repository(remote: &str) -> Option<(String, String)> {
    let path = [
        "git@github.com:",
        "https://github.com/",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| remote.strip_prefix(prefix))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repository) = path.split_once('/')?;
    Some((owner.to_string(), repository.to_string()))
}

/// A program on the `PATH`, or where Homebrew puts it: an app opened from the
/// Finder gets a `PATH` without those.
fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|program| program.is_file())
}

fn git(folder: &Path, args: &[&str]) -> Option<String> {
    run(Command::new("git").arg("-C").arg(folder).args(args))
}

/// What a command printed, trimmed, when it succeeded.
fn run(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_from_a_noreply_address_alone() {
        assert_eq!(
            noreply_picture("12345+octo@users.noreply.github.com").unwrap(),
            "https://avatars.githubusercontent.com/u/12345?s=64"
        );
        assert_eq!(
            noreply_picture("octo@users.noreply.github.com").unwrap(),
            "https://github.com/octo.png?size=64"
        );
        assert_eq!(noreply_picture("octo@example.com"), None);
    }

    #[test]
    fn github_remotes_name_their_repository() {
        let named = |remote: &str| github_repository(remote);
        let expected = Some(("owner".to_string(), "repo".to_string()));
        assert_eq!(named("git@github.com:owner/repo.git"), expected);
        assert_eq!(named("https://github.com/owner/repo"), expected);
        assert_eq!(named("https://github.com/owner/repo.git/"), expected);
        assert_eq!(named("ssh://git@github.com/owner/repo.git"), expected);
        assert_eq!(named("git@gitlab.com:owner/repo.git"), None);
    }

    #[test]
    fn initials_are_of_the_first_and_last_names() {
        assert_eq!(initials("Léa Martin"), "LM");
        assert_eq!(initials("Jean de la Fontaine"), "JF");
        assert_eq!(initials("octo"), "O");
        assert_eq!(initials("  "), "?");
    }

    #[test]
    fn the_last_commit_counts_only_when_it_is_someone_else_s() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("git-author-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git").arg("-C").arg(&dir).args(args).status();
            assert!(status.unwrap().success(), "git {args:?}");
        };
        git(&["init", "--quiet"]);
        git(&["config", "user.email", "me@example.com"]);
        git(&["config", "user.name", "Me"]);
        let commit = |author: &str| {
            // Whatever the user's own configuration signs or hooks.
            git(&[
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "x",
                "--author",
                author,
            ]);
        };

        commit("Me <me@example.com>");
        assert_eq!(last_other_author(&dir), None);
        commit("Claude <noreply@anthropic.com>");
        assert_eq!(last_other_author(&dir), None);
        commit("Ada Lovelace <ada@example.com>");
        let author = last_other_author(&dir).unwrap();
        assert_eq!(author.name, "Ada Lovelace");
        assert_eq!(author.email, "ada@example.com");
        assert_eq!(author.sha.len(), 40);
        // Not on GitHub: no picture to ask for.
        assert_eq!(picture_url(&dir, &author), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
