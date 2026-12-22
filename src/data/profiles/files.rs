//! Windows folder identity, selective publication, and confirmed deletion.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows::Win32::Storage::FileSystem::*;
use windows::core::HSTRING;

use super::{CopySelection, Deletion, Profile, ProfileSettings, Store};
use crate::data::atomic::{read_json, write_atomic};
use crate::data::{ActionDef, ActionTree, Groups, History, LoadedApp, Stage};

const REPARSE: u32 = FILE_ATTRIBUTE_REPARSE_POINT.0;

pub(super) fn same_name(a: &str, b: &str) -> bool {
    same_component(a.as_ref(), b.as_ref())
}

fn same_component(a: &OsStr, b: &OsStr) -> bool {
    let a: Vec<_> = a.encode_wide().collect();
    let b: Vec<_> = b.encode_wide().collect();
    // SAFETY: Windows receives two valid UTF-16 slices.
    unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
}

pub(super) fn contains(a: &Path, b: &Path) -> bool {
    let mut components = b.components();
    a.components().all(|p| {
        components
            .next()
            .is_some_and(|q| same_component(p.as_os_str(), q.as_os_str()))
    })
}

pub(super) fn overlap(a: &Path, b: &Path) -> bool {
    contains(a, b) || contains(b, a)
}

pub(super) fn identity(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Enter an absolute folder path.");
    let path = std::path::absolute(path)?;
    let mut suffix = Vec::new();
    for ancestor in path.ancestors() {
        match fs::canonicalize(ancestor) {
            Ok(mut root) => {
                for component in suffix.into_iter().rev() {
                    root.push(component);
                }
                return Ok(root);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let name = ancestor
                    .file_name()
                    .context("The drive or share is unavailable.")?;
                let text = name.to_string_lossy();
                ensure!(
                    !text.ends_with(['.', ' ']) && !text.contains(':'),
                    "Invalid Windows folder name."
                );
                suffix.push(name);
            }
            Err(e) => {
                return Err(e).with_context(|| format!("Cannot resolve {}", ancestor.display()));
            }
        }
    }
    unreachable!("absolute paths have a root")
}

pub(super) fn check_directory(path: &Path) -> Result<()> {
    fs::read_dir(path).with_context(|| format!("Cannot open {}", path.display()))?;
    Ok(())
}

pub(super) fn validate_identity(path: &Path) -> Result<()> {
    let resolved = identity(path)?;
    ensure!(
        contains(path, &resolved) && contains(&resolved, path),
        "The folder now resolves to a different directory. Locate it again in Profiles."
    );
    Ok(())
}

pub(super) fn validate_existing(path: &Path) -> Result<()> {
    check_directory(path)?;
    ensure!(
        recognizable(path)?,
        "No RunBay profile data found in {}. Use New folder to initialize it.",
        path.display()
    );
    Ok(())
}

fn recognizable(path: &Path) -> Result<bool> {
    for name in ["apps", "meta"] {
        let p = path.join(name);
        match fs::symlink_metadata(&p) {
            Ok(metadata) => ensure!(
                metadata.is_dir() && metadata.file_attributes() & REPARSE == 0,
                "{} must be a regular directory.",
                p.display()
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    for file in ["settings.json", "groups.json", "window-state.json"] {
        if path.join("meta").join(file).try_exists()? {
            return Ok(true);
        }
    }
    let apps = path.join("apps");
    if !apps.try_exists()? {
        return Ok(false);
    }
    let mut entries = fs::read_dir(apps)?.peekable();
    if entries.peek().is_none() {
        return Ok(path.join("meta").is_dir());
    }
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && ["app.json", "actions", "history"]
                .iter()
                .any(|name| entry.path().join(name).exists())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn optional_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if path.try_exists()? {
        read_json(path)
    } else {
        Ok(T::default())
    }
}

pub(super) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn restore_file(path: &Path, bytes: Option<Vec<u8>>) -> Result<()> {
    match bytes {
        Some(bytes) => write_atomic(path, &bytes),
        None => Ok(fs::remove_file(path)?),
    }
}

fn open_directory(path: &Path, delete: bool) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | if delete { DELETE.0 } else { 0 })
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .with_context(|| format!("Cannot pin directory {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & REPARSE == 0,
        "Directory {} is a reparse point or has been replaced.",
        path.display()
    );
    Ok(file)
}

fn file_identity(file: &File) -> Result<Deletion> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the File keeps this handle alive and the output structure is writable.
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)?;
    }
    Ok(Deletion {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    })
}

pub(super) fn deletion_identity(profile: &Profile) -> Result<Deletion> {
    if let Some(pending) = &profile.deletion {
        return Ok(pending.clone());
    }
    let file = open_directory(&profile.folder, false)?;
    file_identity(&file)
}

