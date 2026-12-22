# Microsoft Store distribution

- **Date:** 2026-12-23
- **Status:** discussion

## Context

RunBay is distributed as an unsigned `RunBay.exe` through GitHub Releases, with
`install.ps1` and its own updater. The user plans to list it in the Microsoft
Store as well. Requirements below were read from Microsoft Learn on 2026-12-23;
nothing has been packaged or tested yet.

## Package format

| | MSIX | EXE/MSI installer |
| --- | --- | --- |
| Signing | The Store signs the package | Own certificate from a trusted CA, on the installer and every PE file |
| Hosting | The Store | Own versioned HTTPS URL whose file never changes |
| Installer | None needed | A silent, offline installer must be created |
| Updates | The Store | RunBay's updater can stay; the Store URL is updated per release |
| Code changes | Several, listed below | Few |

Suggested: **MSIX**, full trust (`runFullTrust`), next to the GitHub release.

## Expected code changes for MSIX

Derived from the code and documentation; confirm each with a sideloaded
prototype.

1. **Default data folder.** `Store::default_root` uses `data/` next to the
   executable, which is read-only in a package. A packaged RunBay needs a default
   folder in a writable location that also survives uninstalling.
2. **Environment of actions.** `spawn_in_job` sets
   `DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE` so that children stay in the job.
   In a packaged RunBay this is expected to keep them in the package environment
   too, where new files under `AppData` and writes to HKCU are redirected to
   private storage: tools started by an action could write caches and settings
   that other programs cannot see and that uninstalling removes. Options: turn
   write virtualization off with the restricted capability
   `unvirtualizedResources` (needs approval), or let children leave the package
   environment while still tracking them in the job. This is the main risk and
   the first thing to prototype.
3. **RunBay's own state.** `HKCU\Software\RunBay` and `%LOCALAPPDATA%\RunBay` are
   subject to the same redirection. This affects uninstalling and sharing
   configuration with a GitHub installation.
4. **Updater.** Disable the GitHub check and executable replacement in a packaged
   RunBay; the Store updates it. Check what a Store update does to active runs.
5. **Load with Windows.** Replace the `Run` registry value with a
   `windows.startupTask` manifest extension.
6. **MCP command path.** The setup guide and agent registration use `current_exe()`,
   which contains the package version and changes on each update. Register an app
   execution alias and use it instead. Verify stdio through the alias with both
   MCP lifecycles.
7. **Coexistence.** The packaged and GitHub editions use the same pipe name. Decide
   whether they share an instance, and how a user moves from one to the other.

Detect the edition at runtime by package identity, so both use one executable.

## Packaging and release

- Add `AppxManifest.xml`, using the identity from Partner Center, and PNG logos
  generated from the existing SVG.
- Package version is `MAJOR.MINOR.PATCH.0`; the fourth part is reserved for the
  Store. Alpha and beta versions have no direct equivalent, so publish only final
  versions, or use package flights.
- Build with `makeappx`, sideload with a test certificate, and run the Windows App
  Certification Kit.
- Submit manually the first time. Later updates can use the Microsoft Store
  Developer CLI from the Release workflow; it needs a Microsoft Entra tenant
  associated with the Partner Center account.

## Store submission

- Developer account (free through <https://storedeveloper.microsoft.com>).
- Unique product name, reserved in Partner Center.
- Privacy policy URL: always required for Win32 products. It should cover local
  logs and history, the GitHub update check, and MCP access by agents.
- English description, category, age rating questionnaire, and at least one PNG
  screenshot of 1366 x 768 or larger (four or more recommended).
- Justification for each restricted capability, and certification notes with
  steps to create an app and run an action.
- Certification takes up to three business days.

## Suggested order

1. Open the account and reserve the name.
2. Prototype a sideloaded package to settle item 2.
3. Decide the open questions, then write the plan.

## Open questions

- Individual or company account? An individual account cannot be converted later.
- Is MSIX confirmed as the format?
- Where is the default data folder of the Store edition?
- Do the Store and GitHub editions share configuration when both are installed?
- Is the Store limited to final versions?
- Minimum Windows version? Excluding only selected folders and registry keys from
  virtualization requires Windows 11.

## References

- [Store policies](https://learn.microsoft.com/windows/apps/publish/store-policies)
- [MSIX package requirements](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/app-package-requirements)
- [MSI/EXE package requirements](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msi/app-package-requirements)
- [How packaged desktop apps run](https://learn.microsoft.com/windows/msix/desktop/desktop-to-uwp-behind-the-scenes)
- [Flexible virtualization](https://learn.microsoft.com/windows/msix/desktop/flexible-virtualization)
- [Store readiness checklist](https://learn.microsoft.com/windows/apps/publish/store-readiness-checklist)
