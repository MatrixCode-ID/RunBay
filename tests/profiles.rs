//! Profile transactions against disposable folders and injected persistence.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use runbay::data::profiles::{
    AddKind, CopySelection, Persistence, ProfileEdit, Profiles, StartupMode,
};
use runbay::data::{
    DataLocation, McpAccess, Mode, Settings, Source, Store, ThemePref, WindowState,
};
use runbay::ipc::host::{AgentUi, ConfirmRequest, Decision, Host, Undo};
use runbay::runner::{RunRequest, StartOutcome};
use serde_json::json;
use tempfile::TempDir;

#[derive(Clone, Default)]
struct Memory {
    values: Arc<Mutex<[Option<String>; 2]>>,
    fail: Arc<AtomicBool>,
}

impl Persistence for Memory {
    fn read(&self, backup: bool) -> Result<Option<String>> {
        Ok(self.values.lock().unwrap()[usize::from(backup)].clone())
    }

    fn write(&self, backup: bool, value: &str) -> Result<()> {
        if !backup && self.fail.load(Ordering::Relaxed) {
            bail!("injected Registry write failure");
        }
        self.values.lock().unwrap()[usize::from(backup)] = Some(value.into());
        Ok(())
    }
}

struct Fixture {
    folder: TempDir,
    persistence: Memory,
}

