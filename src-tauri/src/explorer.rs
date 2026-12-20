use crate::{
    error::{Error, Result},
    state::Shared,
    util,
};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::State;

const ACTIONS: [(&str, &str); 4] = [
    ("search", "Search here"),
    ("rules", "Create a rule"),
    ("duplicates", "Find duplicates"),
    ("backup", "Back up folder"),
];

#[derive(serde::Serialize, Clone)]
pub struct Launch {
    action: String,
    path: String,
    directory: String,
}
pub struct Pending(pub Mutex<Option<Launch>>);
pub fn parse(args: Vec<String>) -> Option<Launch> {
    let value = |name: &str| args.windows(2).find(|a| a[0] == name).map(|a| a[1].clone());
    let action = value("--action")?;
    if !ACTIONS.iter().any(|a| a.0 == action) {
        return None;
    }
    let path = PathBuf::from(value("--path")?).canonicalize().ok()?;
    let directory = if path.is_file() {
        path.parent()?
    } else {
        &path
    };
    Some(Launch {
        action,
        path: util::norm(&path),
        directory: util::norm(directory),
    })
}
#[tauri::command]
pub fn take_launch_action(pending: State<Pending>) -> Option<Launch> {
    pending.0.lock().unwrap().take()
}

#[tauri::command(async)]
pub fn open_file(state: State<'_, Shared>, path: String) -> Result<()> {
    let p = Path::new(&path).canonicalize()?;
    let name = util::norm(&p);
    if state.config().tracked_folder(&name).is_none()
        || !state
            .reader()
            .prepare("SELECT 1 FROM files WHERE path=?")?
            .exists([&name])?
    {
        return Err(Error::msg("File is outside the catalog"));
    }
    std::process::Command::new("explorer.exe")
        .arg(name)
        .spawn()?;
    Ok(())
}

#[tauri::command]
pub fn explorer_menu(enabled: Option<bool>) -> Result<bool> {
    #[cfg(windows)]
    {
        menu(
            &winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER),
            r"Software\Classes",
            enabled,
        )
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

#[cfg(windows)]
fn menu(hive: &winreg::RegKey, base: &str, enabled: Option<bool>) -> Result<bool> {
    let exe = std::env::current_exe()?;
    let mut present = true;
    for (kind, token) in [
        ("Directory", "%1"),
        (r"Directory\Background", "%V"),
        ("*", "%1"),
    ] {
        let key = format!(r"{base}\{kind}\shell\FolderPal");
        match enabled {
            Some(true) => {
                let (parent, _) = hive.create_subkey(&key)?;
                parent.set_value("MUIVerb", &"FolderPal")?;
                parent.set_value("SubCommands", &"")?;
                parent.set_value("Icon", &exe.to_string_lossy().as_ref())?;
                for (action, title) in ACTIONS {
                    let (verb, _) = parent.create_subkey(format!(r"shell\{action}"))?;
                    verb.set_value("MUIVerb", &title)?;
                    let (cmd, _) = verb.create_subkey("command")?;
                    cmd.set_value(
                        "",
                        &format!("\"{}\" --action {action} --path \"{token}\"", exe.display()),
                    )?;
                }
            }
            Some(false) => {
                if let Err(e) = hive.delete_subkey_all(&key) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(e.into());
                    }
                }
            }
            None => {}
        }
        present &= hive.open_subkey(key).is_ok()
    }
    Ok(present)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_actions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("नेपाल project.txt");
        std::fs::write(&file, b"test").unwrap();
        for (action, _) in ACTIONS {
            let launch = parse(vec![
                "FolderPal".into(),
                "--action".into(),
                action.into(),
                "--path".into(),
                util::norm(&file),
            ])
            .unwrap();
            assert_eq!(launch.action, action);
            assert_eq!(launch.directory, util::norm(dir.path()));
            assert_eq!(launch.path, util::norm(&file));
        }
    }
    #[test]
    #[cfg(windows)]
    fn disposable_registry_menu() {
        let hive = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        let key = format!(
            r"Software\FolderPalTest-{}-{}",
            std::process::id(),
            util::now_ms()
        );
        assert!(menu(&hive, &key, Some(true)).unwrap());
        for (action, _) in ACTIONS {
            let command: String = hive
                .open_subkey(format!(
                    r"{key}\Directory\Background\shell\FolderPal\shell\{action}\command"
                ))
                .unwrap()
                .get_value("")
                .unwrap();
            assert!(command.ends_with(&format!("--action {action} --path \"%V\"")));
        }
        assert!(!menu(&hive, &key, Some(false)).unwrap());
        hive.delete_subkey_all(key).unwrap();
    }
}
