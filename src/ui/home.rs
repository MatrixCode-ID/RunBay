//! Full Home group ordering, search, and expansion.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use slint::{Model, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::data::{Group, Groups, HomeGroup};
use crate::{AppRow, HomeRow};

#[derive(Default)]
pub(super) struct HomeView {
    pub selected: HomeGroup,
    pub collapsed: BTreeSet<String>,
    query: String,
    search_collapsed: BTreeSet<String>,
    options: Vec<HomeGroup>,
    branches: Vec<String>,
}

impl HomeView {
    pub fn forget_group(&mut self, id: &str) {
        self.collapsed.remove(id);
        self.search_collapsed.remove(id);
    }

    pub fn new(selected: HomeGroup, collapsed: BTreeSet<String>) -> Self {
        Self {
            selected,
            collapsed,
            ..Self::default()
        }
    }

    fn set_query(&mut self, query: &str) {
        self.query = query.trim().to_lowercase();
        if self.query.is_empty() {
            self.search_collapsed.clear();
        }
    }

    fn effective_collapsed(&mut self) -> &mut BTreeSet<String> {
        if self.query.is_empty() {
            &mut self.collapsed
        } else {
            &mut self.search_collapsed
        }
    }

    fn toggle(&mut self, id: &str) {
        let collapsed = self.effective_collapsed();
        if !collapsed.remove(id) {
            collapsed.insert(id.into());
        }
    }

    fn toggle_all(&mut self) {
        let branches = self.branches.clone();
        let collapsed = self.effective_collapsed();
        if branches.iter().any(|id| collapsed.contains(id)) {
            for id in branches {
                collapsed.remove(&id);
            }
        } else {
            collapsed.extend(branches);
        }
    }

    fn layout(&mut self, groups: &Groups, apps: &[AppRow]) -> HomeLayout {
        let mut fallback = Groups::default();
        let mut known: HashSet<_> = groups.groups.iter().map(|group| group.id.clone()).collect();
        let mut grouped: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut errors = Vec::new();
        for (index, app) in apps.iter().enumerate() {
            if !app.error.is_empty() {
                errors.push(index);
                continue;
            }
            let id = app.group_id.as_str();
            grouped.entry(id).or_default().push(index);
            if !id.is_empty() && known.insert(id.into()) {
                fallback.groups.push(Group {
                    id: id.into(),
                    name: id.into(),
                    parent_id: None,
                });
            }
        }
        let has_ungrouped = grouped.contains_key("");
        if has_ungrouped {
            fallback.groups.push(Group {
                id: String::new(),
                name: "Ungrouped".into(),
                parent_id: None,
            });
        }
        let mut tree = groups.preorder();
        tree.extend(fallback.preorder());
        let matches = |index: &usize| {
            let app = &apps[*index];
            self.query.is_empty()
                || app.name.to_lowercase().contains(&self.query)
                || app.description.to_lowercase().contains(&self.query)
        };

        // Collect subtree counts and matching branches from leaves to roots.
        let mut counts = HashMap::<&str, usize>::new();
        let mut matching = HashSet::new();
        for node in tree.iter().rev() {
            let id = node.group.id.as_str();
            let direct = grouped.get(id).map(Vec::as_slice).unwrap_or_default();
            let count = counts.entry(id).or_default();
            *count += direct.len();
            let count = *count;
            if direct.iter().any(matches) {
                matching.insert(id);
            }
            if let Some(parent) = node.parent {
                *counts.entry(parent).or_default() += count;
                if matching.contains(id) {
                    matching.insert(parent);
                }
            }
        }
        self.options = std::iter::once(HomeGroup::All)
            .chain(tree.iter().map(|node| {
                if node.group.id.is_empty() {
                    HomeGroup::Ungrouped
                } else {
                    HomeGroup::Named(node.group.id.clone())
                }
            }))
            .collect();
        let selected = self
            .options
            .iter()
            .position(|id| id == &self.selected)
            .unwrap_or(0);
        self.selected = self.options[selected].clone();
        let mut labels = vec!["All applications".into()];
        let mut option_counts = vec![apps.len() as i32];
        let mut indents = vec![0];
        for node in &tree {
            labels.push(node.group.name.as_str().into());
            option_counts.push(counts[node.group.id.as_str()] as i32);
            indents.push(node.depth as i32);
        }
        let scoped = match &self.selected {
            HomeGroup::All => &tree[..],
            _ => {
                let start = selected - 1;
                let depth = tree[start].depth;
                let end = tree[start + 1..]
                    .iter()
                    .position(|node| node.depth <= depth)
                    .map_or(tree.len(), |offset| start + 1 + offset);
                &tree[start..end]
            }
        };
        let mut rows = Vec::new();
        let mut branches = Vec::new();
        let mut hidden_below = None;
        let collapsed = if self.query.is_empty() {
            &self.collapsed
        } else {
            &self.search_collapsed
        };
        for (index, node) in scoped.iter().enumerate() {
            let id = node.group.id.as_str();
            if !self.query.is_empty() && !matching.contains(id) {
                continue;
            }
            let header = selected == 0 || index > 0;
            if header {
                branches.push(id.to_owned());
            }
            if hidden_below.is_some_and(|depth| node.depth > depth) {
                continue;
            }
            hidden_below = None;
            let depth = if selected == 0 {
                node.depth
            } else {
                node.depth - scoped[0].depth
            };
            if header {
                let expanded = !collapsed.contains(id);
                rows.push(HomeRow {
                    header: true,
                    group_id: id.into(),
                    label: node.group.name.as_str().into(),
                    depth: depth as i32,
                    expanded,
                    ..HomeRow::default()
                });
                if !expanded {
                    hidden_below = Some(node.depth);
                    continue;
                }
            }
            if let Some(direct) = grouped.get(id) {
                rows.extend(
                    direct
                        .iter()
                        .filter(|index| matches(index))
                        .map(|&index| app_row(index)),
                );
            }
        }
        if selected == 0 {
            rows.extend(errors.into_iter().filter(matches).map(app_row));
        }
        let all_expanded = branches.iter().all(|id| !collapsed.contains(id));
        self.branches = branches;
        HomeLayout {
            selected,
            labels,
            indents,
            option_counts,
            rows,
            all_expanded,
        }
    }
}

