//! The prompts of a Claude conversation, from `history.jsonl` in Claude
//! Code's configuration directory: one JSON object per prompt, every
//! conversation together, the latest at the end.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::Deserialize;

/// The popup shows the whole conversation; this only bounds one answer, far
/// above what a conversation holds.
pub const PROMPT_COUNT: usize = 1000;

/// The file is read from its end by pieces of this size.
const CHUNK: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Entry {
    display: String,
    #[serde(rename = "sessionId")]
    session_id: String,
}

/// The last `count` prompts of `conversation`, oldest first. A file that does
/// not exist holds none.
pub fn last_prompts(
    config_dir: &Path,
    conversation: &str,
    count: usize,
) -> io::Result<Vec<String>> {
    let mut file = match File::open(config_dir.join("history.jsonl")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut start = file.seek(SeekFrom::End(0))?;
    let mut prompts = Vec::new();
    // What is read and not looked at yet: the end of a line that begins
    // before `start`.
    let mut pending: Vec<u8> = Vec::new();
    while start > 0 && prompts.len() < count {
        let length = CHUNK.min(start);
        start -= length;
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0; length as usize];
        file.read_exact(&mut bytes)?;
        bytes.append(&mut pending);
        let whole_lines = match bytes.iter().position(|byte| *byte == b'\n') {
            _ if start == 0 => 0,
            Some(line_break) => line_break + 1,
            None => bytes.len(),
        };
        prompts.extend(
            bytes[whole_lines..]
                .split(|byte| *byte == b'\n')
                .rev()
                .filter_map(|line| prompt_of(line, conversation))
                .take(count - prompts.len()),
        );
        bytes.truncate(whole_lines);
        pending = bytes;
    }
    prompts.reverse();
    Ok(prompts)
}

/// The prompt on a line, if it is one of `conversation`.
fn prompt_of(line: &[u8], conversation: &str) -> Option<String> {
    let line = std::str::from_utf8(line).ok()?;
    // Most lines are from other conversations: not worth parsing.
    if !line.contains(conversation) {
        return None;
    }
    let entry: Entry = serde_json::from_str(line).ok()?;
    (entry.session_id == conversation && !entry.display.trim().is_empty()).then_some(entry.display)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn config_dir(name: &str, history: &str) -> PathBuf {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("history.jsonl"), history).unwrap();
        dir
    }

    fn line(conversation: &str, prompt: &str) -> String {
        let entry = serde_json::json!({
            "display": prompt,
            "pastedContents": {},
            "timestamp": 1_764_700_000_000_u64,
            "project": "/Users/someone/code",
            "sessionId": conversation,
        });
        format!("{entry}\n")
    }

    #[test]
    fn the_last_prompts_of_the_conversation_oldest_first() {
        let mut history = String::from("not json, mine\n{\"sessionId\":\"mine\"}\n");
        for index in 0..5 {
            history += &line("mine", &format!("prompt {index}\nwith \"two\" lines"));
            history += &line("other", "about mine, in another conversation");
        }
        history += &line("mine", "  ");
        history += "{\"display\":\"cut short\",\"sessionId\":\"mine\"";
        let dir = config_dir("order", &history);
        assert_eq!(
            last_prompts(&dir, "mine", 3).unwrap(),
            [2, 3, 4].map(|index| format!("prompt {index}\nwith \"two\" lines"))
        );
        assert_eq!(last_prompts(&dir, "mine", 8).unwrap().len(), 5);
        assert_eq!(last_prompts(&dir, "unknown", 8).unwrap(), [""; 0]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(last_prompts(&dir, "mine", 8).unwrap(), [""; 0]);
    }

    #[test]
    fn lines_across_the_pieces_read_are_whole() {
        // Longer than a piece, with characters of several bytes, and many
        // small ones so that the cuts fall anywhere.
        let long = "é漢".repeat(CHUNK as usize / 2);
        let mut history = line("mine", "first") + &line("mine", &long);
        let mut expected = vec!["first".to_string(), long];
        for index in 0..3000 {
            history += &line("other", &format!("noise {index}"));
            if index % 1000 == 0 {
                let prompt = format!("prompt é {index}");
                history += &line("mine", &prompt);
                expected.push(prompt);
            }
        }
        let dir = config_dir("pieces", &history);
        assert_eq!(last_prompts(&dir, "mine", 8).unwrap(), expected);
        assert_eq!(last_prompts(&dir, "mine", 2).unwrap(), expected[3..]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
