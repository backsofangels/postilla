//! Comments on the text. Each message is a small JSON file in the project, so two people who write
//! at the same time never change the same file. The format is in docs/POSTILLE.md.

use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::project::{Error, read_bounded, resolve};

pub const FOLDER: &str = "postille";
const MAX_BYTES: u64 = 256 * 1024;

/// The words a comment is about. Lines have no number: they move while people write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    file: String,
    before: String,
    quote: String,
    after: String,
}

/// What a file contains. The first message of a thread has a place, the others name the first one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    place: Option<Place>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    #[serde(default)]
    text: String,
    /// Closes the thread, or opens it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved: Option<bool>,
    #[serde(default)]
    author: String,
    date: String,
}

#[derive(Debug, Serialize)]
pub struct Stored {
    id: String,
    /// The file it is about is no longer there.
    missing: bool,
    #[serde(flatten)]
    message: Message,
}

#[derive(Debug, Default, Serialize)]
pub struct Comments {
    messages: Vec<Stored>,
    unread: Vec<String>,
}

/// Whether a path, from any folder above, is the one of a comment.
pub fn is_message(path: &str) -> bool {
    let mut names = path.rsplit('/');
    names.next().is_some_and(|name| name.ends_with(".json")) && names.next() == Some(FOLDER)
}

fn is_name(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Whether the file is a comment the app can show.
pub fn is_readable(file: &Path) -> bool {
    let plain = fs::symlink_metadata(file).is_ok_and(|data| data.is_file());
    plain && read_bounded(file, MAX_BYTES).is_ok_and(|bytes| serde_json::from_slice::<Message>(&bytes).is_ok())
}

/// The folder of the comments, which may not exist yet. Never a link: it could lead out of the project.
fn folder(root: &Path) -> Result<PathBuf, Error> {
    let folder = root.join(FOLDER);
    match fs::symlink_metadata(&folder) {
        Ok(data) if !data.is_dir() => Err(Error::Outside),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(folder),
    }
}

pub fn list(root: &Path) -> Result<Comments, Error> {
    let mut found = Comments::default();
    let Ok(folder) = folder(root) else {
        found.unread.push(FOLDER.to_owned());
        return Ok(found);
    };
    let Ok(files) = fs::read_dir(folder) else { return Ok(found) };
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else { continue };
        let message = read_bounded(&file.path(), MAX_BYTES).ok();
        match message.and_then(|bytes| serde_json::from_slice::<Message>(&bytes).ok()) {
            Some(message) => {
                let missing = message.place.as_ref().is_some_and(|place| !resolve(root, &place.file).is_ok_and(|file| file.is_file()));
                found.messages.push(Stored { id: id.to_owned(), missing, message });
            }
            None => found.unread.push(format!("{FOLDER}/{name}")),
        }
    }
    found.messages.sort_by(|a, b| (&a.message.date, &a.id).cmp(&(&b.message.date, &b.id)));
    Ok(found)
}

pub fn add(root: &Path, mut message: Message, author: String) -> Result<(), Error> {
    let answers = message.thread.as_deref();
    let useful = !message.text.trim().is_empty() || message.resolved.is_some();
    // The date starts the name of the file, so that the folder is in order.
    let day = message.date.get(..19).unwrap_or_default().replace(':', "-");
    if message.place.is_some() == answers.is_some() || !answers.is_none_or(is_name) || !useful || !is_name(&day) {
        return Err(Error::Missing);
    }
    message.author = author;
    let folder = folder(root)?;
    fs::create_dir_all(&folder)?;
    let random = RandomState::new().build_hasher().finish();
    let mut content = serde_json::to_string_pretty(&message).map_err(|_| Error::Io)?;
    content.push('\n');
    let path = folder.join(format!("{day}-{random:016x}.json"));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
    let written = file.write_all(content.as_bytes()).and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = fs::remove_file(path);
    }
    Ok(written?)
}