impl Fixture {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            persistence: Memory::default(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn open(&self) -> Arc<Profiles> {
        Profiles::open(
            Box::new(self.persistence.clone()),
            &self.path("legacy"),
            self.path("runtime"),
            self.path("RunBay.exe"),
        )
    }

    fn edit(&self, name: &str) -> ProfileEdit {
        ProfileEdit {
            name: name.into(),
            description: None,
            folder: self.path(name),
        }
    }
}

fn fixture_app(store: &Store, name: &str, script: &str) {
    let mut app = runbay::data::AppDef::new("shared", name, &Settings::default());
    store.write_script(&mut app, "build", script).unwrap();
    store.save_app(&app).unwrap();
}

fn contents(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn legacy_custom_migration_is_idempotent_and_globals_survive_switch() {
    let fixture = Fixture::new();
    let custom = Store::open(fixture.path("checkout")).unwrap();
    let legacy = fixture.path("legacy");
    Store::save_location(
        &legacy,
        &DataLocation {
            custom: true,
            path: Some(custom.root().to_owned()),
        },
    )
    .unwrap();
    let settings = Settings {
        theme: ThemePref::Dark,
        mcp_access: McpAccess::Unrestricted,
        single_use_history: 71,
        ..Settings::default()
    };
    custom.save_settings(&settings).unwrap();
    custom
        .save_window_state(&WindowState {
            mode: Mode::Compact,
            ..Default::default()
        })
        .unwrap();
    let profiles = fixture.open();
    assert!(profiles.error().is_none(), "{:?}", profiles.error());
    assert_eq!(*profiles.current().settings.read().unwrap(), settings);
    assert_eq!(profiles.window_state().mode, Mode::Compact);
    let original = fixture.persistence.read(false).unwrap();
    let reopened = fixture.open();
    assert_eq!(reopened.list().len(), 1);
    assert_eq!(fixture.persistence.read(false).unwrap(), original);

    let second = Store::open(fixture.path("other")).unwrap();
    second
        .save_settings(&Settings {
            single_use_history: 13,
            theme: ThemePref::Light,
            ..Default::default()
        })
        .unwrap();
    let added = reopened
        .add(fixture.edit("other"), AddKind::Existing)
        .unwrap();
    let target = reopened.capture(Some(&added.profile.id)).unwrap();
    reopened.transition(&target, None, false, false).unwrap();
    let active = reopened.current();
    assert_eq!(active.settings.read().unwrap().theme, ThemePref::Dark);
    assert_eq!(active.settings.read().unwrap().single_use_history, 13);
    assert_eq!(
        active.settings.read().unwrap().mcp_access,
        McpAccess::Unrestricted
    );
    assert_eq!(reopened.window_state().mode, Mode::Compact);
    assert_eq!(fixture.open().current().target.id, added.profile.id);
    reopened
        .set_startup(StartupMode::Default, Some("default"))
        .unwrap();
    assert_eq!(fixture.open().current().target.id, "default");
}

#[test]
fn startup_errors_and_backup_recovery_preserve_configuration() {
    let fixture = Fixture::new();
    let missing = fixture.path("missing");
    Store::save_location(
        &fixture.path("legacy"),
        &DataLocation {
            custom: true,
            path: Some(missing.clone()),
        },
    )
    .unwrap();
    let profiles = fixture.open();
    assert!(profiles.error().is_some());
    assert!(fixture.persistence.read(false).unwrap().is_none());
    assert!(!missing.exists());
    assert!(!profiles.list()[0].available);

    let old = Store::open(&missing).unwrap();
    std::fs::write(old.meta_dir().join("settings.json"), "not JSON").unwrap();
    assert!(fixture.open().error().is_some());
    assert_eq!(contents(&old.meta_dir().join("settings.json")), "not JSON");
    old.save_settings(&Settings::default()).unwrap();
    let profiles = fixture.open();
    assert!(profiles.error().is_none());
    profiles.add(fixture.edit("added"), AddKind::New).unwrap();
    fixture
        .persistence
        .write(false, "invalid registry JSON")
        .unwrap();
    let recovery = fixture.open();
    assert!(recovery.can_restore());
    assert!(recovery.error().is_some());
    assert_eq!(
        fixture.persistence.read(false).unwrap().unwrap(),
        "invalid registry JSON"
    );
    recovery.restore().unwrap();
    let target = recovery.capture(None).unwrap();
    recovery.transition(&target, None, false, false).unwrap();
    assert!(recovery.error().is_none());
    assert_eq!(recovery.list().len(), 1);
    assert!(fixture.path("added/apps").is_dir());
}

#[test]
fn selective_copy_keeps_history_and_rolls_back_failed_publication() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let source = profiles.current();
    fixture_app(&source.store, "Source app", "Write-Output 'source'");
    let history = source.store.history("shared");
    let mut record: runbay::data::RunRecord = serde_json::from_value(json!({
        "runId":"20261204-100000-build-1111","actionId":"build", "actionName":"Build",
        "status":"success", "start":"2026-12-04T10:00:00+07:00",
        "log":"2026-12/20261204-100000-build-1111.log"
    }))
    .unwrap();
    history.append(&record).unwrap();
    let log = history.log_path(&record);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "source history").unwrap();
    let dest = fixture.path("copy");
    std::fs::create_dir_all(dest.join(".git")).unwrap();
    std::fs::write(dest.join(".git/fixture"), "repository sentinel").unwrap();
    let invalid = CopySelection {
        apps: false,
        ..CopySelection::default()
    };
    assert!(
        profiles
            .add(fixture.edit("copy"), AddKind::Copy("default", invalid))
            .is_err()
    );
    let pick = CopySelection {
        actions: false,
        scripts: false,
        groups: false,
        icons: false,
        history: true,
        ..CopySelection::default()
    };
    fixture.persistence.fail.store(true, Ordering::Relaxed);
    assert!(
        profiles
            .add(fixture.edit("copy"), AddKind::Copy("default", pick))
            .is_err()
    );
    assert_eq!(profiles.list().len(), 1);
    assert!(!dest.join("meta").exists());
    assert!(!dest.join("apps").exists());
    assert_eq!(contents(&dest.join(".git/fixture")), "repository sentinel");
    fixture.persistence.fail.store(false, Ordering::Relaxed);
    let copied = profiles
        .add(fixture.edit("copy"), AddKind::Copy("default", pick))
        .unwrap();
    assert!(!copied.active);
    let target = profiles.capture(Some(&copied.profile.id)).unwrap();
    profiles.transition(&target, None, false, false).unwrap();
    let current = profiles.current();
    let runbay::data::LoadedApp::Ok(app) = current.store.load_app("shared") else {
        panic!("missing app")
    };
    assert!(app.actions.items.is_empty());
    record.archived = true;
    assert_eq!(
        current.store.history("shared").read().unwrap(),
        std::slice::from_ref(&record)
    );
    assert_eq!(
        contents(&current.store.history("shared").log_path(&record)),
        "source history"
    );
    assert_eq!(contents(&log), "source history");
}