fn app_row(index: usize) -> HomeRow {
    HomeRow {
        app_index: index as i32,
        ..HomeRow::default()
    }
}

struct HomeLayout {
    selected: usize,
    labels: Vec<SharedString>,
    indents: Vec<i32>,
    option_counts: Vec<i32>,
    rows: Vec<HomeRow>,
    all_expanded: bool,
}

impl Controller {
    pub(super) fn refresh_home(&self) {
        let ui = self.ui();
        let apps: Vec<_> = ui.get_apps().iter().collect();
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let layout = state.home.layout(&state.groups, &apps);
        let has_branches = !state.home.branches.is_empty();
        if !ui
            .get_home_group_labels()
            .iter()
            .eq(layout.labels.iter().cloned())
        {
            ui.set_home_group_labels(ModelRc::new(VecModel::from(layout.labels)));
        }
        if !ui
            .get_home_group_indents()
            .iter()
            .eq(layout.indents.iter().copied())
        {
            ui.set_home_group_indents(ModelRc::new(VecModel::from(layout.indents)));
        }
        if !ui
            .get_home_group_counts()
            .iter()
            .eq(layout.option_counts.iter().copied())
        {
            ui.set_home_group_counts(ModelRc::new(VecModel::from(layout.option_counts)));
        }
        ui.set_home_group_index(layout.selected as i32);
        ui.set_home_has_branches(has_branches);
        ui.set_home_all_expanded(layout.all_expanded);
        let rows = ui.get_home_rows();
        if !rows.iter().eq(layout.rows.iter().cloned()) {
            ui.set_home_rows(ModelRc::new(VecModel::from(layout.rows)));
        }
    }

