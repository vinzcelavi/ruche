//! The file a Finder copy puts on the pasteboard. GPUI reads the pasteboard
//! as text first, and for a copied file that text is only its name.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSString, NSURL};

/// Image formats the thumbnail of a pasted file can show.
const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff"];

/// The path of the file on the general pasteboard, if a file was copied.
pub fn copied_file() -> Option<PathBuf> {
    // SAFETY: `generalPasteboard` and `stringForType:` are plain AppKit
    // getters; AppKit is loaded, GPUI runs on it.
    let url: Option<Retained<NSString>> = unsafe {
        let pasteboard: Option<Retained<AnyObject>> =
            msg_send![class!(NSPasteboard), generalPasteboard];
        let kind = NSString::from_str("public.file-url");
        msg_send![&*pasteboard?, stringForType: &*kind]
    };
    path_from_file_url(&url?.to_string())
}

/// The path a `file://` URL points to. The Finder puts a file reference URL
/// (`file:///.file/id=…`) on the pasteboard; the system resolves it.
fn path_from_file_url(url: &str) -> Option<PathBuf> {
    if !url.starts_with("file:") {
        return None;
    }
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    let path = url.filePathURL()?.path()?;
    Some(PathBuf::from(path.to_string()))
}

/// Whether the thumbnail can show `path`.
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_reference_urls_resolve_to_paths() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/tmp");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pasted image.png"), b"").unwrap();
        let file = dir.join("pasted image.png").canonicalize().unwrap();
        let plain = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().unwrap()));
        let reference = plain.fileReferenceURL().unwrap().absoluteString().unwrap();
        assert!(
            reference.to_string().starts_with("file:///.file/id="),
            "{reference}"
        );
        assert_eq!(
            path_from_file_url(&reference.to_string()),
            Some(file.clone())
        );
        let encoded = plain.absoluteString().unwrap().to_string();
        assert!(encoded.contains("%20"), "{encoded}");
        assert_eq!(path_from_file_url(&encoded), Some(file));
        assert_eq!(path_from_file_url("not a url"), None);
    }

    #[test]
    fn images_are_told_by_their_extension() {
        assert!(is_image(Path::new("/Users/me/Downloads/bottom panel.png")));
        assert!(is_image(Path::new("photo.JPEG")));
        assert!(!is_image(Path::new("notes.md")));
        assert!(!is_image(Path::new("no-extension")));
    }
}
