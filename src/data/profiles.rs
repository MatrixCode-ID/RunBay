//! Local inventory and profile transactions shared by UI and MCP.

mod files;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{DataLocation, GlobalSettings, Groups, ProfileSettings, Settings, Store, WindowState};
use crate::runner::RunManager;

const INITIAL: &str = "default";

/// Storage for the live inventory and its last known good snapshot.
pub trait Persistence: Send + Sync {
    /// Reads a value, distinguishing absence from failure.
    fn read(&self, backup: bool) -> Result<Option<String>>;
    /// Replaces exactly one value.
    fn write(&self, backup: bool, value: &str) -> Result<()>;
}

/// A machine-local profile registration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// Stable ID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Absolute folder.
    pub folder: PathBuf,
    /// Deletion target persisted before files are removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion: Option<Deletion>,
}

/// File identity pinned before confirming a folder deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deletion {
    volume: u32,
    index: u64,
}

/// Startup profile selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartupMode {
    /// Open the last active profile.
    Last,
    /// Open a designated profile.
    Default,
}

/// Complete machine-local configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    schema_version: u32,
    /// Increases on each persisted change.
    pub revision: u64,
    /// Registered profiles.
    pub profiles: Vec<Profile>,
    /// Last successfully opened profile.
    pub last_active_profile_id: String,
    /// Startup selection mode.
    pub startup_mode: StartupMode,
    /// Designated profile in Default mode.
    pub default_profile_id: Option<String>,
    /// Shared preferences.
    pub global_settings: GlobalSettings,
    window_state: WindowGeometry,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WindowGeometry {
    mode: super::Mode,
    full: Option<super::WindowRect>,
    full_maximized: bool,
    compact: Option<super::WindowRect>,
    icon: Option<super::WindowRect>,
}

impl From<&WindowState> for WindowGeometry {
    fn from(window: &WindowState) -> Self {
        Self {
            mode: window.mode,
            full: window.full,
            full_maximized: window.full_maximized,
            compact: window.compact,
            icon: window.icon,
        }
    }
}

impl WindowGeometry {
    fn with_view(&self, mut view: WindowState) -> WindowState {
        view.mode = self.mode;
        view.full = self.full;
        view.full_maximized = self.full_maximized;
        view.compact = self.compact;
        view.icon = self.icon;
        view
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileView<'a> {
    home_group: &'a super::HomeGroup,
    collapsed_groups: &'a std::collections::BTreeSet<String>,
    expanded_folders: &'a std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl Configuration {
    fn initial(folder: PathBuf) -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            profiles: vec![Profile {
                id: INITIAL.into(),
                name: "Default".into(),
                description: None,
                folder,
                deletion: None,
            }],
            last_active_profile_id: INITIAL.into(),
            startup_mode: StartupMode::Last,
            default_profile_id: None,
            global_settings: GlobalSettings::default(),
            window_state: WindowGeometry::default(),
        }
    }

    fn profile(&self, id: &str) -> Result<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .with_context(|| format!("Unknown profile \"{id}\"."))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "Unsupported profile configuration version {}.",
            self.schema_version
        );
        self.profile(&self.last_active_profile_id)?;
        match (self.startup_mode, &self.default_profile_id) {
            (StartupMode::Default, Some(id)) => ensure!(
                self.profile(id)?.deletion.is_none(),
                "The startup profile is pending deletion."
            ),
            (StartupMode::Last, None) => {}
            _ => bail!("Invalid startup selection."),
        }
        for (i, p) in self.profiles.iter().enumerate() {
            ensure!(
                super::ids::is_slug(&p.id) && !p.name.trim().is_empty(),
                "Invalid profile ID or name."
            );
            ensure!(
                p.folder.is_absolute() && p.folder.parent().is_some(),
                "Invalid profile folder {}.",
                p.folder.display()
            );
            for other in &self.profiles[..i] {
                ensure!(
                    p.id != other.id && !files::same_name(&p.name, &other.name),
                    "Duplicate profile name or ID."
                );
                ensure!(
                    !files::overlap(&p.folder, &other.folder),
                    "Profile folders overlap."
                );
            }
        }
        Ok(())
    }

    fn startup_id(&self) -> &str {
        self.default_profile_id
            .as_deref()
            .unwrap_or(&self.last_active_profile_id)
    }
}

