# App group navigator on Home

- **Date:** 2026-12-03
- **Status:** planned

## Context

Home already groups registered apps by their `group` field. With many apps, users
have to scroll through several groups to reach the one they want. The Group
Navigator adds direct selection and sequential navigation above the app list.
See the [current navigation specification](../specification.md#61-full).

## Decisions so far

- **2026-12-03** — Place one navigator row above the app list in Full Home.
  Use a Previous group button on the left, a dropdown in the middle, and a
  Next group button on the right. Users can jump directly to a group or step
  through groups without opening the menu.
- **2026-12-03** — Stretch the dropdown to fill the space between the two
  fixed-size buttons. Left-align the selected group name and pin the chevron to
  the dropdown's right edge next to Next group. Resizing the navigation pane
  changes the dropdown width while the side buttons keep their size. This keeps
  the chevron in a predictable place across group names and pane widths.
- **2026-12-03** — Include **All applications** so users can return to the full
  list. While the pointer is over the navigator, wheel up selects the previous
  group and wheel down selects the next group. Wheel input over the app list
  scrolls the list normally.
- **2026-12-03** — Put Find below the navigator and put expand/collapse controls
  on group headers, with a global expand/collapse control for groups. Keep the
  existing App Card layout and controls, including its More menu. Individual
  cards get no dropdown or expand chevron. Running/Failed tabs and a
  Compact/Expanded view selector are outside the Home design scope.
- **2026-12-03** — Add a description to both apps and actions so users can
  explain what each app or action does. Cover both descriptions and the Group
  Navigator in the same implementation plan.
- **2026-12-03** — Keep existing groups as roots and assign parents in the
  editor. List all group levels in tree order. Selecting a parent includes
  descendant apps. Apply the navigator to Full Home. Give the open popup
  control of wheel scrolling and apply global expand/collapse to the filtered
  list.
- **2026-12-03** — Use optional multiline descriptions in the App and Action
  editor, show them on hover, and expose them through MCP. Find also matches
  app descriptions. The user approved these surfaces so descriptions are
  available without changing the card layout.
- **2026-12-03** — Include the Settings layout update in the same execution
  plan. Group Action defaults into Running, History retention, and Single-use
  runs panels, and align the two switches in Startup & data.

## Dropdown interaction

| Input | Result |
| --- | --- |
| Click the dropdown | Open the group menu below the field. Show the current selection. |
| Select a menu entry | Close the menu, update the field label, and filter the app list. |
| Click Previous group or wheel up over the navigator | Select the previous menu entry. |
| Click Next group or wheel down over the navigator | Select the next menu entry. |
| Select All applications | Show apps from every group, including apps with no group. |
| Select a group | Show that group's apps. |
| Wheel over the app list | Scroll the list vertically and keep the selected group. |

The dropdown, buttons, and wheel update the same selected group. Previous and Next
follow menu order. The proposed order starts with **All applications** and wraps
at both ends. Next from the last entry selects **All applications**, and Previous
from **All applications** selects the last entry.

## Proposed details

- The revised Slint layout targets a 32 px navigator row and 8 px right padding
  for the dropdown chevron. The interactive mockup used a 36 px row. Reuse the
  shared Material 3 Expressive dropdown menu styling in specification §12,
  including its selected state and scrolling for long menus.
- Offer **Ungrouped** for apps with no group. **All applications** and
  **Ungrouped** are virtual choices and do not become app `group` values. The
  mockup shows an app count on each menu option.
- Show group headers under **All applications**. In a specific group, omit the
  header that repeats the selected group name. Expand/collapse operates on
  groups and leaves any running actions alone.
- Keep **Search apps…** visible below the navigator while the list scrolls.
  Match app names and descriptions within the selected group, or across
  every group when **All applications** is selected. Retain the query when
  the group changes. An empty query restores the selected group's regular
  list. Show an empty state if no apps
  match. `Ctrl+F` focuses Find, and `Esc` in the search field clears the query.
- The proposal persists the last selected group and the expand/collapse state
  of groups across restarts. The search query is session-only, and filtering
  does not permanently change which groups the user expanded or collapsed.

## Open questions

All questions for this scope were resolved on 2026-12-03. The execution plan
records the approved behavior and the implementation details.

## Plan

[Add the Home group navigator and descriptions, and refine Settings](../../plan/executed/app-group-navigator.md)
