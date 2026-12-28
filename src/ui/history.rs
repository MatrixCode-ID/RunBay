//! The Action History flyout: runs of every app, newest first, with filters.

use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{Controller, convert};
use crate::data::{LoadedApp, RunStatus, Source};
use crate::ipc::tools::all_runs;
use crate::{HistoryBridge, HistoryRow};

/// An app id, its name, and its actions as `(id, name)`.
type AppInfo = (String, String, Vec<(String, String)>);

/// How many entries the flyout shows at most.
const MAX_ROWS: usize = 500;

impl Controller {
    pub(super) fn toggle_history(&self) {
        let ui = self.ui();
        let open = !ui.get_history_open();
        ui.set_history_open(open);
        if open {
            let g = ui.global::<HistoryBridge>();
            g.set_app_filter(0);
            g.set_action_filter(0);
            g.set_status_filter(0);
            g.set_source_filter(0);
            self.refresh_history();
        }
    }

    /// Rebuilds the flyout rows (when it is open).
    pub(super) fn refresh_history(&self) {
        let ui = self.ui();
        if !ui.get_history_open() {
            return;
        }
        let g = ui.global::<HistoryBridge>();
        let apps: Vec<AppInfo> = self
            .state
            .borrow()
            .apps
            .iter()
            .filter_map(|a| match a {
                LoadedApp::Ok(app) => Some((
                    app.id.clone(),
                    app.name.clone(),
                    app.actions
                        .items
                        .iter()
                        .filter(|action| !action.single_use)
                        .map(|x| (x.id.clone(), x.name.clone()))
                        .collect(),
                )),
                _ => None,
            })
            .collect();
        let mut runs = all_runs(&self.runtime.borrow(), None);
        let mut action_names: Vec<_> = apps
            .iter()
            .flat_map(|(_, _, actions)| actions.iter().map(|(_, name)| (false, name.clone())))
            .chain(
                runs.iter()
                    .filter(|(record, _)| record.single_use)
                    .map(|(record, _)| {
                        (
                            true,
                            record
                                .action_name
                                .clone()
                                .unwrap_or_else(|| record.action_id.clone()),
                        )
                    }),
            )
            .collect();
        action_names.sort();
        action_names.dedup();
        let action_filter = {
            let mut state = self.state.borrow_mut();
            let selected = usize::try_from(g.get_action_filter() - 1)
                .ok()
                .and_then(|i| state.history_action_keys.get(i))
                .cloned();
            state.history_action_keys.clone_from(&action_names);
            selected.filter(|key| action_names.contains(key))
        };

        let mut app_filters = vec![SharedString::from("All apps")];
        app_filters.extend(apps.iter().map(|(_, n, _)| SharedString::from(n.as_str())));
        let mut action_filters = vec![SharedString::from("All actions")];
        action_filters.extend(action_names.iter().map(|(single_use, name)| {
            if *single_use {
                format!("{name} (single-use)").into()
            } else {
                name.as_str().into()
            }
        }));
        g.set_app_filters(ModelRc::new(VecModel::from(app_filters)));
        g.set_action_filters(ModelRc::new(VecModel::from(action_filters)));
        g.set_action_filter(
            action_filter
                .as_ref()
                .and_then(|key| action_names.iter().position(|n| n == key))
                .map_or(0, |index| index as i32 + 1),
        );

        let app_filter = usize::try_from(g.get_app_filter() - 1)
            .ok()
            .and_then(|i| apps.get(i))
            .map(|a| a.0.clone());
        let status_filter = match g.get_status_filter() {
            1 => Some(RunStatus::Running),
            2 => Some(RunStatus::Success),
            3 => Some(RunStatus::Failed),
            4 => Some(RunStatus::Stopped),
            _ => None,
        };
        let source_filter = match g.get_source_filter() {
            1 => Some(Source::Ui),
            2 => Some(Source::Mcp),
            3 => Some(Source::Cli),
            _ => None,
        };
        let displayed = self.state.borrow().displayed.clone();

        runs.retain(|(_, app)| app_filter.as_ref().is_none_or(|id| app == id));
        runs.sort_by(|a, b| b.0.start.cmp(&a.0.start).then(b.0.run_id.cmp(&a.0.run_id)));
        let rows: Vec<HistoryRow> =
            runs.iter()
                .filter_map(|(r, app_id)| {
                    let (_, app_name, actions) = apps.iter().find(|a| &a.0 == app_id)?;
                    let action_name = if r.single_use {
                        r.action_name.as_deref().unwrap_or(&r.action_id)
                    } else {
                        actions
                            .iter()
                            .find(|(id, _)| id == &r.action_id)
                            .map_or(r.action_id.as_str(), |(_, name)| name.as_str())
                    };
                    let keep = action_filter.as_ref().is_none_or(|(single, name)| {
                        *single == r.single_use && name == action_name
                    }) && status_filter.is_none_or(|f| f == r.status)
                        && source_filter.is_none_or(|f| f == r.source);
                    keep.then(|| {
                        let run = self.manager().find(&r.run_id);
                        let steps = match &run {
                            Some(run) => run.info().steps,
                            None => self.stored_steps(r, &self.store().history(app_id).log_path(r)),
                        };
                        HistoryRow {
                            run_id: r.run_id.clone().into(),
                            title: format!("{app_name} · {action_name}").into(),
                            status: r.status.as_str().into(),
                            busy: run.is_some_and(|run| run.info().is_busy()),
                            agent: r.agent.clone().unwrap_or_default().into(),
                            time: convert::time_label(&r.start).into(),
                            duration: r
                                .end
                                .map(|end| convert::duration_label(end - r.start))
                                .unwrap_or_default()
                                .into(),
                            selected: displayed.as_deref() == Some(r.run_id.as_str()),
                            single_use: r.single_use,
                            pipeline: r.pipeline,
                            steps: super::steps::summary(&steps).into(),
                        }
                    })
                })
                .take(MAX_ROWS)
                .collect();
        g.set_rows(ModelRc::new(VecModel::from(rows)));
    }

    pub(super) fn bind_history(self: &Rc<Self>) {
        let ui = self.ui();
        let g = ui.global::<HistoryBridge>();
        let weak = Rc::downgrade(self);
        g.on_filters_changed(move || {
            if let Some(c) = weak.upgrade() {
                c.refresh_history();
            }
        });
        let weak = Rc::downgrade(self);
        g.on_open_run(move |run_id| {
            if let Some(c) = weak.upgrade() {
                c.display(Some(run_id.to_string()));
                c.refresh_nav();
                c.refresh_history();
            }
        });
        let weak = Rc::downgrade(self);
        g.on_close(move || {
            if let Some(c) = weak.upgrade() {
                c.toggle_history();
            }
        });
    }
}