/// Registration with status for the UI and MCP.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileStatus {
    /// Registration details.
    #[serde(flatten)]
    pub profile: Profile,
    /// Whether the data can be opened.
    pub available: bool,
    /// Whether the profile is loaded.
    pub active: bool,
    /// Whether the profile is the designated startup default.
    pub startup_default: bool,
    /// Availability or deletion error.
    pub error: Option<String>,
}

/// Portable content to copy.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CopySelection {
    /// Action defaults.
    pub settings: bool,
    /// App definitions.
    pub apps: bool,
    /// Action definitions and tree.
    pub actions: bool,
    /// Action scripts.
    pub scripts: bool,
    /// App groups.
    pub groups: bool,
    /// App and action images.
    pub icons: bool,
    /// Run records and logs.
    pub history: bool,
}

impl Default for CopySelection {
    fn default() -> Self {
        Self {
            settings: true,
            apps: true,
            actions: true,
            scripts: true,
            groups: true,
            icons: true,
            history: false,
        }
    }
}

impl CopySelection {
    fn validate(self) -> Result<()> {
        ensure!(!self.actions || self.apps, "Actions require apps.");
        ensure!(!self.scripts || self.actions, "Scripts require actions.");
        ensure!(!self.history || self.apps, "History requires apps.");
        ensure!(!self.icons || self.apps, "Icons require apps.");
        Ok(())
    }
}

/// How to initialize a registration.
pub enum AddKind<'a> {
    /// Initialize empty RunBay data.
    New,
    /// Register recognizable RunBay data.
    Existing,
    /// Copy selected data from the source ID.
    Copy(&'a str, CopySelection),
}

/// Values supplied in a profile edit.
#[derive(Clone)]
pub struct ProfileEdit {
    /// Display name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Explicit data directory.
    pub folder: PathBuf,
}

/// Identity captured before an operation can be delayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Local profile ID.
    pub id: String,
    /// Profile generation.
    pub generation: u64,
}

/// Store and runner pinned to one profile context.
#[derive(Clone)]
pub struct Runtime {
    /// Profile generation.
    pub target: Target,
    /// Profile storage.
    pub store: Store,
    /// Profile runs.
    pub manager: RunManager,
    /// Effective settings.
    pub settings: Arc<RwLock<Settings>>,
}

struct State {
    config: Configuration,
    saved: Option<String>,
    config_error: Option<String>,
    backup: Option<Configuration>,
    startup_error: Option<String>,
    selected: String,
    active: Option<Runtime>,
    stores: HashMap<String, Store>,
    generation: u64,
}

/// Owns profile selection and serializes cross-profile operations.
pub struct Profiles {
    state: Mutex<State>,
    operations: Mutex<()>,
    reserved: Arc<AtomicBool>,
    persistence: Option<Box<dyn Persistence>>,
    runtime_root: PathBuf,
    executable: PathBuf,
    fallback: Runtime,
}

/// Reserves a transition while the GUI displays its choices.
pub struct Reservation(Arc<AtomicBool>);

impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Profiles {
    /// Stable path for diagnostics, discovery, and updates.
    pub fn runtime_root() -> Result<PathBuf> {
        Ok(
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?)
                .join("RunBay"),
        )
    }

    /// Opens the machine-local inventory, importing legacy configuration if absent.
    pub fn open(
        persistence: Box<dyn Persistence>,
        legacy: &Path,
        runtime_root: PathBuf,
        exe: PathBuf,
    ) -> Arc<Self> {
        let mut saved = None;
        let mut config_error = None;
        let mut startup_error = None;
        let mut migrate = false;
        let mut config = Configuration::initial(legacy.to_owned());
        match persistence.read(false) {
            Ok(Some(raw)) => match parse_config(&raw) {
                Ok(valid) => {
                    config = valid;
                    saved = Some(raw);
                }
                Err(e) => {
                    config_error = Some(format!("Invalid Registry profile configuration: {e:#}"))
                }
            },
            Ok(None) => match persistence.read(true) {
                Ok(None) => match import_legacy(legacy, &mut config) {
                    Ok(()) => migrate = true,
                    Err(e) => {
                        startup_error = Some(format!("Cannot import the legacy profile: {e:#}"))
                    }
                },
                Ok(Some(_)) => {
                    config_error =
                        Some("The Registry configuration is missing. A backup exists.".into())
                }
                Err(e) => {
                    config_error = Some(format!(
                        "Cannot check for a Registry configuration backup: {e:#}"
                    ))
                }
            },
            Err(e) => {
                config_error = Some(format!(
                    "Cannot read the Registry profile configuration: {e:#}"
                ))
            }
        }
        let backup = if config_error.is_some() {
            persistence
                .read(true)
                .ok()
                .flatten()
                .and_then(|raw| parse_config(&raw).ok())
        } else {
            None
        };
        if let Some(valid) = &backup {
            config = valid.clone();
        }
        let service = Self::create(config, runtime_root, exe, Some(persistence));
        {
            let mut state = service.state.lock().unwrap();
            state.saved = saved;
            state.config_error = config_error;
            state.startup_error = startup_error;
            state.backup = backup;
            if state.config_error.is_none() && state.startup_error.is_none() {
                let selected = state.selected.clone();
                let result = service
                    .candidate(&mut state, &selected)
                    .and_then(|runtime| {
                        if migrate || state.config.last_active_profile_id != selected {
                            let mut next = state.config.clone();
                            next.last_active_profile_id = selected;
                            service.persist(&mut state, next)?;
                        }
                        prepare(&runtime);
                        state.active = Some(runtime);
                        Ok(())
                    });
                if let Err(e) = result {
                    state.startup_error = Some(format!("{e:#}"));
                }
            }
        }
        service
    }

    /// Creates a fixed-profile instance that bypasses the Registry.
    pub fn isolated(
        store: Store,
        manager: RunManager,
        settings: Arc<RwLock<Settings>>,
    ) -> Arc<Self> {
        let root = store.root().to_owned();
        let mut config = Configuration::initial(root.clone());
        config.global_settings = GlobalSettings::from(&*settings.read().unwrap());
        config.window_state = WindowGeometry::from(&store.load_window_state());
        let service = Self::create(config, root, PathBuf::new(), None);
        service.state.lock().unwrap().active = Some(Runtime {
            target: Target {
                id: INITIAL.into(),
                generation: 0,
            },
            store,
            manager,
            settings,
        });
        service
    }

    fn create(
        config: Configuration,
        runtime_root: PathBuf,
        executable: PathBuf,
        persistence: Option<Box<dyn Persistence>>,
    ) -> Arc<Self> {
        let selected = config.startup_id().to_owned();
        let store = Store::at(runtime_root.join("unavailable"));
        let fallback = Runtime {
            target: Target {
                id: selected.clone(),
                generation: 0,
            },
            manager: RunManager::new(store.clone(), config.global_settings.output_line_limit),
            store,
            settings: Arc::new(RwLock::new(Settings::effective(
                &config.global_settings,
                &ProfileSettings::default(),
            ))),
        };
        Arc::new(Self {
            state: Mutex::new(State {
                config,
                saved: None,
                config_error: None,
                backup: None,
                startup_error: None,
                selected,
                active: None,
                stores: HashMap::new(),
                generation: 0,
            }),
            operations: Mutex::new(()),
            reserved: Arc::new(AtomicBool::new(false)),
            persistence,
            runtime_root,
            executable,
            fallback,
        })
    }

    /// Returns process-owned storage.
    pub fn runtime_path(&self) -> &Path {
        &self.runtime_root
    }

    /// True when the profile is fixed by --data-dir.
    pub fn fixed(&self) -> bool {
        self.persistence.is_none()
    }

    /// Current recovery error.
    pub fn error(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        state
            .config_error
            .clone()
            .or_else(|| state.startup_error.clone())
    }

    /// Whether a validated backup is available.
    pub fn can_restore(&self) -> bool {
        self.state.lock().unwrap().backup.is_some()
    }

    /// Explicitly restores a validated Registry backup.
    pub fn restore(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let backup = state
            .backup
            .clone()
            .context("No valid configuration backup is available.")?;
        self.persist(&mut state, backup)?;
        state.config_error = None;
        state.backup = None;
        *self.fallback.settings.write().unwrap() =
            Settings::effective(&state.config.global_settings, &ProfileSettings::default());
        state.startup_error = Some("Configuration restored. Choose a profile to open.".into());
        Ok(())
    }

    /// Machine-local settings and inventory snapshot.
    pub fn configuration(&self) -> Configuration {
        self.state.lock().unwrap().config.clone()
    }

    /// Current runtime, with an inert placeholder for recovery.
    pub fn current(&self) -> Runtime {
        self.state
            .lock()
            .unwrap()
            .active
            .clone()
            .unwrap_or_else(|| self.fallback.clone())
    }

    /// Whether a callback still belongs to the visible runtime.
    pub fn is_current(&self, target: &Target) -> bool {
        self.state
            .lock()
            .unwrap()
            .active
            .as_ref()
            .is_some_and(|r| &r.target == target)
    }

    /// Verifies that the active context still points to its registered directory.
    pub fn check_open(&self, target: &Target) -> Result<()> {
        let state = self.state.lock().unwrap();
        let runtime = state
            .active
            .as_ref()
            .filter(|runtime| &runtime.target == target)
            .context("Open a profile before changing its data.")?;
        if !self.fixed() {
            files::validate_identity(runtime.store.root())?;
        }
        files::validate_existing(runtime.store.root())
    }

    /// Takes the operation gate without blocking the UI.
    pub fn operation(&self) -> Result<MutexGuard<'_, ()>> {
        let gate = self
            .operations
            .try_lock()
            .map_err(|_| anyhow::anyhow!("A profile operation is in progress. Try again."))?;
        ensure!(
            !self.reserved.load(Ordering::Acquire),
            "A profile transition is pending. Try again."
        );
        Ok(gate)
    }

    /// Prevents new work from starting while a transition is confirmed.
    pub fn reserve(&self) -> Result<Reservation> {
        let _gate = self.operation()?;
        self.reserved.store(true, Ordering::Release);
        Ok(Reservation(self.reserved.clone()))
    }

    /// Enters the operation gate for the owner of a transition reservation.
    pub fn reserved_operation(&self, reservation: &Reservation) -> Result<MutexGuard<'_, ()>> {
        ensure!(
            Arc::ptr_eq(&self.reserved, &reservation.0),
            "Invalid profile transition reservation."
        );
        self.operations
            .try_lock()
            .map_err(|_| anyhow::anyhow!("A profile operation is in progress. Try again."))
    }

    /// Captures identity before showing a confirmation.
    pub fn capture(&self, id: Option<&str>) -> Result<Target> {
        let state = self.state.lock().unwrap();
        let id = id.unwrap_or(&state.selected);
        state.config.profile(id)?;
        Ok(Target {
            id: id.to_owned(),
            generation: state.generation,
        })
    }

    /// Validates identity after a confirmation.
    pub fn validate_target(&self, target: &Target) -> Result<()> {
        validate_target(&self.state.lock().unwrap(), target)
    }

    /// Pins a store and runner for a captured profile.
    pub fn resolve(&self, target: &Target) -> Result<Runtime> {
        let mut state = self.state.lock().unwrap();
        validate_target(&state, target)?;
        if let Some(active) = &state.active
            && active.target.id == target.id
        {
            if !self.fixed() {
                files::validate_identity(active.store.root())?;
                files::validate_existing(active.store.root())?;
            }
            return Ok(active.clone());
        }
        self.candidate(&mut state, &target.id)
    }

    /// Lists local profiles.
    pub fn list(&self) -> Vec<ProfileStatus> {
        let state = self.state.lock().unwrap();
        if state.config_error.is_some() && state.backup.is_none() {
            return Vec::new();
        }
        state
            .config
            .profiles
            .iter()
            .map(|p| status(&state, p))
            .collect()
    }

    /// Gets the status of a registration.
    pub fn get(&self, id: &str) -> Result<ProfileStatus> {
        let state = self.state.lock().unwrap();
        Ok(status(&state, state.config.profile(id)?))
    }
}

