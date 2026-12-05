//! The data folder: settings, window state, groups, and registered apps.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::atomic::{read_json, write_atomic, write_json};
use super::history::History;
use super::ids::{is_slug, unique_slug};
use super::model::{ActionKind, AppDef, DataLocation, Group, Groups, Settings, WindowState};

/// An app folder as loaded from disk: either a valid definition or an error message.
#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "Valid apps are the common case. Keeping them inline preserves the public variant and avoids allocating a box for every app."
)]
pub enum LoadedApp {
    /// `app.json` was read and validated.
    Ok(AppDef),
    /// The app folder exists but its data is corrupted; the app is shown as errored.
    Errored {
        /// Folder name (the app id).
        id: String,
        /// What went wrong.
        error: String,
    },
}

impl LoadedApp {
    /// The app id.
    pub fn id(&self) -> &str {
        match self {
            LoadedApp::Ok(app) => &app.id,
            LoadedApp::Errored { id, .. } => id,
        }
    }
}

/// Access to the `data/` folder.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    app_mutations: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Store {
    /// Opens (and creates) the data folder at `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let store = Self::at(root.into());
        fs::create_dir_all(store.meta_dir())
            .with_context(|| format!("cannot create {}", store.meta_dir().display()))?;
        fs::create_dir_all(store.apps_dir())?;
        Ok(store)
    }

    /// Uses an existing location without creating any files.
    pub(crate) fn at(root: PathBuf) -> Self {
        Self {
            root,
            app_mutations: Default::default(),
        }
    }

    /// Serializes app definition transactions shared by the editor, MCP, and the runner.
    pub(crate) fn app_mutation(&self) -> std::sync::MutexGuard<'_, ()> {
        self.app_mutations.lock().unwrap()
    }

    /// Removes temporary actions and their script files after the definition is saved.
    pub(crate) fn remove_single_use(
        &self,
        app: &mut AppDef,
        action_id: Option<&str>,
    ) -> Result<()> {
        let mut updated = app.clone();
        let removed: Vec<_> = updated
            .actions
            .items
            .extract_if(.., |action| {
                action.single_use && action_id.is_none_or(|id| id == action.id)
            })
            .collect();
        if removed.is_empty() {
            return Ok(());
        }
        self.save_app(&updated)?;
        for action in removed {
            if let Some(path) = self.script_path(app, &action.id)
                && let Err(error) = fs::remove_file(&path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("cannot remove temporary script {}: {error}", path.display());
            }
        }
        *app = updated;
        Ok(())
    }

    /// The default data folder: `data/` next to the executable.
    pub fn default_root() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.join("data")))
            .unwrap_or_else(|| PathBuf::from("data"))
    }

    /// The data folder chosen in Settings (`meta/data-location.json` of the default data
    /// folder), or the default one when none is chosen.
    pub fn configured_root() -> PathBuf {
        let default = Self::default_root();
        Self::load_location(&default)
            .custom_root()
            .map(Path::to_path_buf)
            .unwrap_or(default)
    }

    /// Reads the data location kept in the default data folder `default_root`; a missing or
    /// corrupted file gives the default location.
    pub fn load_location(default_root: &Path) -> DataLocation {
        let path = Self::location_file(default_root);
        if !path.exists() {
            return DataLocation::default();
        }
        read_json(&path).unwrap_or_else(|e| {
            log::error!("{e:#}");
            DataLocation::default()
        })
    }

    /// Writes the data location into the default data folder `default_root`.
    pub fn save_location(default_root: &Path, location: &DataLocation) -> Result<()> {
        let path = Self::location_file(default_root);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        write_json(&path, location)
    }

    pub(crate) fn location_file(default_root: &Path) -> PathBuf {
        default_root.join("meta").join("data-location.json")
    }

    /// The data folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `data/meta`.
    pub fn meta_dir(&self) -> PathBuf {
        self.root.join("meta")
    }

    /// `data/apps`.
    pub fn apps_dir(&self) -> PathBuf {
        self.root.join("apps")
    }

    /// `data/apps/<id>`.
    pub fn app_dir(&self, id: &str) -> PathBuf {
        self.apps_dir().join(id)
    }

    /// History of an app.
    pub fn history(&self, id: &str) -> History {
        History::new(&self.app_dir(id))
    }

    /// Loads settings; a missing file gives defaults, a corrupted one is logged and replaced
    /// by defaults in memory (the file is left untouched until the next save).
    pub fn load_settings(&self) -> Settings {
        let mut settings: Settings = self.load_meta("settings.json");
        settings.single_use_history = settings.single_use_history.clamp(1, 1000);
        settings
    }

    /// Saves settings.
    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        write_json(&self.meta_dir().join("settings.json"), settings)
    }

    /// Loads the window state.
    pub fn load_window_state(&self) -> WindowState {
        self.load_meta("window-state.json")
    }

    /// Saves the window state.
    pub fn save_window_state(&self, state: &WindowState) -> Result<()> {
        write_json(&self.meta_dir().join("window-state.json"), state)
    }

    /// Loads groups.
    pub fn load_groups(&self) -> Groups {
        self.load_meta("groups.json")
    }

    /// Saves groups.
    pub fn save_groups(&self, groups: &Groups) -> Result<()> {
        groups.validate_parents().map_err(anyhow::Error::msg)?;
        write_json(&self.meta_dir().join("groups.json"), groups)
    }

    /// Creates a group or updates its name and parent while preserving its ID.
    pub(crate) fn save_group(&self, id: Option<&str>, name: &str, parent: &str) -> Result<String> {
        let _mutation = self.app_mutation();
        let mut groups = self.load_groups();
        let name = name.trim();
        if name.is_empty() {
            bail!("Enter a group name.");
        }
        let folded = name.to_lowercase();
        if groups.groups.iter().any(|group| {
            Some(group.id.as_str()) != id && group.name.trim().to_lowercase() == folded
        }) {
            bail!("A group already uses this name.");
        }
        let parent_id = (!parent.is_empty()).then(|| parent.to_owned());
        let id = if let Some(id) = id {
            let group = groups
                .groups
                .iter_mut()
                .find(|group| group.id == id)
                .context("This group no longer exists.")?;
            group.name = name.to_owned();
            group.parent_id = parent_id;
            id.to_owned()
        } else {
            let apps = self.load_apps();
            let id = unique_slug(name, |id| {
                groups.groups.iter().any(|group| group.id == id)
                    || apps
                        .iter()
                        .any(|app| matches!(app, LoadedApp::Ok(app) if app.group == id))
            });
            groups.groups.push(Group {
                id: id.clone(),
                name: name.to_owned(),
                parent_id,
            });
            id
        };
        self.save_groups(&groups)?;
        Ok(id)
    }

    /// Removes one group and promotes its direct apps and child groups to its parent.
    pub(crate) fn remove_group(&self, id: &str) -> Result<()> {
        let _mutation = self.app_mutation();
        let mut groups = self.load_groups();
        let parent = groups
            .preorder()
            .into_iter()
            .find(|node| node.group.id == id)
            .context("This group no longer exists.")?
            .parent
            .map(str::to_owned);
        groups.groups.retain(|group| group.id != id);
        for group in &mut groups.groups {
            if group.parent_id.as_deref() == Some(id) {
                group.parent_id.clone_from(&parent);
            }
        }
        groups.validate_parents().map_err(anyhow::Error::msg)?;

        let destination = parent.as_deref().unwrap_or_default();
        let mut existing = Vec::new();
        let mut moved = Vec::new();
        for loaded in self.load_apps() {
            if let LoadedApp::Ok(app) = loaded {
                if app.group == id {
                    moved.push(app);
                } else if app.group == destination {
                    existing.push(app);
                }
            }
        }
        // Write the app assignments first so interrupted writes still refer to valid groups.
        let mut written = Vec::new();
        let result = (|| -> Result<()> {
            if !moved.is_empty() {
                for (index, before) in existing.into_iter().chain(moved).enumerate() {
                    let order = i32::try_from((index + 1) * 10)?;
                    if before.group != destination || before.order != order {
                        let mut app = before.clone();
                        app.group = destination.to_owned();
                        app.order = order;
                        self.save_app(&app)?;
                        written.push(before);
                    }
                }
            }
            self.save_groups(&groups)
        })();
        if result.is_err() {
            for app in written.into_iter().rev() {
                if let Err(error) = self.save_app(&app) {
                    log::warn!(
                        "cannot restore the group or order of app {}: {error:#}",
                        app.id
                    );
                }
            }
        }
        result
    }

    fn load_meta<T: serde::de::DeserializeOwned + Default>(&self, name: &str) -> T {
        let path = self.meta_dir().join(name);
        if !path.exists() {
            return T::default();
        }
        read_json(&path).unwrap_or_else(|e| {
            log::error!("{e:#}");
            T::default()
        })
    }

    /// Loads valid apps by saved order, name and id, followed by invalid apps by id.
    /// The caller arranges groups.
    pub fn load_apps(&self) -> Vec<LoadedApp> {
        let mut apps = Vec::new();
        let entries = match fs::read_dir(self.apps_dir()) {
            Ok(entries) => entries,
            Err(e) => {
                log::warn!("cannot list app definitions: {e}");
                return apps;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    log::warn!("cannot read an app directory entry: {e}");
                    continue;
                }
            };
            if !entry.path().is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            apps.push(self.load_app(&id));
        }
        apps.sort_by_cached_key(|app| match app {
            LoadedApp::Ok(app) => (false, app.order, app.name.to_lowercase(), app.id.clone()),
            LoadedApp::Errored { id, .. } => (true, 0, String::new(), id.clone()),
        });
        apps
    }

    /// Persists an unambiguous order for each group with tied valid definitions.
    pub fn repair_tied_app_order(&self) {
        let mut groups = std::collections::BTreeMap::<String, Vec<AppDef>>::new();
        for app in self.load_apps() {
            match app {
                LoadedApp::Ok(app) => groups.entry(app.group.clone()).or_default().push(app),
                LoadedApp::Errored { id, error } => log::warn!("cannot load app {id}: {error}"),
            }
        }
        for apps in groups.values_mut() {
            if !apps.windows(2).any(|pair| pair[0].order == pair[1].order) {
                continue;
            }
            let mut written = Vec::new();
            for (index, app) in apps.iter_mut().enumerate() {
                let order = (index as i32 + 1) * 10;
                if app.order == order {
                    continue;
                }
                let old_order = std::mem::replace(&mut app.order, order);
                if let Err(error) = self.save_app(app) {
                    log::warn!("cannot repair the order of app {}: {error:#}", app.id);
                    for (app, old_order) in written {
                        let app: &mut AppDef = app;
                        app.order = old_order;
                        if let Err(error) = self.save_app(app) {
                            log::warn!("cannot restore the order of app {}: {error:#}", app.id);
                        }
                    }
                    break;
                }
                written.push((app, old_order));
            }
        }
    }

    /// Loads and validates one app.
    pub fn load_app(&self, id: &str) -> LoadedApp {
        let result = (|| -> Result<AppDef> {
            let dir = self.app_dir(id);
            if !is_slug(id)
                || fs::symlink_metadata(&dir)?.file_attributes()
                    & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT.0
                    != 0
            {
                bail!("invalid app folder {}", dir.display());
            }
            let app: AppDef = read_json(&dir.join("app.json"))?;
            if app.id != id {
                bail!("app.json has id \"{}\" but its folder is \"{id}\"", app.id);
            }
            app.validate().map_err(anyhow::Error::msg)?;
            Ok(app)
        })();
        match result {
            Ok(app) => LoadedApp::Ok(app),
            Err(e) => LoadedApp::Errored {
                id: id.to_string(),
                error: format!("{e:#}"),
            },
        }
    }

    /// Saves `app.json` after validating it.
    pub fn save_app(&self, app: &AppDef) -> Result<()> {
        app.validate().map_err(anyhow::Error::msg)?;
        write_json(&self.app_dir(&app.id).join("app.json"), app)
    }

    /// Creates a new app with a unique id derived from `name`.
    pub fn create_app(&self, name: &str, settings: &Settings) -> Result<AppDef> {
        let name = name.trim();
        if name.is_empty() {
            bail!("the app name is empty");
        }
        self.ensure_unique_name(name, None)?;
        let id = unique_slug(name, |s| self.app_dir(s).exists());
        let mut app = AppDef::new(&id, name, settings);
        app.order = self
            .load_apps()
            .iter()
            .filter_map(|a| match a {
                LoadedApp::Ok(a) => Some(a.order),
                _ => None,
            })
            .max()
            .map_or(10, |o| o + 10);
        self.save_app(&app)?;
        Ok(app)
    }

    /// Fails when another app already uses `name` (case-insensitive).
    pub fn ensure_unique_name(&self, name: &str, except_id: Option<&str>) -> Result<()> {
        let taken = self.load_apps().into_iter().any(|a| match a {
            LoadedApp::Ok(a) => {
                Some(a.id.as_str()) != except_id && a.name.eq_ignore_ascii_case(name.trim())
            }
            _ => false,
        });
        if taken {
            bail!("an app named \"{}\" already exists", name.trim());
        }
        Ok(())
    }

    /// Deletes an app folder including its history.
    pub fn delete_app(&self, id: &str) -> Result<()> {
        if !is_slug(id) {
            bail!("invalid app id \"{id}\"");
        }
        let dir = self.app_dir(id);
        fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))
    }

    /// Moves an app folder to `meta/trash/` (so an agent's removal can be undone) and returns
    /// where it went. The trash is emptied on the next start.
    pub fn trash_app(&self, id: &str) -> Result<PathBuf> {
        if !is_slug(id) {
            bail!("invalid app id \"{id}\"");
        }
        let trash = self.meta_dir().join("trash");
        fs::create_dir_all(&trash)?;
        let target = trash.join(format!(
            "{id}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S%3f")
        ));
        fs::rename(self.app_dir(id), &target)
            .with_context(|| format!("cannot move the app \"{id}\" to the trash"))?;
        Ok(target)
    }

    /// Deletes everything in `meta/trash/`.
    pub fn empty_trash(&self) {
        let trash = self.meta_dir().join("trash");
        if trash.exists()
            && let Err(e) = fs::remove_dir_all(&trash)
        {
            log::warn!("cannot empty the trash: {e}");
        }
    }

    /// Copies an image file as the app icon (`icon.<ext>`), replacing the previous one.
    /// The caller saves `app` afterwards.
    pub fn set_icon(&self, app: &mut AppDef, source: &Path, ext: &str) -> Result<()> {
        let dir = self.app_dir(&app.id);
        let bytes =
            fs::read(source).with_context(|| format!("cannot read {}", source.display()))?;
        if let Some(old) = app.icon.take() {
            let _ = fs::remove_file(dir.join(old));
        }
        let name = format!("icon.{ext}");
        write_atomic(&dir.join(&name), &bytes)?;
        app.icon = Some(name);
        Ok(())
    }

    /// Copies an image file as the custom icon of an action, replacing the previous one.
    /// It lives next to the scripts so agent undo snapshots include it. The caller saves
    /// `app` afterwards.
    pub fn set_action_icon(
        &self,
        app: &mut AppDef,
        action_id: &str,
        source: &Path,
        ext: &str,
    ) -> Result<()> {
        if app
            .action(action_id)
            .is_some_and(|action| action.single_use)
        {
            bail!("single-use actions cannot have an image icon");
        }
        let bytes =
            fs::read(source).with_context(|| format!("cannot read {}", source.display()))?;
        self.remove_action_icon(app, action_id);
        let dir = self.app_dir(&app.id);
        let action = app
            .action_mut(action_id)
            .with_context(|| format!("there is no action \"{action_id}\""))?;
        let name = super::model::action_icon_file(action_id, ext);
        write_atomic(&dir.join(&name), &bytes)?;
        action.icon_file = Some(name);
        Ok(())
    }

    /// Deletes the custom icon of an action, if it has one. The caller saves `app`.
    pub fn remove_action_icon(&self, app: &mut AppDef, action_id: &str) {
        let dir = self.app_dir(&app.id);
        if let Some(old) = app
            .action_mut(action_id)
            .and_then(|action| action.icon_file.take())
        {
            let _ = fs::remove_file(dir.join(old));
        }
    }

    /// Absolute path of an action's custom icon, if it has one.
    pub fn action_icon_path(&self, app: &AppDef, action_id: &str) -> Option<PathBuf> {
        let action = app.action(action_id)?;
        action
            .icon_file
            .as_ref()
            .map(|f| self.app_dir(&app.id).join(f))
    }

    /// Absolute path of an action's script, if it has one.
    pub fn script_path(&self, app: &AppDef, action_id: &str) -> Option<PathBuf> {
        let action = app.action(action_id)?;
        action
            .script
            .as_ref()
            .map(|s| self.app_dir(&app.id).join(s))
    }

    /// Reads the script of an action; empty when it has none.
    pub fn read_script(&self, app: &AppDef, action_id: &str) -> String {
        self.script_path(app, action_id)
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default()
    }

    /// Writes the script of an action to `actions/<action-id>.ps1` and records the path in
    /// the action. An empty script removes it (build/run buttons are then disabled).
    /// The caller saves `app` afterwards.
    pub fn write_script(&self, app: &mut AppDef, action_id: &str, script: &str) -> Result<()> {
        let app_dir = self.app_dir(&app.id);
        let action = app
            .action_mut(action_id)
            .with_context(|| format!("unknown action \"{action_id}\""))?;
        if action.kind == ActionKind::BuildRun {
            bail!("the Build + Run action has no script of its own");
        }
        let relative = format!("actions/{action_id}.ps1");
        let path = app_dir.join(&relative);
        if script.trim().is_empty() {
            let _ = fs::remove_file(&path);
            action.script = None;
        } else {
            // UTF-8 with BOM so Windows PowerShell 5.1 reads non-ASCII text correctly.
            let mut bytes = b"\xEF\xBB\xBF".to_vec();
            bytes.extend_from_slice(script.as_bytes());
            write_atomic(&path, &bytes)?;
            action.script = Some(relative);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managing_groups_preserves_ids_and_promotes_contents_in_order() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let parent = store.save_group(None, "Projects", "").unwrap();
        let child = store.save_group(None, "Child", &parent).unwrap();
        let leaf = store.save_group(None, "Leaf", &child).unwrap();
        assert!(store.save_group(None, " projects ", "").is_err());
        assert!(store.save_group(Some(&child), "Child", &leaf).is_err());
        assert_eq!(
            store.save_group(Some(&child), "Renamed", &parent).unwrap(),
            child
        );

        let settings = Settings::default();
        for (id, group, order) in [
            ("existing", parent.as_str(), 20),
            ("later", child.as_str(), 50),
            ("earlier", child.as_str(), 10),
            ("nested", leaf.as_str(), 30),
        ] {
            let mut app = AppDef::new(id, id, &settings);
            app.group = group.into();
            app.order = order;
            store.save_app(&app).unwrap();
        }

        store.remove_group(&child).unwrap();
        let groups = store.load_groups();
        assert_eq!(groups.groups.len(), 2);
        assert_eq!(groups.groups[1].parent_id.as_deref(), Some(parent.as_str()));
        let app_ids_in = |group: &str| {
            store
                .load_apps()
                .into_iter()
                .filter_map(|loaded| match loaded {
                    LoadedApp::Ok(app) if app.group == group => Some(app.id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(app_ids_in(&parent), ["existing", "earlier", "later"]);
        assert_eq!(app_ids_in(&leaf), ["nested"]);
        store.remove_group(&parent).unwrap();
        assert_eq!(store.load_groups().groups[0].parent_id, None);
        assert_eq!(app_ids_in(""), ["existing", "earlier", "later"]);
        assert_eq!(app_ids_in(&leaf), ["nested"]);
    }

    #[test]
    fn create_load_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let settings = Settings::default();
        let a = store.create_app("My App", &settings).unwrap();
        assert_eq!(a.id, "my-app");
        assert!(store.create_app("my app", &settings).is_err());
        let b = store.create_app("Other", &settings).unwrap();
        assert!(b.order > a.order);
        let apps = store.load_apps();
        assert_eq!(apps.len(), 2);
        store.delete_app("my-app").unwrap();
        assert_eq!(store.load_apps().len(), 1);
    }

    #[test]
    fn data_location_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let default = dir.path().join("data");
        assert_eq!(Store::load_location(&default), DataLocation::default());
        let location = DataLocation {
            custom: true,
            path: Some(dir.path().join("repo").join("runbay")),
        };
        Store::save_location(&default, &location).unwrap();
        let loaded = Store::load_location(&default);
        assert_eq!(loaded, location);
        assert_eq!(loaded.custom_root(), location.path.as_deref());
        let off = DataLocation {
            custom: false,
            ..location
        };
        assert_eq!(off.custom_root(), None);
    }

    #[test]
    fn corrupted_app_is_errored() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        fs::create_dir_all(store.app_dir("bad")).unwrap();
        fs::write(store.app_dir("bad").join("app.json"), "{ nope").unwrap();
        let apps = store.load_apps();
        assert!(matches!(&apps[0], LoadedApp::Errored { id, .. } if id == "bad"));
    }

    #[test]
    fn scripts_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = store.create_app("A", &Settings::default()).unwrap();
        store
            .write_script(&mut app, "build", "Write-Output 'ü'")
            .unwrap();
        store.save_app(&app).unwrap();
        assert_eq!(
            app.action("build").unwrap().script.as_deref(),
            Some("actions/build.ps1")
        );
        assert!(
            store
                .read_script(&app, "build")
                .ends_with("Write-Output 'ü'")
        );
        assert!(store.write_script(&mut app, "build-run", "x").is_err());
        store.write_script(&mut app, "build", "  ").unwrap();
        assert!(app.action("build").unwrap().script.is_none());
    }

    #[test]
    fn window_state_round_trip() {
        use crate::data::{Mode, WindowRect, WindowState};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.load_window_state(), WindowState::default());
        let state = WindowState {
            mode: Mode::Compact,
            full: Some(WindowRect {
                x: -10,
                y: 20,
                width: 900,
                height: 600,
            }),
            full_maximized: true,
            compact: Some(WindowRect {
                x: 1,
                y: 2,
                width: 320,
                height: 420,
            }),
            icon: None,
            expanded_folders: [("example".into(), ["/Checks".into()].into())].into(),
            home_group: crate::data::HomeGroup::Named("work".into()),
            collapsed_groups: ["work".into(), "home".into()].into(),
        };
        store.save_window_state(&state).unwrap();
        assert_eq!(store.load_window_state(), state);
    }

    #[test]
    fn trash_and_icons() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = store.create_app("Iconic", &Settings::default()).unwrap();
        let png = dir.path().join("a.png");
        fs::write(&png, b"png").unwrap();
        store.set_icon(&mut app, &png, "png").unwrap();
        assert_eq!(app.icon.as_deref(), Some("icon.png"));
        assert!(store.app_dir(&app.id).join("icon.png").exists());
        let trash = store.trash_app(&app.id).unwrap();
        assert!(trash.join("app.json").exists());
        assert!(!store.app_dir(&app.id).exists());
        store.empty_trash();
        assert!(!trash.exists());
    }

    #[test]
    fn corrupted_settings_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        fs::write(store.meta_dir().join("settings.json"), "[").unwrap();
        assert_eq!(store.load_settings(), Settings::default());
    }
}
