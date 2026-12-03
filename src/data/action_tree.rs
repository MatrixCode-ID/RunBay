//! Action folders, separators, visibility, and sibling ordering.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::ActionDef;

fn root() -> String {
    "/".into()
}

fn visible() -> bool {
    true
}

/// A tree entry's location, sibling order, and visibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPosition {
    /// Parent path for actions and separators, or the folder's own path.
    #[serde(default = "root")]
    pub path: String,
    /// Sibling order. Old files get an index based on their entry's file position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i32>,
    /// Whether this entry is shown on the card.
    #[serde(default = "visible")]
    pub visible: bool,
}

impl Default for ActionPosition {
    fn default() -> Self {
        Self {
            path: root(),
            index: None,
            visible: true,
        }
    }
}

/// A stable reference to a row in the current action tree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKey {
    /// A runnable action, addressed by its stable id.
    Action(String),
    /// A folder, addressed by its full path.
    Folder(String),
    /// A separator, addressed by parent and sibling index.
    Separator(String, i32),
}

/// Summary of the visibility of an entry and its descendants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// No visible actions.
    Hidden,
    /// Some but not all descendants are visible.
    Mixed,
    /// Every descendant is visible.
    Visible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[expect(
    clippy::large_enum_variant,
    reason = "Wire entries are transient and keep actions inline to avoid boxing each action during JSON conversion."
)]
enum WireEntry {
    Action(ActionDef),
    Folder(ActionPosition),
    Separator {
        path: String,
        #[serde(default)]
        index: Option<i32>,
    },
}

/// The contents of the `actions` array, with runnable actions kept distinct from folders
/// and separators in memory so the runner and history cannot use a structural entry.
#[derive(Debug, Clone, Default)]
pub struct ActionTree {
    /// Runnable actions, in file order.
    pub items: Vec<ActionDef>,
    /// Explicit folders. Implicit folders are resolved when building the tree.
    pub folders: BTreeMap<String, ActionPosition>,
    /// Separators, in file order.
    pub separators: Vec<ActionPosition>,
    /// Repairs applied while loading an older or hand-edited definition.
    pub warnings: Vec<String>,
}

impl PartialEq for ActionTree {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
            && self.folders == other.folders
            && self.separators == other.separators
    }
}

impl Serialize for ActionTree {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.items
            .iter()
            .cloned()
            .map(WireEntry::Action)
            .chain(self.folders.values().cloned().map(WireEntry::Folder))
            .chain(self.separators.iter().map(|entry| WireEntry::Separator {
                path: entry.path.clone(),
                index: entry.index,
            }))
            .collect::<Vec<_>>()
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ActionTree {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut tree = Self::default();
        let mut seen = BTreeSet::new();
        let mut files = BTreeMap::<String, Vec<(i32, usize, EntryKey, usize)>>::new();
        let mut folder_origins = BTreeMap::new();
        let entries = Vec::<serde_json::Value>::deserialize(deserializer)?;
        for (offset, mut value) in entries.into_iter().enumerate() {
            let object = value
                .as_object_mut()
                .ok_or_else(|| de::Error::custom("action entry must be an object"))?;
            object.entry("type").or_insert_with(|| "action".into());
            let entry = serde_json::from_value::<WireEntry>(value).map_err(de::Error::custom)?;
            let (position, action_id, separator_offset) = match entry {
                WireEntry::Action(action) => {
                    let id = action.id.clone();
                    tree.items.push(action);
                    (&mut tree.items.last_mut().unwrap().position, Some(id), 0)
                }
                WireEntry::Folder(mut folder) => {
                    if validate_path(&folder.path).is_err() || folder.path == "/" {
                        tree.warnings.push(format!(
                            "Invalid folder path {:?}; its contents use the root folder.",
                            folder.path
                        ));
                        continue;
                    }
                    if tree.folders.contains_key(&folder.path) {
                        tree.warnings
                            .push(format!("Duplicate folder definition {:?}.", folder.path));
                        continue;
                    }
                    folder.index.get_or_insert((offset as i32) * 10);
                    let key = EntryKey::Folder(folder.path.clone());
                    let container = parent(&folder.path);
                    record_folder_origins(&mut folder_origins, container, offset);
                    files.entry(container.into()).or_default().push((
                        folder.index.unwrap(),
                        offset,
                        key,
                        0,
                    ));
                    tree.folders.insert(folder.path.clone(), folder);
                    continue;
                }
                WireEntry::Separator { path, index } => {
                    let offset = tree.separators.len();
                    tree.separators.push(ActionPosition {
                        path,
                        index,
                        visible: true,
                    });
                    (tree.separators.last_mut().unwrap(), None, offset)
                }
            };
            if let Err(error) = validate_path(&position.path) {
                tree.warnings
                    .push(format!("{error}; using the root folder."));
                position.path = root();
            }
            let index = *position.index.get_or_insert((offset as i32) * 10);
            record_folder_origins(&mut folder_origins, &position.path, offset);
            // Separators with duplicate ids are disambiguated by their row offset during repair.
            let key = action_id.map_or_else(
                || EntryKey::Separator(position.path.clone(), index),
                EntryKey::Action,
            );
            files.entry(position.path.clone()).or_default().push((
                index,
                offset,
                key,
                separator_offset,
            ));
        }
        for (path, folder) in tree.all_folders() {
            if !tree.folders.contains_key(&path) {
                files.entry(parent(&path).into()).or_default().push((
                    folder.index.unwrap_or_default(),
                    folder_origins[&path],
                    EntryKey::Folder(path),
                    0,
                ));
            }
        }
        for (path, entries) in &mut files {
            seen.clear();
            if entries.iter().any(|(index, _, _, _)| !seen.insert(*index)) {
                tree.warnings.push(format!(
                    "Duplicate sibling index in {path}; using file order for ties."
                ));
                entries.sort_by_key(|(index, origin, _, _)| (*index, *origin));
                for (number, (_, _, key, offset)) in entries.iter().enumerate() {
                    let position = if matches!(key, EntryKey::Separator(..)) {
                        tree.separators.get_mut(*offset)
                    } else {
                        tree.position_mut(key)
                    };
                    if let Some(position) = position {
                        position.index = Some(number as i32 * 10);
                    }
                }
            }
        }
        Ok(tree)
    }
}

