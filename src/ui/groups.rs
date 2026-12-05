//! App group choices and management in Full mode.

use std::collections::HashSet;
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::GroupBridge;
use crate::data::{Groups, HomeGroup};

pub(super) struct GroupOptions {
    pub ids: Vec<SharedString>,
    pub labels: Vec<SharedString>,
    pub indents: Vec<i32>,
}

impl GroupOptions {
    fn new(first: &str) -> Self {
        Self {
            ids: vec![SharedString::default()],
            labels: vec![first.into()],
            indents: vec![0],
        }
    }

    fn push(&mut self, id: &str, name: &str, depth: usize) {
        self.ids.push(id.into());
        self.labels.push(name.into());
        self.indents.push(depth as i32);
    }

    pub fn index_of(&self, id: &str) -> i32 {
        self.ids.iter().position(|item| item == id).unwrap_or(0) as i32
    }

    pub fn app_choices(groups: &Groups, current: &str) -> Self {
        let mut choices = Self::new("Ungrouped");
        for node in groups.preorder() {
            choices.push(&node.group.id, &node.group.name, node.depth);
        }
        if !current.is_empty() && choices.index_of(current) == 0 {
            choices.push(current, current, 0);
        }
        choices
    }
}

impl Controller {
    fn select_group_to_manage(&self, id: &str) {
        let ui = self.ui();
        let bridge = ui.global::<GroupBridge>();
        let groups = self.store().load_groups();
        let tree = groups.preorder();
        let selected = tree.iter().find(|node| node.group.id == id);
        let mut choices = GroupOptions::new("New group");
        let mut parents = GroupOptions::new("Top level");
        let mut excluded = HashSet::from([id]);
        for node in &tree {
            let group_id = node.group.id.as_str();
            choices.push(group_id, &node.group.name, node.depth);
            if group_id == id || node.parent.is_some_and(|parent| excluded.contains(parent)) {
                excluded.insert(group_id);
            } else {
                parents.push(group_id, &node.group.name, node.depth);
            }
        }
        let parent = selected.and_then(|node| node.parent).unwrap_or_default();
        let group_index = choices.index_of(id);
        let parent_index = parents.index_of(parent);
        bridge.set_group_labels(ModelRc::new(VecModel::from(choices.labels)));
        bridge.set_group_indents(ModelRc::new(VecModel::from(choices.indents)));
        bridge.set_group_ids(ModelRc::new(VecModel::from(choices.ids)));
        bridge.set_group_index(group_index);
        bridge.set_parent_labels(ModelRc::new(VecModel::from(parents.labels)));
        bridge.set_parent_indents(ModelRc::new(VecModel::from(parents.indents)));
        bridge.set_parent_ids(ModelRc::new(VecModel::from(parents.ids)));
        bridge.set_parent_index(parent_index);
        bridge.set_name(selected.map_or("", |node| node.group.name.as_str()).into());
        bridge.set_saved_name(bridge.get_name());
        bridge.set_delete_message(
            if let Some(parent) = tree.iter().find(|node| node.group.id == parent) {
                format!(
                    "Apps and direct subgroups will move to {}.",
                    parent.group.name
                )
                .into()
            } else {
                "Apps will become ungrouped. Direct subgroups will move to the top level.".into()
            },
        );
        bridge.set_error(SharedString::default());
    }

    pub(super) fn bind_groups(self: &Rc<Self>) {
        let ui = self.ui();
        let bridge = ui.global::<GroupBridge>();
        let weak = Rc::downgrade(self);
        bridge.on_open(move || {
            if let Some(c) = weak.upgrade() {
                let id = match &c.state.borrow().home.selected {
                    HomeGroup::Named(id) => id.clone(),
                    _ => String::new(),
                };
                c.select_group_to_manage(&id);
                c.ui().set_page("groups".into());
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_select(move |index| {
            if let Some(c) = weak.upgrade() {
                let ui = c.ui();
                let bridge = ui.global::<GroupBridge>();
                if let Some(id) = bridge.get_group_ids().row_data(index as usize) {
                    c.select_group_to_manage(&id);
                }
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_save(move || {
            if let Some(c) = weak.upgrade() {
                let ui = c.ui();
                let bridge = ui.global::<GroupBridge>();
                let id = bridge
                    .get_group_ids()
                    .row_data(bridge.get_group_index() as usize);
                let parent = bridge
                    .get_parent_ids()
                    .row_data(bridge.get_parent_index() as usize);
                if let (Some(id), Some(parent)) = (id, parent) {
                    let result = c.profile_data_operation().and_then(|_gate| {
                        c.store().save_group(
                            (!id.is_empty()).then_some(id.as_str()),
                            &bridge.get_name(),
                            &parent,
                        )
                    });
                    match result {
                        Ok(saved) => {
                            c.reload_apps();
                            c.select_group_to_manage(&saved);
                            c.snackbar("Group saved.".into());
                        }
                        Err(error) => bridge.set_error(format!("{error:#}").into()),
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_remove(move || {
            if let Some(c) = weak.upgrade() {
                let ui = c.ui();
                let bridge = ui.global::<GroupBridge>();
                let id = bridge
                    .get_group_ids()
                    .row_data(bridge.get_group_index() as usize);
                if let Some(id) = id.filter(|id| !id.is_empty()) {
                    let result = c
                        .profile_data_operation()
                        .and_then(|_gate| c.store().remove_group(&id));
                    match result {
                        Ok(()) => {
                            c.state.borrow_mut().home.forget_group(&id);
                            c.reload_apps();
                            c.save_window_state();
                            c.select_group_to_manage("");
                            c.snackbar("Group deleted.".into());
                        }
                        Err(error) => bridge.set_error(format!("{error:#}").into()),
                    }
                }
            }
        });
    }
}