pub(super) struct Pinned {
    root: File,
    _ancestors: Vec<File>,
}

pub(super) fn pin_deletion(profile: &Profile, expected: &Deletion) -> Result<Option<Pinned>> {
    let path = &profile.folder;
    let mut parents: Vec<_> = path
        .ancestors()
        .skip(1)
        .filter(|p| p.parent().is_some())
        .collect();
    parents.reverse();
    let ancestors = parents
        .into_iter()
        .map(|p| open_directory(p, false))
        .collect::<Result<_>>()?;
    if profile.deletion.as_ref() == Some(expected) && !path.try_exists()? {
        return Ok(None);
    }
    let root = open_directory(path, true)?;
    ensure!(
        file_identity(&root)? == *expected,
        "The folder was replaced since confirmation. Its contents were preserved."
    );
    let canonical = identity(path)?;
    ensure!(
        contains(path, &canonical) && contains(&canonical, path),
        "The deletion path no longer resolves to the registered directory."
    );
    Ok(Some(Pinned {
        root,
        _ancestors: ancestors,
    }))
}

pub(super) fn delete_folder(path: &Path, pin: Pinned) -> Result<()> {
    // The parent chain and root are held without delete sharing. Rust's Windows
    // remove_dir_all walks directory handles without following reparse points.
    for item in fs::read_dir(path)? {
        let item = item?;
        if item.file_type()?.is_dir() {
            fs::remove_dir_all(item.path())?;
        } else if item.file_type()?.is_symlink()
            && item.metadata()?.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        {
            fs::remove_dir(item.path())?;
        } else {
            fs::remove_file(item.path())?;
        }
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this is the confirmed handle opened with DELETE access. Windows
    // removes the directory on close only if it is empty.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(pin.root.as_raw_handle()),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )?;
    }
    drop(pin);
    ensure!(
        !path.try_exists()?,
        "Windows has not finished deleting the folder."
    );
    Ok(())
}

pub(super) struct Publication {
    created: Vec<(PathBuf, bool)>,
    empty_dirs: Vec<PathBuf>,
    stage: Option<PathBuf>,
    pin: Option<File>,
}