/// Comments go with their file, or folder, when its name changes.
pub fn follow(root: &Path, from: &str, to: &str) -> Result<(), Error> {
    for Stored { id, message, .. } in list(root)?.messages {
        let Some(place) = message.place else { continue };
        let Some(rest) = place.file.strip_prefix(from).filter(|rest| rest.is_empty() || rest.starts_with('/')) else {
            continue;
        };
        let folder = folder(root)?;
        let path = folder.join(format!("{id}.json"));
        // The whole content, with what a later Postilla may have added.
        let mut content: Value = serde_json::from_slice(&read_bounded(&path, MAX_BYTES)?).map_err(|_| Error::Io)?;
        // A message written as a JSON array reads like the others, but has no named field to change.
        let Some(file) = content.pointer_mut("/place/file") else { continue };
        *file = format!("{to}{rest}").into();
        let mut text = serde_json::to_string_pretty(&content).map_err(|_| Error::Io)?;
        text.push('\n');
        let mut file = tempfile::NamedTempFile::new_in(&folder)?;
        file.write_all(text.as_bytes())?;
        file.persist(path).map_err(|error| error.error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    fn message(value: Value) -> Message {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn keeps_each_message_in_its_own_file() {
        let temp = TempDir::new().unwrap();
        let root = &temp.path().canonicalize().unwrap();
        assert!(list(root).unwrap().messages.is_empty());
        fs::write(root.join("main.tex"), "").unwrap();
        let place = json!({ "file": "main.tex", "before": "", "quote": "\"Perché\"\n", "after": "" });
        let date = "2026-12-24T10:00:00.000Z";
        let first = message(json!({ "place": place, "text": "È giusto?", "date": date }));
        add(root, first.clone(), "Anna".into()).unwrap();
        let id = list(root).unwrap().messages[0].id.clone();
        assert!(id.starts_with("2026-12-24T10-00-00-"));
        let answer = json!({ "thread": id, "text": "Sì", "resolved": true, "date": "2026-12-24T11:00:00.000Z" });
        add(root, message(answer), "Marco".into()).unwrap();
        fs::write(root.join("postille/rotto.json"), "<<<<").unwrap();

        let found = list(root).unwrap();
        assert_eq!(found.messages[0].message, Message { author: "Anna".into(), ..first });
        assert_eq!((found.messages[1].message.author.as_str(), found.messages[0].missing), ("Marco", false));
        assert_eq!(found.unread, ["postille/rotto.json"]);
    }

    #[test]
    fn a_comment_about_another_computer_is_one_without_its_file() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let place = json!({ "file": "//example.invalid/x", "before": "", "quote": "x", "after": "" });
        add(&root, message(json!({ "place": place, "text": "?", "date": "2026-12-24T10:00:00Z" })), "A".into()).unwrap();
        assert!(list(&root).unwrap().messages[0].missing);
    }

    #[test]
    fn refuses_what_would_leave_the_folder_or_say_nothing() {
        let temp = TempDir::new().unwrap();
        let date = "2026-12-24T10:00:00Z";
        for value in [
            json!({ "text": "Senza posto", "date": date }),
            json!({ "thread": "../main", "text": "Fuori", "date": date }),
            json!({ "thread": "a", "text": " ", "date": date }),
            json!({ "thread": "a", "text": "Data", "date": "../../../../../../x" }),
        ] {
            assert!(add(temp.path(), message(value), "Anna".into()).is_err());
        }
        assert!(!temp.path().join(FOLDER).exists());
    }

    #[test]
    fn keeps_out_of_a_linked_folder() {
        let (temp, outside) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        fs::write(outside.path().join("a.json"), "{}").unwrap();
        crate::project::link_folder(outside.path(), &temp.path().join(FOLDER));
        let root = temp.path().canonicalize().unwrap();
        assert_eq!(list(&root).unwrap().unread, [FOLDER]);
        let answer = json!({ "thread": "a", "text": "?", "date": "2026-12-24T10:00:00Z" });
        assert_eq!(add(&root, message(answer), "A".into()), Err(Error::Outside));
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }

    #[test]
    fn comments_follow_a_renamed_folder() {
        let temp = TempDir::new().unwrap();
        for file in ["capitoli/uno.tex", "capitoli2/due.tex"] {
            let place = json!({ "file": file, "before": "", "quote": "x", "after": "" });
            add(temp.path(), message(json!({ "place": place, "text": "?", "date": "2026-12-24T10:00:00Z" })), "A".into())
                .unwrap();
        }
        // Valid messages, with no field to change.
        let arrays = [r#"[["capitoli/a.tex","","x",""],null,"?",null,"A","d"]"#, r#"{"place":["capitoli/a.tex","","x",""],"date":"d"}"#];
        for (index, text) in arrays.iter().enumerate() {
            fs::write(temp.path().join(FOLDER).join(format!("{index}.json")), text).unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        follow(&root, "capitoli", "parti").unwrap();
        for (index, text) in arrays.iter().enumerate() {
            let file = root.join(FOLDER).join(format!("{index}.json"));
            assert_eq!(fs::read_to_string(&file).unwrap(), *text);
            fs::remove_file(file).unwrap();
        }
        let mut files: Vec<_> =
            list(temp.path()).unwrap().messages.into_iter().map(|m| m.message.place.unwrap().file).collect();
        files.sort();
        assert_eq!(files, ["capitoli2/due.tex", "parti/uno.tex"]);
    }
}