#[test]
fn confirmed_removal_guards_identity_and_leaves_parent_and_siblings() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let id = profiles
        .add(fixture.edit("delete-me"), AddKind::New)
        .unwrap()
        .profile
        .id;
    let folder = fixture.path("delete-me");
    std::fs::create_dir(folder.join(".git")).unwrap();
    std::fs::write(folder.join(".git/sentinel"), "git").unwrap();
    std::fs::write(folder.join("extra"), "other file").unwrap();
    std::fs::write(fixture.path("sibling"), "sibling").unwrap();
    assert!(
        profiles
            .add(fixture.edit("DELETE-ME"), AddKind::Existing)
            .is_err()
    );
    assert!(
        profiles
            .add(
                ProfileEdit {
                    name: "nested".into(),
                    description: None,
                    folder: folder.join("nested")
                },
                AddKind::New
            )
            .is_err()
    );
    assert!(
        profiles
            .removal(&profiles.capture(None).unwrap(), true)
            .is_err()
    );
    profiles
        .set_startup(StartupMode::Default, Some(&id))
        .unwrap();
    let target = profiles.capture(Some(&id)).unwrap();
    assert!(profiles.removal(&target, false).is_err());
    profiles.set_startup(StartupMode::Last, None).unwrap();

    let (_, identity) = profiles.removal(&target, true).unwrap();
    let preserved = fixture.path("original");
    std::fs::rename(&folder, &preserved).unwrap();
    let replacement = Store::open(&folder).unwrap();
    std::fs::write(replacement.root().join("untouched"), "replacement").unwrap();
    assert!(profiles.remove(&target, identity).is_err());
    assert_eq!(contents(&folder.join("untouched")), "replacement");
    std::fs::rename(&folder, fixture.path("replacement")).unwrap();
    std::fs::rename(&preserved, &folder).unwrap();

    let (_, identity) = profiles.removal(&target, true).unwrap();
    profiles.remove(&target, identity).unwrap();
    assert!(!folder.exists());
    assert_eq!(contents(&fixture.path("sibling")), "sibling");
    assert!(fixture.path("replacement/untouched").exists());
    let id = profiles
        .add(fixture.edit("keep-me"), AddKind::New)
        .unwrap()
        .profile
        .id;
    let target = profiles.capture(Some(&id)).unwrap();
    profiles.remove(&target, None).unwrap();
    assert!(fixture.path("keep-me/apps").is_dir());
}

#[test]
fn switch_preflights_and_explicit_stop_preserves_original_run() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let first = profiles.current();
    fixture_app(
        &first.store,
        "Original",
        "Write-Output 'starting'; Start-Sleep -Seconds 20",
    );
    let other = profiles.add(fixture.edit("other"), AddKind::New).unwrap();
    let target = profiles.capture(Some(&other.profile.id)).unwrap();
    let started = first
        .manager
        .start(RunRequest {
            app_id: "shared".into(),
            action_id: "build".into(),
            source: Source::Ui,
            agent: None,
            decision: None,
            override_rule: false,
            single_use: false,
        })
        .unwrap();
    let StartOutcome::Started(run) = started else {
        panic!("did not start")
    };
    assert!(profiles.transition(&target, None, false, false).is_err());
    assert!(!run.is_done());
    let broken = fixture.path("other/meta/settings.json");
    std::fs::write(&broken, "broken JSON").unwrap();
    assert!(profiles.transition(&target, None, false, true).is_err());
    assert!(!run.is_done());
    std::fs::remove_file(&broken).unwrap();
    let reservation = profiles.reserve().unwrap();
    assert!(profiles.operation().is_err());
    let gate = profiles.reserved_operation(&reservation).unwrap();
    profiles.transition(&target, None, false, true).unwrap();
    drop(gate);
    drop(reservation);
    assert!(run.wait(Duration::from_secs(1)));
    assert_eq!(run.info().status, runbay::data::RunStatus::Stopped);
    assert!(!profiles.is_current(&first.target));
    assert!(profiles.validate_target(&target).is_err());
    assert_eq!(profiles.current().target.id, other.profile.id);
}