impl Profiles {
    /// Registers a new, existing, or copied folder without opening it.
    pub fn add(&self, edit: ProfileEdit, kind: AddKind<'_>) -> Result<ProfileStatus> {
        let mut state = self.state.lock().unwrap();
        self.editable(&state)?;
        let mut next = state.config.clone();
        // SAFETY: CoCreateGuid writes a new UUID and needs no COM apartment.
        let guid = unsafe { windows::Win32::System::Com::CoCreateGuid() }?;
        let id = format!("profile-{:032x}", guid.to_u128());
        let mut profile = self.registration(&state, id, edit)?;
        let source = match kind {
            AddKind::Copy(id, selection) => {
                selection.validate()?;
                let p = state.config.profile(id)?.clone();
                ensure!(p.deletion.is_none(), "The source is pending deletion.");
                ensure!(
                    !state
                        .active
                        .as_ref()
                        .is_some_and(|r| r.target.id == id && !r.manager.active().is_empty()),
                    "Stop the source profile's active runs before copying."
                );
                Some((Self::store(&mut state, &p), selection))
            }
            _ => None,
        };
        let mut publication = None;
        if matches!(kind, AddKind::Existing) {
            load_runtime(
                &state.config.global_settings,
                Store::at(profile.folder.clone()),
                &profile,
                state.generation,
                false,
            )?;
        } else {
            publication = Some(files::publish(&profile.folder, source.as_ref(), |path| {
                self.validate_folder(&state, &profile.id, path)
            })?);
            profile.folder = files::identity(&profile.folder)?;
        }
        next.profiles.push(profile.clone());
        self.persist(&mut state, next)?;
        if let Some(publication) = publication {
            publication.commit();
        }
        Ok(status(&state, &profile))
    }