fn record_folder_origins(origins: &mut BTreeMap<String, usize>, mut path: &str, offset: usize) {
    while path != "/" {
        origins.entry(path.to_owned()).or_insert(offset);
        path = parent(path);
    }
}

/// Validates an absolute action folder path.
pub fn validate_path(path: &str) -> Result<(), String> {
    if path == "/" {
        return Ok(());
    }
    let Some(parts) = path.strip_prefix('/') else {
        return Err(format!("Path {path:?} must start with /"));
    };
    for part in parts.split('/') {
        if part.is_empty() || part.chars().count() > 64 {
            return Err(format!(
                "Each segment of {path:?} must contain 1–64 characters"
            ));
        }
        if part == "."
            || part == ".."
            || part.trim() != part
            || part.chars().any(|c| c == '\\' || c.is_ascii_control())
        {
            return Err(format!(
                "The segment {part:?} cannot contain a backslash or control character, start or end with whitespace, or be . or .."
            ));
        }
    }
    Ok(())
}

/// Returns the parent of an absolute action path.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(
        "/",
        |(prefix, _)| if prefix.is_empty() { "/" } else { prefix },
    )
}

/// Returns whether `path` is strictly inside `folder`.
pub fn inside(path: &str, folder: &str) -> bool {
    if folder == "/" {
        path != "/"
    } else {
        path.strip_prefix(folder)
            .is_some_and(|tail| tail.starts_with('/'))
    }
}

impl ActionTree {
    /// Creates a tree of root-level actions, preserving their order.
    pub fn from_actions(mut items: Vec<ActionDef>) -> Self {
        for (index, item) in items.iter_mut().enumerate() {
            item.position.index.get_or_insert(index as i32 * 10);
        }
        Self {
            items,
            ..Self::default()
        }
    }
    /// Folder definitions including ancestors implied by stored paths.
    pub fn all_folders(&self) -> BTreeMap<String, ActionPosition> {
        let mut folders = self.folders.clone();
        let children = self
            .items
            .iter()
            .map(|a| &a.position)
            .chain(self.separators.iter());
        for (path, index) in children.map(|row| (row.path.as_str(), row.index)).chain(
            self.folders
                .values()
                .map(|row| (parent(&row.path), row.index)),
        ) {
            let mut path = path;
            while path != "/" {
                folders
                    .entry(path.to_owned())
                    .or_insert_with(|| ActionPosition {
                        path: path.into(),
                        index,
                        visible: true,
                    });
                path = parent(path);
            }
        }
        folders
    }

