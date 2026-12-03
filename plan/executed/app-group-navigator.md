# Add the Home group navigator and descriptions, and refine Settings

- **Date:** 2026-12-03
- **Status:** Executed and verified on 2026-12-03.
- **Idea:** [App group navigator on Home](../../doc/ideas/app-group-navigator.md)

## Approved decisions

The user confirmed these decisions on 2026-12-03.

| Area | Decision |
| --- | --- |
| Scope | Add the Group Navigator, Find, and collapsible group tree to Full Home. Keep the existing App Card layout and action controls. |
| Group hierarchy | Existing groups are top-level groups. The editor can assign a parent to a group. The dropdown lists all levels in tree order. Selecting a parent includes its apps and its descendants' apps. |
| Navigation | The row contains fixed Previous and Next buttons and a stretching dropdown with its chevron next to Next. Wheel steps through groups while hovering over the closed navigator. While the popup is open, the wheel scrolls its list and does not change the selected group. |
| Expansion | Group headers expand and collapse their branches. The global control affects groups in the currently filtered list. |
| Descriptions | Apps and actions support optional multiline plain text in the editor. Show it on hover over the app name or action control, expose it through MCP, and let Find match app descriptions. |
| Action defaults | Follow the supplied layout with three vertically stacked panels for Running, History retention, and Single-use runs kept per app. |
| Startup & data | Align the Load with Windows and Use another data folder switches. |
| Execution | The user authorized execution of this updated plan in a new Codex chat. |

## Implementation

### Group data and editor

1. Extend `Group` in `src/data/model.rs` with an optional `parentId` in
   `meta/groups.json`. Keep the existing group IDs, `AppDef::group` references,
   and `Groups.groups` order. Old entries load as roots without a rewrite.
   Traverse the tree in preorder and keep siblings in their existing stored
   order. The same ordering drives Home headers, the menu, and Previous/Next.
2. Extend the App Editor group controls in `ui/pages.slint` and
   `src/ui/editor.rs`. Keep selection or creation of the app's group and offer
   a parent selector for that group. The selector offers a top-level choice
   and indented eligible groups. Reparent the group by ID so assigned apps and
   descendant groups follow it. Explain in the editor that changing the parent
   affects the whole group. Use the existing groups save flow and surface save
   failures through the editor's error feedback.
3. Prevent self-parenting and cycles in the editor and when validating a write.
   When reading a legacy or hand-edited file, treat groups with missing parents
   or with cyclic parent links as roots in the view. Keep apps with an unknown
   nonempty group ID visible in a root section labeled with that ID, matching
   the existing fallback label. Keep unloadable app definitions visible in the
   All view as error cards, with their existing error affordances.

### Full Home

1. In `src/ui/mod.rs`, derive a Full Home model with separate group headers and
   app rows. Keep existing app IDs and saved app order within each group. Keep
   the Compact and Icon lists and aggregate run status based on the unfiltered
   app model. Keep Full's existing same-group reorder behavior. Translate the
   visible drop target to its stable app ID and preserve the relative order of
   hidden apps. Refresh the Full view after app/group edits and run events.
2. In `ui/full.slint`, place the navigator and `Search apps…` above the scrolling
   list. Use a 32 px navigator row, fixed square Previous/Next controls, a
   stretching dropdown, a left-aligned eliding label, and a right-aligned
   chevron with 8 px right padding. Use one rounded frame around Previous, the
   dropdown, and Next, with inset separators. Place an outlined global branch
   toggle beside the Find field and a search icon inside the field. Reuse the
   existing dropdown popup and Material 3 Expressive styling in specification §12. Apply indentation
   in the options list and show the number of apps each option covers.
3. Use **All applications** as the first option. Include **Ungrouped** for apps
   whose group is empty, after the named groups, when such apps exist. These
   options are view selections with their own identity. The dropdown, buttons,
   and wheel use one selected value. Next from the last entry wraps to All,
   and Previous from All wraps to the last entry. When All is the sole entry,
   disable Previous and Next. Scope wheel group switching to the navigator's
   hover area and suspend it for the lifetime of the open popup. Preserve normal
   vertical scrolling in the app list.
4. Show group headers in All. With a named group selected, show its apps and the
   subtree beneath it, omitting the header that repeats the selected name.
   Selecting Ungrouped shows apps with no group. Toggle expansion by stable
   group ID. With a search active, include ancestors of matching apps and reveal
   matching paths temporarily. Allow group controls to affect the filtered tree
   while searching, then restore the saved expansion state when the query clears.
   The global control collapses all branches in its current scope when all of
   them are expanded and expands them otherwise. Group selection, filtering,
   and collapse leave active runs and the selected output intact.
5. Match case-insensitive substrings in app names and app descriptions. All
   searches across apps, while a selected group searches its whole subtree.
   Keep the query when changing groups. `Ctrl+F` focuses Find on Full Home and
   `Esc` clears the focused search field. An empty query restores the normal
   scoped view. Show a clear empty state if there are no matches.