    fn transition_target(
        &self,
        state: &State,
        target: &Target,
        edit: Option<&ProfileEdit>,
        reload: bool,
    ) -> Result<(Profile, bool)> {
        validate_target(state, target)?;
        let old = state.config.profile(&target.id)?;
        let profile = if let Some(edit) = edit {
            self.editable(state)?;
            self.registration(state, target.id.clone(), edit.clone())?
        } else {
            old.clone()
        };
        ensure!(
            profile.deletion.is_none(),
            "This profile is pending deletion."
        );
        let selected = state.selected == target.id;
        let repoint = profile.folder != old.folder;
        let replaces = match (edit.is_some(), reload) {
            (true, _) => selected && (repoint || state.active.is_none()),
            (false, true) => selected,
            _ => !selected || state.active.is_none(),
        };
        if replaces || reload || repoint {
            load_runtime(
                &state.config.global_settings,
                Store::at(profile.folder.clone()),
                &profile,
                state.generation,
                self.fixed(),
            )?;
        }
        Ok((profile, replaces))
    }

    /// Validates the destination and lists runs affected by the proposed transition.
    pub fn preflight(
        &self,
        target: &Target,
        edit: Option<&ProfileEdit>,
        reload: bool,
    ) -> Result<(String, Vec<String>, bool)> {
        let state = self.state.lock().unwrap();
        let (profile, replaces) = self.transition_target(&state, target, edit, reload)?;
        let affected = state.config.profile(&state.selected).unwrap_or(&profile);
        let runs = if replaces {
            state
                .active
                .iter()
                .flat_map(|r| r.manager.active())
                .map(|r| {
                    let info = r.info();
                    format!("{} ({})", info.run_id, info.action_name)
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok((affected.name.clone(), runs, replaces))
    }

    /// Changes the context under the operation gate after checking and stopping runs.
    pub fn transition(
        &self,
        target: &Target,
        edit: Option<ProfileEdit>,
        reload: bool,
        stop_running: bool,
    ) -> Result<ProfileStatus> {
        let (affected, runs, _) = self.preflight(target, edit.as_ref(), reload)?;
        if !runs.is_empty() {
            ensure!(
                stop_running,
                "Profile \"{affected}\" has {} active run(s): {}. Pass stop_running: true to stop them.",
                runs.len(),
                runs.join(", ")
            );
            let manager = self.current().manager;
            manager.stop_all(Duration::from_secs(10));
            ensure!(
                manager.active().is_empty(),
                "Some runs did not stop. The current profile is still active."
            );
        }
        let mut state = self.state.lock().unwrap();
        let (profile, replaces) = self.transition_target(&state, target, edit.as_ref(), reload)?;
        let mut next = state.config.clone();
        if edit.is_some() {
            *next
                .profiles
                .iter_mut()
                .find(|p| p.id == target.id)
                .unwrap() = profile.clone();
        }
        let candidate = if replaces {
            let store = Self::store(&mut state, &profile);
            let runtime = load_runtime(
                &next.global_settings,
                store,
                &profile,
                state.generation + 1,
                self.fixed(),
            )?;
            if self.fixed() {
                next.global_settings = GlobalSettings::from(&*runtime.settings.read().unwrap());
                next.window_state = WindowGeometry::from(&runtime.store.load_window_state());
            }
            next.last_active_profile_id.clone_from(&target.id);
            Some(runtime)
        } else {
            if reload || profile.folder != state.config.profile(&target.id)?.folder {
                load_runtime(
                    &next.global_settings,
                    Store::at(profile.folder.clone()),
                    &profile,
                    state.generation,
                    self.fixed(),
                )?;
            }
            None
        };
        if !self.fixed()
            && (edit.is_some()
                || next.last_active_profile_id != state.config.last_active_profile_id
                || state.saved.is_none())
        {
            self.persist(&mut state, next)?;
        } else if self.fixed() {
            state.config = next;
        }
        if let Some(runtime) = candidate {
            prepare(&runtime);
            state.generation += 1;
            state
                .stores
                .insert(target.id.clone(), runtime.store.clone());
            state.active = Some(runtime);
            state.selected.clone_from(&target.id);
            state.startup_error = None;
        } else if edit.is_some() || reload {
            // Invalidate requests waiting for approval against the old data.
            state.generation += 1;
            state.stores.remove(&target.id);
        }
        Ok(status(&state, &profile))
    }

    /// Sets the startup profile mode independently of activation.
    pub fn set_startup(&self, mode: StartupMode, id: Option<&str>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.editable(&state)?;
        let mut next = state.config.clone();
        next.startup_mode = mode;
        next.default_profile_id = match mode {
            StartupMode::Last => None,
            StartupMode::Default => Some(id.context("Select a default profile.")?.to_owned()),
        };
        self.persist(&mut state, next)
    }

    /// Validates removal and captures the confirmed directory identity.
    pub fn removal(&self, target: &Target, delete: bool) -> Result<(Profile, Option<Deletion>)> {
        let state = self.state.lock().unwrap();
        self.editable(&state)?;
        validate_target(&state, target)?;
        let profile = removable(&state, &target.id)?;
        let identity = if delete {
            self.validate_folder(&state, &profile.id, &profile.folder)?;
            Some(files::deletion_identity(profile)?)
        } else {
            None
        };
        Ok((profile.clone(), identity))
    }

    /// Removes the registration after revalidating any confirmed deletion target.
    pub fn remove(&self, target: &Target, deletion: Option<Deletion>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.editable(&state)?;
        validate_target(&state, target)?;
        let profile = removable(&state, &target.id)?.clone();
        if let Some(identity) = deletion {
            self.validate_folder(&state, &profile.id, &profile.folder)?;
            let pinned = files::pin_deletion(&profile, &identity)?;
            let mut next = state.config.clone();
            next.profiles
                .iter_mut()
                .find(|p| p.id == profile.id)
                .unwrap()
                .deletion = Some(identity);
            self.persist(&mut state, next)?;
            if let Some(pinned) = pinned {
                files::delete_folder(&profile.folder, pinned).with_context(|| format!("Could not finish deleting {}. Some files may already be gone. Retry or unregister the folder.", profile.folder.display()))?;
            }
        }
        let mut next = state.config.clone();
        next.profiles.retain(|p| p.id != target.id);
        let selected = if state.selected == target.id {
            next.profiles[0].id.clone()
        } else {
            state.selected.clone()
        };
        if next.last_active_profile_id == target.id {
            next.last_active_profile_id.clone_from(&selected);
        }
        self.persist(&mut state, next).context(
            "Could not unregister the profile. Any completed file deletion is permanent.",
        )?;
        state.stores.remove(&target.id);
        state.selected = selected;
        state.generation += 1;
        Ok(())
    }

    /// Persists shared settings and, when changed, the target's portable defaults.
    pub fn save_settings(
        &self,
        runtime: &Runtime,
        before: &Settings,
        new: &Settings,
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            state.config_error.is_none(),
            "Restore configuration before saving settings."
        );
        let portable = ProfileSettings::from(new);
        let global = GlobalSettings::from(new);
        if self.fixed() {
            runtime.store.save_settings(new)?;
            state.config.global_settings = global;
        } else {
            let path = runtime.store.meta_dir().join("settings.json");
            let previous = if ProfileSettings::from(before) != portable {
                ensure!(
                    runtime.store.root() != self.fallback.store.root(),
                    "Open a profile before saving action defaults."
                );
                let old = files::read_optional(&path)?;
                super::atomic::write_json(&path, &portable)?;
                Some(old)
            } else {
                None
            };
            if state.config.global_settings != global {
                let mut next = state.config.clone();
                next.global_settings = global;
                if let Err(e) = self.persist(&mut state, next) {
                    if let Some(old) = previous {
                        files::restore_file(&path, old).context(
                            "Could not restore portable settings after the Registry error",
                        )?;
                    }
                    return Err(e);
                }
            }
        }
        *runtime.settings.write().unwrap() = new.clone();
        let active = state.active.as_ref().unwrap_or(&self.fallback);
        let portable = ProfileSettings::from(&*active.settings.read().unwrap());
        let effective = Settings::effective(&state.config.global_settings, &portable);
        active.manager.set_line_limit(effective.output_line_limit);
        *active.settings.write().unwrap() = effective;
        Ok(())
    }

    /// Combines machine-local geometry and the selected profile's view preferences.
    pub fn window_state(&self) -> WindowState {
        let state = self.state.lock().unwrap();
        let view = state
            .active
            .as_ref()
            .map(|r| r.store.load_window_state())
            .unwrap_or_default();
        state.config.window_state.with_view(view)
    }

    /// Persists the shared geometry and current profile view in their owners.
    pub fn save_window_state(&self, window: &WindowState) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let geometry = WindowGeometry::from(window);
        if self.fixed() {
            state
                .active
                .as_ref()
                .unwrap()
                .store
                .save_window_state(window)?;
            state.config.window_state = geometry;
            return Ok(());
        }
        ensure!(
            state.config_error.is_none(),
            "Restore configuration before saving window state."
        );
        if let Some(active) = &state.active
            && view_only(&active.store.load_window_state()) != view_only(window)
        {
            files::validate_identity(active.store.root())?;
            files::validate_existing(active.store.root())?;
            super::atomic::write_json(
                &active.store.meta_dir().join("window-state.json"),
                &ProfileView {
                    home_group: &window.home_group,
                    collapsed_groups: &window.collapsed_groups,
                    expanded_folders: &window.expanded_folders,
                },
            )?;
        }
        if state.config.window_state != geometry {
            let mut next = state.config.clone();
            next.window_state = geometry;
            self.persist(&mut state, next)?;
        }
        Ok(())
    }

    fn editable(&self, state: &State) -> Result<()> {
        ensure!(
            !self.fixed(),
            "The profile inventory is fixed by --data-dir."
        );
        ensure!(
            state.config_error.is_none(),
            "Restore configuration before editing profiles."
        );
        Ok(())
    }

    fn persist(&self, state: &mut State, mut next: Configuration) -> Result<()> {
        next.revision += 1;
        next.validate()?;
        let raw = serde_json::to_string(&next)?;
        if let Some(backend) = &self.persistence {
            if let Some(previous) = &state.saved {
                backend.write(true, previous)?;
            }
            backend.write(false, &raw)?;
        }
        state.saved = Some(raw);
        state.config = next;
        Ok(())
    }

    fn registration(&self, state: &State, id: String, edit: ProfileEdit) -> Result<Profile> {
        let name = edit.name.trim();
        ensure!(!name.is_empty(), "Enter a profile name.");
        ensure!(
            !state
                .config
                .profiles
                .iter()
                .any(|p| p.id != id && files::same_name(&p.name, name)),
            "A profile already uses this name."
        );
        let previous = state.config.profile(&id).ok();
        let folder = if previous.is_some_and(|p| p.folder == edit.folder) {
            edit.folder
        } else {
            self.validate_folder(state, &id, &edit.folder)?
        };
        Ok(Profile {
            deletion: state
                .config
                .profile(&id)
                .ok()
                .and_then(|p| p.deletion.clone()),
            id,
            name: name.to_owned(),
            description: edit
                .description
                .as_deref()
                .and_then(super::optional_description),
            folder,
        })
    }

    fn validate_folder(&self, state: &State, id: &str, path: &Path) -> Result<PathBuf> {
        let folder = files::identity(path)?;
        ensure!(
            folder.parent().is_some(),
            "A drive or share root cannot be a profile folder."
        );
        let exe = files::identity(&self.executable)?;
        let runtime = files::identity(&self.runtime_root)?;
        ensure!(
            !files::contains(&folder, &exe) && !files::overlap(&folder, &runtime),
            "The profile folder overlaps RunBay's executable or runtime storage."
        );
        for p in state.config.profiles.iter().filter(|p| p.id != id) {
            let current = files::identity(&p.folder).unwrap_or_else(|_| p.folder.clone());
            ensure!(
                !files::overlap(&current, &folder) && !files::overlap(&p.folder, &folder),
                "The folder overlaps profile \"{}\".",
                p.name
            );
        }
        Ok(folder)
    }

    fn store(state: &mut State, profile: &Profile) -> Store {
        let store = state
            .stores
            .entry(profile.id.clone())
            .or_insert_with(|| Store::at(profile.folder.clone()));
        if store.root() != profile.folder {
            return Store::at(profile.folder.clone());
        }
        store.clone()
    }

    fn candidate(&self, state: &mut State, id: &str) -> Result<Runtime> {
        let profile = state.config.profile(id)?.clone();
        let store = Self::store(state, &profile);
        load_runtime(
            &state.config.global_settings,
            store,
            &profile,
            state.generation,
            self.fixed(),
        )
    }
}

fn removable<'a>(state: &'a State, id: &str) -> Result<&'a Profile> {
    let p = state.config.profile(id)?;
    ensure!(
        state
            .active
            .as_ref()
            .is_none_or(|runtime| runtime.target.id != id),
        "Open another profile before removing this one."
    );
    ensure!(
        state.config.profiles.len() > 1,
        "Keep at least one registered profile."
    );
    ensure!(
        state.config.default_profile_id.as_deref() != Some(id),
        "Choose another startup default or Load last profile first."
    );
    Ok(p)
}

