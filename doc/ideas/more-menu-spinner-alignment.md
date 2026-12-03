# Misaligned spinner in the More menu

- **Date:** 2026-10-25
- **Status:** planned
- **Type:** bug report

## Report

The user reported that the running-action spinner looks untidy inside the More
(overflow actions) menu. In the supplied screenshot, the spinner at the right of
an action row sits above the vertical center of its label and leading icon,
making the row look uneven.

The screenshot is user-provided evidence; the issue has not yet been reproduced
independently or traced to a cause. App and action names are omitted for privacy.

## Reproduction to verify

1. Use an app with enough actions for some to appear in the More menu.
2. Start an action listed in that menu.
3. Open More while the action is running and inspect the spinner alignment.

## Expected behavior

The spinner is vertically centered within its action row, aligned with the label
and leading icon, with consistent spacing from the label and menu edge.

## Decisions so far

- 2026-10-25: Record the bug for follow-up, as requested by the user. This report
  does not authorize implementation and does not claim a fix.

## Verification questions

- Does the alignment issue occur in Full, Compact, and Icon views, or only in
  the view shown in the screenshot?
- Does it vary with display scaling, menu width, or truncated action labels?

## Resulting plan

2026-12-03: The user added this issue to the
[focus plan](../../plan/executed/action-groups-single-use-and-agent-connection.md#8-reported-issues-in-scope).
2026-12-03 verification: RunBay `20261203-090804-check-1bc0` rendered the
More tree with an active action offscreen in Full, Compact, and Icon.
The spinner shares the label and leading icon's vertical center in all three.