    pub(super) fn bind_home(self: &Rc<Self>) {
        let ui = self.ui();
        let weak = Rc::downgrade(self);
        ui.on_home_group_selected(move |index| {
            if let Some(c) = weak.upgrade() {
                let mut state = c.state.borrow_mut();
                if let Some(choice) = state.home.options.get(index as usize).cloned() {
                    state.home.selected = choice;
                    drop(state);
                    c.refresh_home();
                    c.save_window_state();
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_home_find(move |query| {
            if let Some(c) = weak.upgrade() {
                c.state.borrow_mut().home.set_query(&query);
                c.refresh_home();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_home_toggle_group(move |id| {
            if let Some(c) = weak.upgrade() {
                c.state.borrow_mut().home.toggle(&id);
                c.refresh_home_expansion();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_home_toggle_all(move || {
            if let Some(c) = weak.upgrade() {
                c.state.borrow_mut().home.toggle_all();
                c.refresh_home_expansion();
            }
        });
    }

    fn refresh_home_expansion(&self) {
        self.refresh_home();
        if self.state.borrow().home.query.is_empty() {
            self.save_window_state();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, group: &str, description: &str) -> AppRow {
        AppRow {
            name: name.into(),
            group_id: group.into(),
            description: description.into(),
            ..AppRow::default()
        }
    }

    fn app_names<'a>(layout: &HomeLayout, apps: &'a [AppRow]) -> Vec<&'a str> {
        layout
            .rows
            .iter()
            .filter(|row| !row.header)
            .map(|row| apps[row.app_index as usize].name.as_str())
            .collect()
    }

    #[test]
    fn layout_scopes_search_and_keeps_saved_and_temporary_expansion_independent() {
        let groups: Groups = serde_json::from_value(serde_json::json!({
            "groups": [
                {"id":"child","name":"Child","parentId":"parent"},
                {"id":"parent","name":"Parent"},
                {"id":"nested","name":"Nested","parentId":"child"},
                {"id":"all","name":"All applications"}
            ]
        }))
        .unwrap();
        let apps = [
            app("Parent app", "parent", ""),
            app("Plugin A", "nested", "first line\nRemote TOOL"),
            app("Plugin B", "nested", ""),
            app("Remote tool", "all", ""),
            app("Unknown", "missing", ""),
            app("Orphan", "", ""),
            AppRow {
                name: "Broken".into(),
                error: "Bad definition".into(),
                ..AppRow::default()
            },
        ];
        let mut view = HomeView::new(HomeGroup::Named("parent".into()), ["child".into()].into());
        let layout = view.layout(&groups, &apps);
        assert_eq!(
            layout
                .labels
                .iter()
                .map(SharedString::as_str)
                .collect::<Vec<_>>(),
            [
                "All applications",
                "Parent",
                "Child",
                "Nested",
                "All applications",
                "missing",
                "Ungrouped"
            ]
        );
        assert_eq!(layout.option_counts, [7, 3, 2, 2, 1, 1, 1]);
        assert_eq!(layout.indents, [0, 0, 1, 2, 0, 0, 0]);
        assert_eq!(app_names(&layout, &apps), ["Parent app"]);

        view.set_query("rEmOtE tOoL");
        let layout = view.layout(&groups, &apps);
        assert_eq!(app_names(&layout, &apps), ["Plugin A"]);
        assert_eq!(
            layout
                .rows
                .iter()
                .filter(|row| row.header)
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["Child", "Nested"]
        );
        view.toggle_all();
        assert!(app_names(&view.layout(&groups, &apps), &apps).is_empty());
        view.toggle_all();
        assert_eq!(app_names(&view.layout(&groups, &apps), &apps), ["Plugin A"]);

        view.selected = HomeGroup::All;
        assert_eq!(
            app_names(&view.layout(&groups, &apps), &apps),
            ["Plugin A", "Remote tool"]
        );
        view.selected = HomeGroup::Named("removed".into());
        view.set_query("");
        let layout = view.layout(&groups, &apps);
        assert_eq!(view.selected, HomeGroup::All);
        assert_eq!(
            app_names(&layout, &apps),
            ["Parent app", "Remote tool", "Unknown", "Orphan", "Broken"]
        );
        view.selected = HomeGroup::Ungrouped;
        assert_eq!(app_names(&view.layout(&groups, &apps), &apps), ["Orphan"]);
    }
}