#[derive(Default)]
struct TestAgent {
    confirmations: Mutex<Vec<ConfirmRequest>>,
    action: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl AgentUi for TestAgent {
    fn confirm(&self, request: ConfirmRequest) -> Decision {
        let single = request.single_only;
        self.confirmations.lock().unwrap().push(request);
        if let Some(action) = self.action.lock().unwrap().take() {
            action();
        }
        if single {
            Decision::Deny
        } else {
            Decision::AllowAll
        }
    }

    fn agents_changed(&self, _agents: Vec<String>) {}
    fn changed(&self, _agent: &str, _description: String, _undo: Option<Undo>) {}
}

#[test]
fn mcp_routes_equal_app_ids_and_confirmations_without_retargeting() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let first = profiles.current();
    fixture_app(&first.store, "Original", "Write-Output 'original'");
    let extra = Store::open(fixture.path("second")).unwrap();
    fixture_app(&extra, "Second", "Write-Output 'second'");
    let agent = Arc::new(TestAgent::default());
    let host = Host::with_profiles(profiles.clone(), agent.clone());
    host.register_session("one".into(), "Agent".into());
    let call = |name, args| host.execute_call("one", name, args, &mut |_, _| {});
    let added = call(
        "add_profile",
        json!({"name":"second","folder":extra.root(),"mode":"existing"}),
    )
    .unwrap();
    let second_id = added["id"].as_str().unwrap();
    assert_eq!(
        call("get_app", json!({"app_id":"shared"})).unwrap()["name"],
        "Original"
    );
    assert_eq!(
        call("get_app", json!({"app_id":"shared","profile_id":second_id})).unwrap()["name"],
        "Second"
    );
    call(
        "update_app",
        json!({"app_id":"shared","profile_id":second_id,"description":"Inactive edit"}),
    )
    .unwrap();
    assert!(
        call(
            "run_action",
            json!({"app_id":"shared","action_id":"build","profile_id":second_id})
        )
        .unwrap_err()
        .to_string()
        .contains("Activate")
    );
    assert_eq!(agent.confirmations.lock().unwrap().len(), 1);
    call("activate_profile", json!({"profile_id":second_id})).unwrap();
    assert_eq!(
        call("get_app", json!({"app_id":"shared"})).unwrap()["description"],
        "Inactive edit"
    );
    call(
        "update_settings",
        json!({"profile_id":"default","theme":"dark","single_use_history":99}),
    )
    .unwrap();
    let effective = call("get_settings", json!({})).unwrap();
    assert_eq!(effective["theme"], "dark");
    assert_eq!(effective["profile_id"], second_id);
    assert_eq!(effective["singleUseHistory"], 50);
    assert_eq!(agent.confirmations.lock().unwrap().len(), 1);
    assert!(
        call(
            "delete_profile",
            json!({"profile_id":"default","delete_folder":true})
        )
        .unwrap_err()
        .to_string()
        .contains("denied")
    );
    let confirms = agent.confirmations.lock().unwrap();
    assert_eq!(confirms.len(), 2);
    assert!(confirms[1].operation.contains(".git"));
    drop(confirms);