fn validate_target(state: &State, target: &Target) -> Result<()> {
    ensure!(
        state.config_error.is_none(),
        "The local profile configuration needs recovery."
    );
    ensure!(
        target.generation == state.generation,
        "The profile changed. Retry the operation."
    );
    state.config.profile(&target.id)?;
    Ok(())
}

fn parse_config(raw: &str) -> Result<Configuration> {
    let config: Configuration = serde_json::from_str(raw)?;
    config.validate()?;
    Ok(config)
}

fn import_legacy(default: &Path, config: &mut Configuration) -> Result<()> {
    let location: DataLocation = files::optional_json(&Store::location_file(default))?;
    let custom = location.custom_root();
    ensure!(
        !location.custom || custom.is_some(),
        "The legacy custom data path is missing."
    );
    let folder = std::path::absolute(custom.unwrap_or(default))?;
    config.profiles[0].folder = files::identity(&folder).unwrap_or_else(|_| folder.clone());
    if custom.is_none() && !folder.try_exists()? {
        Store::open(&folder)?;
    }
    files::check_directory(&folder)?;
    let settings: Settings = files::optional_json(&folder.join("meta/settings.json"))?;
    let window: WindowState = files::optional_json(&folder.join("meta/window-state.json"))?;
    config.global_settings = GlobalSettings::from(&settings);
    config.window_state = WindowGeometry::from(&window);
    Ok(())
}