6. Extend `WindowState` and its save path in `src/ui/lifecycle.rs` with the
   selected group and collapsed group IDs. Default to All and expanded groups.
   Fall back to All if the saved selection is no longer available. Preserve
   action-folder state and window geometry in the same file. Keep Find text
   and search-time expansion changes in memory.

### App and action descriptions

1. Add optional `description` fields to `AppDef` and `ActionDef` in
   `src/data/model.rs`. Definitions without a description load as before.
   Treat whitespace-only input as unset, preserve internal line breaks, and
   omit unset descriptions in stored JSON. Initialize new and restored
   standard actions without a description. Keep existing values through edits,
   action moves, and undo.
2. Add a labeled multiline field under Name on the App and Action editor tabs.
   Wire it through the existing draft and save flow in `src/ui/editor.rs` and
   `ui/pages.slint`. Use the action field for executable action entries,
   including standard actions. Keep folder and separator fields as they are.
3. Carry optional descriptions into presentation rows via the existing
   conversion code. Attach the app description to the app-name hover area and
   append the action description to its existing tooltip text for direct and
   overflow controls. Apply this wherever those controls are shown, including
   Compact and Icon. Use wrapping and preserve existing name, disabled-state,
   and status cues. Keep card layout and drag hit targets as they are.
4. In `src/ipc/tools.rs` and `src/mcp/catalog.rs`, accept `description` on
   `create_app`, `update_app`, and the executable-action form of `set_action`.
   Omission preserves descriptions on updates. Explicit empty text or `null`
   clears the value. Reject other types. Return configured descriptions from
   `list_apps` and `get_app` for apps and their actions. Update schemas and
   help, including clearing semantics. Use the existing save and undo paths.

### Settings layout

1. Update the two category bodies in `ui/pages.slint`. Use the existing
   Settings shell, Back control, sidebar, scroll area, and automatic-save
   footer. Apply the reference layout using existing RunBay typography,
   spacing, and Light/Dark theme tokens. Treat the reference values and window
   dimensions as examples. This layout does not require the original image.
2. In **Action defaults**, put a tonal terminal icon beside the page heading
   and its existing explanation that defaults apply to newly created actions.
   Stack three full-width rounded, outlined panels with consistent insets.
   - **Running** is a single row. Put its icon, title, and `When the app is
     still running` hint on the leading side. Align the existing policy
     dropdown to the trailing side.
   - **History retention** starts with a tonal icon and a lightly tinted header.
     Under it, place Build, Run, Build + Run, and Custom in that order with thin
     inset dividers between rows. Put each action label and a short purpose hint
     on the leading side. Use one consistent trailing control column for the
     `Off / Last N / Forever` segmented control across all four rows. Put the
     count field and `runs` on a second line below the segmented control,
     aligned to its leading edge, when `Last N` is selected.
   - **Single-use runs kept per app** is its own outlined panel below History
     retention. Put the icon, label, and `Keep the newest 1–1000 runs` hint on
     the leading side and the numeric field on the trailing side.
3. In **Startup & data**, align the two switches on the same trailing edge
   at regular widths and center each switch vertically within its label row.
   Move `Choose folder` beneath the Data switch row within the Data section so
   its width cannot shift the switch. In the existing narrow layout, stack
   controls beneath their labels and align both switches to the same leading
   edge. Keep the folder hint and chooser in the Data section.
4. Retain the current bindings, auto-save, keyboard focus and scroll-to-focused
   behavior, policy choices, validation, and the Data switch/chooser's enabled
   and locked behavior. At narrow widths, place the Action defaults controls
   below their labels and allow text to wrap. Reuse existing controls and keep
   the style changes scoped to these two categories.

### Documentation and verification

- During implementation, update `doc/specification.md` for group data, Full
  navigation, editor, MCP behavior, and the two affected Settings categories.
  Record the user-facing changes in the active release note candidate.
- Cover old JSON, descriptions with line breaks, unset versus omitted MCP
  inputs, action-folder/separator compatibility, group parent validation, tree
  order, scoped Find, and saved selection and expansion with focused regression
  tests. Verify that a filtered reorder preserves hidden apps and that mode
  switching preserves independent Full and Compact/Icon lists.
- Check the Full layout at narrow and wide widths, long labels, wheel handling
  with the pointer over the navigator and list, a scrollable open dropdown,
  wraparound, nested collapse during runs, Find shortcuts, hover descriptions,
  and restart persistence. Use background/offscreen GUI checks for RunBay.
- Check Settings offscreen at regular and narrow widths in Light and Dark.
  Verify the three Action defaults panels, all four retention rows, count field
  visibility for each mode, consistent toggle alignment, and keyboard order.
  Exercise existing automatic saving, focus reveal, and the existing Data
  chooser's enabled and locked behavior.
- Run the build, test suite, and Clippy through the existing RunBay app actions
  with visible, verbose output. Report the action names or run IDs. Move this
  plan to `plan/executed/` when implementation and verification are complete.