impl Publication {
    pub(super) fn commit(mut self) {
        self.created.clear();
        self.empty_dirs.clear();
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        if let Some(stage) = &self.stage {
            let _ = fs::remove_dir_all(stage);
        }
        for (path, folder) in self.created.iter().rev() {
            if validate_identity(path).is_err() {
                continue;
            }
            let result = if *folder {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            if let Err(e) = result {
                log::warn!(
                    "cannot clean published profile entry {}: {e}",
                    path.display()
                );
            }
        }
        self.pin.take();
        for dir in self.empty_dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
}

pub(super) fn publish(
    root: &Path,
    source: Option<&(Store, CopySelection)>,
    validate: impl Fn(&Path) -> Result<PathBuf>,
) -> Result<Publication> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut publication = Publication {
        created: Vec::new(),
        empty_dirs: Vec::new(),
        stage: None,
        pin: None,
    };
    let mut missing = Vec::new();
    for p in root.ancestors() {
        if p.try_exists()? {
            break;
        }
        missing.push(p);
    }
    for p in missing.into_iter().rev() {
        fs::create_dir(p)?;
        publication.empty_dirs.push(p.to_owned());
    }
    let canonical = validate(root)?;
    ensure!(
        contains(root, &canonical) && contains(&canonical, root),
        "The destination changed while creating it."
    );
    publication.pin = Some(open_directory(root, false)?);
    ensure!(
        !recognizable(root)?,
        "The destination already contains RunBay data."
    );
    let stage = loop {
        let path = root.join(format!(
            ".runbay-stage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    publication.stage = Some(stage.clone());
    let target = Store::open(stage)?;
    crate::data::atomic::write_json(
        &target.meta_dir().join("settings.json"),
        &ProfileSettings::default(),
    )?;
    if let Some((store, selection)) = source {
        let _guard = store.app_mutation();
        copy(store, &target, *selection)?;
    }
    validate_existing(target.root())?;
    for name in ["meta", "apps"] {
        let staged = target.root().join(name);
        let dest = root.join(name);
        if dest.try_exists()? {
            let _pin = open_directory(&dest, false)?;
            for child in fs::read_dir(staged)? {
                let child = child?;
                publish_entry(
                    &child.path(),
                    &dest.join(child.file_name()),
                    &mut publication,
                )?;
            }
        } else {
            publish_entry(&staged, &dest, &mut publication)?;
        }
    }
    Ok(publication)
}

fn publish_entry(source: &Path, dest: &Path, publication: &mut Publication) -> Result<()> {
    let mut owned = Vec::new();
    staged_entries(source, dest, &mut owned)?;
    // SAFETY: the paths live through the call. MoveFileW fails rather than
    // replacing an existing entry.
    unsafe {
        MoveFileW(
            &HSTRING::from(source.as_os_str()),
            &HSTRING::from(dest.as_os_str()),
        )?;
    }
    publication.created.extend(owned);
    Ok(())
}

fn staged_entries(source: &Path, target: &Path, entries: &mut Vec<(PathBuf, bool)>) -> Result<()> {
    let folder = source.is_dir();
    entries.push((target.to_owned(), folder));
    if folder {
        for child in fs::read_dir(source)? {
            let child = child?;
            staged_entries(&child.path(), &target.join(child.file_name()), entries)?;
        }
    }
    Ok(())
}

fn copy(source: &Store, target: &Store, pick: CopySelection) -> Result<()> {
    validate_existing(source.root())?;
    if pick.settings {
        let settings: ProfileSettings = optional_json(&source.meta_dir().join("settings.json"))?;
        crate::data::atomic::write_json(&target.meta_dir().join("settings.json"), &settings)?;
    }
    if pick.groups {
        let groups: Groups = optional_json(&source.meta_dir().join("groups.json"))?;
        target.save_groups(&groups)?;
    }
    if !pick.apps {
        return Ok(());
    }
    for loaded in source.load_apps() {
        let mut app = match loaded {
            LoadedApp::Ok(app) => app,
            LoadedApp::Errored { id, error } => {
                anyhow::bail!("Cannot copy invalid app {id}: {error}")
            }
        };
        let old = source.app_dir(&app.id);
        let new = target.app_dir(&app.id);
        if !pick.groups {
            app.group.clear();
        }
        if !pick.icons {
            app.icon = None;
        }
        if let Some(icon) = &app.icon {
            copy_file(&old, &new, Path::new(icon))?;
        }
        let original = app.clone();
        if !pick.actions {
            app.actions = ActionTree::default();
        }
        app.actions.items.retain(|a| !a.single_use);
        for action in &mut app.actions.items {
            if !pick.scripts {
                action.script = None;
            }
            if !pick.icons {
                action.icon_file = None;
            }
            for file in [&action.script, &action.icon_file].into_iter().flatten() {
                copy_file(&old, &new, Path::new(file))?;
            }
            if !pick.scripts {
                remove_inline_steps(action);
            }
            for script in action.pipeline_steps().filter_map(|s| s.script.as_ref()) {
                copy_file(&old, &new, Path::new(script))?;
            }
        }
        target.save_app(&app)?;
        if pick.history {
            let history = source.history(&app.id);
            let mut records = history.read()?;
            let copied = target.history(&app.id);
            for record in &mut records {
                if !record.single_use && app.action(&record.action_id).is_none() {
                    record.archived = true;
                }
                if record.action_name.is_none() && app.action(&record.action_id).is_none() {
                    record.action_name = Some(
                        original
                            .action(&record.action_id)
                            .map_or_else(|| record.action_id.clone(), |a| a.name.clone()),
                    );
                }
                if !record.log.is_empty() && history.log_path(record).try_exists()? {
                    copy_file(history.dir(), copied.dir(), Path::new(&record.log))?;
                    let steps = History::steps_path(Path::new(&record.log));
                    if record.pipeline && history.dir().join(&steps).try_exists()? {
                        copy_file(history.dir(), copied.dir(), &steps)?;
                    }
                }
            }
            copied.write_all(&records)?;
        }
    }
    Ok(())
}

/// Drops the steps whose scripts are not copied, and groups left without steps.
fn remove_inline_steps(action: &mut ActionDef) {
    action.stages.retain_mut(|stage| match stage {
        Stage::Step(step) => step.script.is_none(),
        Stage::Parallel(group) => {
            group.parallel.retain(|step| step.script.is_none());
            !group.parallel.is_empty()
        }
    });
}

fn copy_file(source: &Path, target: &Path, relative: &Path) -> Result<()> {
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "Invalid profile file path {}.",
        relative.display()
    );
    let path = source.join(relative);
    for entry in path.ancestors().take_while(|p| *p != source) {
        ensure!(
            fs::symlink_metadata(entry)?.file_attributes() & REPARSE == 0,
            "Profile file uses a reparse point: {}",
            entry.display()
        );
    }
    ensure!(
        fs::symlink_metadata(source)?.file_attributes() & REPARSE == 0,
        "Profile data uses a reparse point: {}",
        source.display()
    );
    let root = identity(source)?;
    ensure!(
        contains(&root, &identity(&path)?),
        "Profile file points outside its app data: {}",
        path.display()
    );
    write_atomic(&target.join(relative), &fs::read(path)?)
}