    let second_agent = Arc::new(TestAgent::default());
    let second_host = Host::with_profiles(profiles.clone(), second_agent.clone());
    second_host.register_session("two".into(), "Agent Two".into());
    let service = profiles.clone();
    *second_agent.action.lock().unwrap() = Some(Box::new(move || {
        let target = service.capture(Some("default")).unwrap();
        service.transition(&target, None, false, false).unwrap();
    }));
    let result = second_host.execute_call(
        "two",
        "update_app",
        json!({"app_id":"shared","name":"Wrong target"}),
        &mut |_, _| {},
    );
    assert!(result.unwrap_err().to_string().contains("changed"));
    assert_eq!(
        call("get_app", json!({"app_id":"shared"})).unwrap()["name"],
        "Original"
    );
    assert_eq!(
        call("get_app", json!({"app_id":"shared","profile_id":second_id})).unwrap()["name"],
        "Second"
    );
}

#[test]
fn registry_adapter_round_trips_in_an_isolated_subkey() {
    use runbay::platform::profile_registry::Registry;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
    use windows::core::HSTRING;

    struct Clean(HSTRING);
    impl Drop for Clean {
        fn drop(&mut self) {
            // SAFETY: the key was generated for this test and is under HKCU.
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &self.0);
            }
        }
    }

    let key = format!(
        r"Software\RunBay-Test-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    );
    let _cleanup = Clean(HSTRING::from(&key));
    let registry = Registry::new(&key);
    assert!(registry.read(false).unwrap().is_none());
    registry.write(false, r#"{"schemaVersion":1}"#).unwrap();
    registry.write(true, r#"{"previous":true}"#).unwrap();
    assert_eq!(
        registry.read(false).unwrap().as_deref(),
        Some(r#"{"schemaVersion":1}"#)
    );
    assert_eq!(
        registry.read(true).unwrap().as_deref(),
        Some(r#"{"previous":true}"#)
    );
}

#[test]
fn reload_and_repoint_reread_external_files_without_moving_old_data() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let original = profiles.current();
    fixture_app(&original.store, "Old app", "Write-Output 'old'");
    let target = profiles.capture(None).unwrap();
    fixture_app(&original.store, "Updated app", "Write-Output 'updated'");
    original
        .store
        .save_settings(&Settings {
            theme: ThemePref::Light,
            single_use_history: 17,
            ..Default::default()
        })
        .unwrap();
    original
        .store
        .save_groups(&runbay::data::Groups {
            groups: vec![runbay::data::Group {
                id: "external".into(),
                name: "External".into(),
                parent_id: None,
            }],
        })
        .unwrap();
    profiles.transition(&target, None, true, false).unwrap();
    let current = profiles.current();
    assert!(!profiles.is_current(&original.target));
    assert_eq!(current.settings.read().unwrap().single_use_history, 17);
    assert_eq!(current.settings.read().unwrap().theme, ThemePref::System);
    assert_eq!(current.store.load_groups().groups[0].id, "external");
    let runbay::data::LoadedApp::Ok(app) = current.store.load_app("shared") else {
        panic!("reloaded app is missing");
    };
    assert_eq!(app.name, "Updated app");
    assert!(current.store.read_script(&app, "build").contains("updated"));

    let destination = Store::open(fixture.path("destination")).unwrap();
    fixture_app(&destination, "Repointed", "Write-Output 'repointed'");
    let target = profiles.capture(None).unwrap();
    let edit = ProfileEdit {
        name: "Renamed".into(),
        description: Some("Local description".into()),
        folder: destination.root().to_owned(),
    };
    fixture.persistence.fail.store(true, Ordering::Relaxed);
    assert!(
        profiles
            .transition(&target, Some(edit.clone()), false, false)
            .is_err()
    );
    assert_eq!(profiles.current().store.root(), original.store.root());
    assert_eq!(profiles.get("default").unwrap().profile.name, "Default");
    fixture.persistence.fail.store(false, Ordering::Relaxed);
    profiles
        .transition(&target, Some(edit), false, false)
        .unwrap();
    let current = profiles.current();
    assert_eq!(current.target.id, "default");
    assert_eq!(
        current.store.root(),
        std::fs::canonicalize(destination.root()).unwrap()
    );
    assert_eq!(profiles.get("default").unwrap().profile.name, "Renamed");
    assert!(original.store.app_dir("shared").join("app.json").exists());
}

#[test]
fn partial_deletion_retains_registration_and_retries_only_the_original_directory() {
    use std::os::windows::fs::OpenOptionsExt;

    let fixture = Fixture::new();
    let profiles = fixture.open();
    let p = profiles
        .add(fixture.edit("locked"), AddKind::New)
        .unwrap()
        .profile;
    let lock_path = p.folder.join("locked.txt");
    std::fs::write(&lock_path, "locked sentinel").unwrap();
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&lock_path)
        .unwrap();
    let target = profiles.capture(Some(&p.id)).unwrap();
    let (_, identity) = profiles.removal(&target, true).unwrap();
    assert!(profiles.remove(&target, identity).is_err());
    let state = profiles.get(&p.id).unwrap();
    assert!(state.profile.deletion.is_some());
    assert!(!state.available);
    assert_eq!(contents(&lock_path), "locked sentinel");
    drop(open);
    let (_, identity) = profiles.removal(&target, true).unwrap();
    profiles.remove(&target, identity).unwrap();
    assert!(!p.folder.exists());
}

#[test]
fn aliases_and_substituted_junctions_never_select_another_root_for_deletion() {
    fn junction(link: &Path, original: &Path) {
        let output = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(original)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let fixture = Fixture::new();
    let profiles = fixture.open();
    let intended = profiles
        .add(fixture.edit("intended"), AddKind::New)
        .unwrap()
        .profile;
    let safe = fixture.path("protected");
    std::fs::create_dir(&safe).unwrap();
    std::fs::write(safe.join("sentinel"), "must survive").unwrap();
    let alias = fixture.path("alias");
    junction(&alias, &fixture.path("intended"));
    let edit = ProfileEdit {
        name: "Alias".into(),
        description: None,
        folder: alias.clone(),
    };
    assert!(
        profiles
            .add(edit, AddKind::Existing)
            .unwrap_err()
            .to_string()
            .contains("overlaps")
    );
    std::fs::remove_dir(&alias).unwrap();

    let target = profiles.capture(Some(&intended.id)).unwrap();
    let (_, identity) = profiles.removal(&target, true).unwrap();
    let original = fixture.path("original");
    std::fs::rename(&intended.folder, &original).unwrap();
    junction(&fixture.path("intended"), &safe);
    assert!(profiles.remove(&target, identity).is_err());
    assert_eq!(contents(&safe.join("sentinel")), "must survive");
    std::fs::remove_dir(&intended.folder).unwrap();
    assert!(original.join("apps").is_dir());
}

#[test]
fn mcp_reads_colliding_run_ids_in_the_requested_profile() {
    let fixture = Fixture::new();
    let profiles = fixture.open();
    let first = profiles.current();
    let extra = Store::open(fixture.path("copy")).unwrap();
    let record: runbay::data::RunRecord = serde_json::from_value(json!({
        "runId":"20261204-100000-build-aaaa","actionId":"build","status":"success",
        "start":"2026-12-04T10:00:00+07:00","log":"2026-12/20261204-100000-build-aaaa.log"
    }))
    .unwrap();
    for (store, message) in [(&first.store, "original log"), (&extra, "copied log")] {
        fixture_app(store, "Same app", "Write-Output 'example'");
        let history = store.history("shared");
        history.append(&record).unwrap();
        let path = history.log_path(&record);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, message).unwrap();
    }
    let extra = profiles
        .add(fixture.edit("copy"), AddKind::Existing)
        .unwrap()
        .profile;
    let host = Host::with_profiles(profiles, Arc::new(TestAgent::default()));
    host.register_session("reader".into(), "Reader".into());
    for (profile, expected) in [(None, "original log"), (Some(extra.id), "copied log")] {
        let mut args = json!({"run_id":record.run_id});
        if let Some(profile) = profile {
            args["profile_id"] = json!(profile);
        }
        let got = host
            .execute_call("reader", "read_output", args, &mut |_, _| {})
            .unwrap();
        assert_eq!(got["lines"], json!([expected]));
    }
}