    /// Sorted rows directly inside a folder, including separators and implicit folders.
    pub fn siblings(&self, path: &str) -> Vec<(i32, EntryKey)> {
        let mut entries: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, row)| row.position.path == path)
            .map(|(index, row)| {
                (
                    row.position.index.unwrap_or(index as i32 * 10),
                    EntryKey::Action(row.id.clone()),
                )
            })
            .chain(
                self.all_folders()
                    .into_values()
                    .filter(|row| parent(&row.path) == path)
                    .map(|row| (row.index.unwrap_or_default(), EntryKey::Folder(row.path))),
            )
            .chain(
                self.separators
                    .iter()
                    .filter(|row| row.path == path)
                    .map(|row| {
                        let index = row.index.unwrap_or_default();
                        (index, EntryKey::Separator(row.path.clone(), index))
                    }),
            )
            .collect();
        entries.sort_by_key(|(index, _)| *index);
        entries
    }

    /// Index after the last sibling.
    pub fn next_index(&self, path: &str) -> i32 {
        self.siblings(path)
            .last()
            .map_or(0, |(i, _)| i.saturating_add(10))
    }

    /// Rejects an index already owned by another sibling.
    pub fn check_index(&self, path: &str, index: i32, current: &EntryKey) -> Result<(), String> {
        if let Some((_, key)) = self
            .siblings(path)
            .into_iter()
            .find(|(i, key)| *i == index && key != current)
        {
            return Err(format!(
                "Index {index} in {path:?} is used by {}",
                self.name(&key)
            ));
        }
        Ok(())
    }

    /// Renumbers one sibling list in the supplied order.
    pub fn renumber(&mut self, keys: &[EntryKey]) {
        let mut positions = Vec::with_capacity(keys.len());
        let mut separators = BTreeMap::new();
        for (index, row) in self.separators.iter().enumerate() {
            separators.insert((row.path.clone(), row.index.unwrap_or_default()), index);
        }
        for (index, key) in keys.iter().enumerate() {
            let order = Some(index as i32 * 10);
            if let EntryKey::Separator(path, index) = key {
                if let Some(offset) = separators.get(&(path.clone(), *index)) {
                    positions.push((*offset, order));
                }
            } else if let Some(position) = self.position_mut(key) {
                position.index = order;
            }
        }
        for (offset, order) in positions {
            self.separators[offset].index = order;
        }
    }

    /// Returns the name shown for a row.
    pub fn name(&self, key: &EntryKey) -> String {
        match key {
            EntryKey::Action(id) => self
                .items
                .iter()
                .find(|a| a.id == *id)
                .map_or_else(|| id.clone(), |a| a.name.clone()),
            EntryKey::Folder(path) => path.rsplit('/').next().unwrap_or(path).to_owned(),
            EntryKey::Separator(..) => "Separator".into(),
        }
    }

    /// Mutably resolves a row's position, making an implicit folder explicit if necessary.
    pub fn position_mut(&mut self, key: &EntryKey) -> Option<&mut ActionPosition> {
        match key {
            EntryKey::Action(id) => self
                .items
                .iter_mut()
                .find(|a| a.id == *id)
                .map(|a| &mut a.position),
            EntryKey::Folder(path) => {
                if !self.folders.contains_key(path) {
                    let folder = self.all_folders().remove(path)?;
                    self.folders.insert(path.clone(), folder);
                }
                self.folders.get_mut(path)
            }
            EntryKey::Separator(path, index) => self
                .separators
                .iter_mut()
                .find(|row| row.path == *path && row.index == Some(*index)),
        }
    }

    /// Counts total and visible runnable descendants.
    pub fn counts(&self, folder: &str) -> (usize, usize) {
        let rows = self
            .items
            .iter()
            .filter(|a| a.position.path == folder || inside(&a.position.path, folder));
        rows.fold((0, 0), |(total, shown), a| {
            (total + 1, shown + usize::from(a.position.visible))
        })
    }

    fn descendant_visibility(&self, folder: &str) -> (usize, usize) {
        let folders = self.all_folders();
        let occupied: BTreeSet<&str> = folders
            .keys()
            .map(|path| parent(path))
            .chain(
                self.items
                    .iter()
                    .map(|action| action.position.path.as_str()),
            )
            .collect();
        let (mut total, mut shown) = self.counts(folder);
        for empty in folders
            .values()
            .filter(|entry| inside(&entry.path, folder) && !occupied.contains(entry.path.as_str()))
        {
            total += 1;
            shown += usize::from(empty.visible);
        }
        (total, shown)
    }

    /// Returns the eye state for a row.
    pub fn visibility(&self, key: &EntryKey) -> Visibility {
        let shown = match key {
            EntryKey::Folder(folder) => {
                let (total, shown) = self.descendant_visibility(folder);
                if shown != 0 && shown != total {
                    return Visibility::Mixed;
                }
                if total > 0 {
                    shown != 0
                } else {
                    self.all_folders()
                        .get(folder)
                        .is_some_and(|row| row.visible)
                }
            }
            EntryKey::Action(id) => self.items.iter().any(|a| a.id == *id && a.position.visible),
            EntryKey::Separator(..) => true,
        };
        if shown {
            Visibility::Visible
        } else {
            Visibility::Hidden
        }
    }

    /// Changes visibility for an action or a subtree and updates the flags of its ancestors.
    pub fn set_visible(&mut self, key: &EntryKey, shown: bool) {
        let mut ancestor = match key {
            EntryKey::Folder(folder) => {
                for row in self
                    .items
                    .iter_mut()
                    .map(|a| &mut a.position)
                    .chain(self.folders.values_mut())
                {
                    if row.path == *folder || inside(&row.path, folder) {
                        row.visible = shown;
                    }
                }
                if let Some(row) = self.position_mut(key) {
                    row.visible = shown;
                }
                parent(folder).to_owned()
            }
            EntryKey::Action(_) => {
                let Some(row) = self.position_mut(key) else {
                    return;
                };
                row.visible = shown;
                row.path.clone()
            }
            EntryKey::Separator(..) => return,
        };
        while ancestor != "/" {
            let (total, visible) = self.descendant_visibility(&ancestor);
            self.position_mut(&EntryKey::Folder(ancestor.clone()))
                .unwrap()
                .visible = total == visible && shown;
            ancestor = parent(&ancestor).into();
        }
    }

    /// Renames or reparents a folder, rewriting paths of every descendant.
    pub fn rename_folder(&mut self, path: &str, new_path: &str) -> Result<(), String> {
        validate_path(new_path)?;
        if path == new_path {
            return Ok(());
        }
        if new_path == "/" || inside(new_path, path) {
            return Err("A folder cannot be moved into itself or a descendant".into());
        }
        if self.all_folders().contains_key(new_path) {
            return Err(format!("Folder {new_path:?} already exists"));
        }
        let key = EntryKey::Folder(path.into());
        self.position_mut(&key)
            .ok_or_else(|| format!("Folder {path:?} does not exist"))?;
        for row in self
            .items
            .iter_mut()
            .map(|a| &mut a.position)
            .chain(self.separators.iter_mut())
            .chain(self.folders.values_mut())
        {
            if row.path == path || inside(&row.path, path) {
                row.path = format!("{new_path}{}", &row.path[path.len()..]);
            }
        }
        self.folders = std::mem::take(&mut self.folders)
            .into_values()
            .map(|row| (row.path.clone(), row))
            .collect();
        Ok(())
    }

    /// Moves a row before, after, or inside another row, and returns its resulting key.
    pub fn move_entry(
        &mut self,
        source: &EntryKey,
        target: &EntryKey,
        placement: &str,
    ) -> Result<EntryKey, String> {
        if source == target {
            return Ok(source.clone());
        }
        let source_position = self
            .position_mut(source)
            .ok_or("The dragged entry no longer exists")?
            .clone();
        let target_position = self
            .position_mut(target)
            .ok_or("The destination no longer exists")?
            .clone();
        let target_path = if let EntryKey::Folder(path) = target {
            if placement == "into" {
                path
            } else {
                parent(path)
            }
        } else {
            &target_position.path
        };
        let old_parent = match source {
            EntryKey::Folder(path) => parent(path),
            _ => &source_position.path,
        };
        let mut siblings: Vec<_> = self
            .siblings(target_path)
            .into_iter()
            .map(|(_, key)| key)
            .filter(|key| key != source)
            .collect();
        let insertion = if placement == "into" {
            siblings.len()
        } else {
            siblings
                .iter()
                .position(|key| key == target)
                .ok_or("The destination no longer exists")?
                + usize::from(placement == "after")
        };
        let next_index = self.next_index(target_path);
        let key = match source {
            EntryKey::Folder(path) => {
                let new_path = format!(
                    "{}/{}",
                    target_path.trim_end_matches('/'),
                    self.name(source)
                );
                self.rename_folder(path, &new_path)?;
                EntryKey::Folder(new_path)
            }
            EntryKey::Separator(..) => {
                let entry = self.position_mut(source).unwrap();
                entry.path = target_path.into();
                entry.index = Some(next_index);
                EntryKey::Separator(target_path.into(), next_index)
            }
            EntryKey::Action(_) => {
                self.position_mut(source).unwrap().path = target_path.into();
                source.clone()
            }
        };
        siblings.insert(insertion, key.clone());
        self.renumber(&siblings);
        if old_parent != target_path {
            let old_siblings: Vec<_> = self
                .siblings(old_parent)
                .into_iter()
                .map(|(_, key)| key)
                .collect();
            self.renumber(&old_siblings);
        }
        Ok(match key {
            EntryKey::Separator(path, _) => EntryKey::Separator(path, insertion as i32 * 10),
            _ => key,
        })
    }

    /// Removes a row and any descendants, returning the removed runnable actions.
    pub fn remove(&mut self, key: &EntryKey) -> Vec<ActionDef> {
        match key {
            EntryKey::Action(id) => self.items.extract_if(.., |a| a.id == *id).collect(),
            EntryKey::Folder(folder) => {
                let in_folder =
                    |row: &ActionPosition| row.path == *folder || inside(&row.path, folder);
                self.folders.retain(|_, row| !in_folder(row));
                self.separators.retain(|row| !in_folder(row));
                self.items
                    .extract_if(.., |a| in_folder(&a.position))
                    .collect()
            }
            EntryKey::Separator(path, index) => {
                self.separators
                    .retain(|row| row.path != *path || row.index != Some(*index));
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn empty_subfolders_contribute_to_the_parent_eye() {
        let mut tree: ActionTree = serde_json::from_value(json!([
            {"type":"folder","path":"/Parent","index":10},
            {"type":"folder","path":"/Parent/First","index":10},
            {"type":"folder","path":"/Parent/Second","index":20}
        ]))
        .unwrap();
        let parent = EntryKey::Folder("/Parent".into());
        let first = EntryKey::Folder("/Parent/First".into());
        let second = EntryKey::Folder("/Parent/Second".into());
        tree.set_visible(&first, false);
        assert_eq!(tree.visibility(&parent), Visibility::Mixed);
        tree.set_visible(&second, false);
        assert_eq!(tree.visibility(&parent), Visibility::Hidden);
        tree.set_visible(&parent, true);
        assert_eq!(tree.visibility(&first), Visibility::Visible);
        assert_eq!(tree.visibility(&second), Visibility::Visible);
    }

    #[test]
    fn inferred_folders_order_repair_and_paths_round_trip() {
        let mut tree: ActionTree = serde_json::from_value(json!([
            {"id":"build","name":"Build","kind":"build","retention":{"mode":"off"},"path":"bad","index":30},
            {"type":"separator","path":"/","index":30},
            {"id":"run","name":"Run","kind":"run","retention":{"mode":"off"},"path":"/Checks/nested"},
            {"type":"folder","path":"/checks","index":40}
        ])).unwrap();
        assert_eq!(tree.items[0].position.path, "/");
        assert_eq!(tree.warnings.len(), 2);
        assert!(tree.all_folders().contains_key("/Checks/nested"));
        assert!(tree.all_folders().contains_key("/checks"));
        let siblings = tree.siblings("/");
        assert_eq!(siblings[1].1, EntryKey::Action("build".into()));
        assert!(matches!(siblings[2].1, EntryKey::Separator(..)));
        let child = EntryKey::Action("run".into());
        let folder = EntryKey::Folder("/Checks".into());
        assert!(
            tree.move_entry(&folder, &EntryKey::Folder("/Checks/nested".into()), "into")
                .is_err()
        );
        tree.set_visible(&child, false);
        assert_eq!(tree.visibility(&folder), Visibility::Hidden);
        tree.set_visible(&folder, true);
        assert_eq!(tree.visibility(&child), Visibility::Visible);
        tree.rename_folder("/Checks", "/Testing").unwrap();
        assert_eq!(tree.items[1].position.path, "/Testing/nested");
        assert_eq!(tree.remove(&EntryKey::Folder("/Testing".into())).len(), 1);
        assert_eq!(
            serde_json::from_value::<ActionTree>(serde_json::to_value(&tree).unwrap()).unwrap(),
            tree
        );
        for path in [
            "Checks", "/a/", "//a", "/a/.", "/a/..", "/ a", "/a ", "/a\\b", "/a\n",
        ] {
            assert!(validate_path(path).is_err(), "{path:?}");
        }
        assert!(validate_path(&format!("/{}", "é".repeat(64))).is_ok());
        assert!(validate_path(&format!("/{}", "é".repeat(65))).is_err());
    }
}