fn load_runtime(
    global: &GlobalSettings,
    store: Store,
    profile: &Profile,
    generation: u64,
    fixed: bool,
) -> Result<Runtime> {
    ensure!(
        profile.deletion.is_none(),
        "Profile \"{}\" is pending deletion.",
        profile.name
    );
    if !fixed {
        files::validate_identity(store.root())?;
    }
    files::validate_existing(store.root()).with_context(|| {
        format!(
            "Cannot open profile \"{}\" at {}",
            profile.name,
            store.root().display()
        )
    })?;
    let settings = if fixed {
        store.load_settings()
    } else {
        let mut portable: ProfileSettings =
            files::optional_json(&store.meta_dir().join("settings.json"))?;
        portable.single_use_history = portable.single_use_history.clamp(1, 1000);
        Settings::effective(global, &portable)
    };
    let groups: Groups = files::optional_json(&store.meta_dir().join("groups.json"))?;
    groups.validate_parents().map_err(anyhow::Error::msg)?;
    let _: WindowState = files::optional_json(&store.meta_dir().join("window-state.json"))?;
    for entry in store.load_apps() {
        if let super::LoadedApp::Ok(app) = entry {
            store.history(&app.id).read()?;
        }
    }
    Ok(Runtime {
        target: Target {
            id: profile.id.clone(),
            generation,
        },
        manager: RunManager::new(store.clone(), settings.output_line_limit),
        store,
        settings: Arc::new(RwLock::new(settings)),
    })
}

fn prepare(runtime: &Runtime) {
    runtime.store.empty_trash();
    runtime.store.repair_tied_app_order();
    runtime.manager.startup_cleanup();
}

fn status(state: &State, profile: &Profile) -> ProfileStatus {
    let error = if profile.deletion.is_some() {
        Some("Folder deletion is pending or incomplete.".into())
    } else {
        files::validate_existing(&profile.folder)
            .err()
            .map(|e| format!("{e:#}"))
    };
    ProfileStatus {
        profile: profile.clone(),
        available: error.is_none(),
        error,
        active: state
            .active
            .as_ref()
            .is_some_and(|r| r.target.id == profile.id),
        startup_default: state.config.default_profile_id.as_deref() == Some(&profile.id),
    }
}

fn view_only(window: &WindowState) -> WindowState {
    WindowGeometry::default().with_view(window.clone())
}
