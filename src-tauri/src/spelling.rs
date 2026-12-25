//! Spell check in Italian and English. WebView2 cannot choose a language for one document, so both are
//! added to the settings of Postilla's own profile before the webview starts.

use serde_json::{Value, json};

const DICTIONARIES: [&str; 2] = ["it", "en-US"];

/// The settings with both dictionaries and everything else kept. Nothing if there is nothing to write:
/// both are there already, or the settings are not as expected.
fn with_dictionaries(settings: &str) -> Option<String> {
    let mut settings: Value = serde_json::from_str(settings).ok()?;
    let spellcheck = settings.as_object_mut()?.entry("spellcheck").or_insert_with(|| json!({}));
    let list = spellcheck.as_object_mut()?.entry("dictionaries").or_insert_with(|| json!([])).as_array_mut()?;
    let before = list.len();
    for language in DICTIONARIES {
        if !list.iter().any(|item| item == language) {
            list.push(language.into());
        }
    }
    (list.len() != before).then(|| settings.to_string())
}

/// A new profile has no settings file yet: it gets the dictionaries at the next start.
#[cfg(windows)]
pub fn enable(app: &tauri::AppHandle) {
    use std::io::{self, Write};
    use tauri::Manager;

    // The folder that Tauri gives to WebView2.
    let Ok(data) = app.path().app_local_data_dir() else { return };
    let folder = data.join("EBWebView").join("Default");
    let file = folder.join("Preferences");
    let write = || -> io::Result<()> {
        let Some(settings) = with_dictionaries(&std::fs::read_to_string(&file)?) else { return Ok(()) };
        let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
        temp.write_all(settings.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(&file)?;
        Ok(())
    };
    // Spell check is not a reason to stop the app.
    if let Err(error) = write()
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("spelling: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(settings: &str) -> Option<Value> {
        with_dictionaries(settings).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn adds_the_dictionaries_and_keeps_the_rest() {
        let old = r#"{"a":[1,2],"spellcheck":{"dictionaries":["it"],"dictionary":""}}"#;
        let new = json!({"a":[1,2],"spellcheck":{"dictionaries":["it","en-US"],"dictionary":""}});
        assert_eq!(result(old), Some(new));
        let new = json!({"spellcheck":{"dictionaries":["it","en-US"]}});
        assert_eq!(result("{}"), Some(new));
    }

    #[test]
    fn leaves_the_rest_alone() {
        for settings in [
            r#"{"spellcheck":{"dictionaries":["en-US","it"]}}"#,
            "",
            "{\"a\":",
            "[]",
            r#"{"spellcheck":1}"#,
            r#"{"spellcheck":{"dictionaries":"it"}}"#,
        ] {
            assert_eq!(with_dictionaries(settings), None, "{settings}");
        }
    }
}
