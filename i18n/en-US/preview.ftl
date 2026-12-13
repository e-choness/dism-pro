# dismpro.exe's Preview drawer (TD-0009 A6.4). Source locale: en-US (ADR-0005).

## States.

preview-title = Review changes
preview-title-undo = Undo “{ $op }”
preview-planned-at = Planned at { $time }
preview-planning = Working out what would change…
preview-building = Counting { $count } changes…
preview-empty = Nothing to do: it's already the way you asked.
preview-checking = Checking that nothing changed since you reviewed…
preview-starting = Checking for changes, then starting…
preview-started = Applying “{ $op }”. Its progress is in Activity.
preview-stale-title = Things changed since you reviewed this
preview-review-again = Review again
preview-error-apply = Nothing was changed
preview-error-plan = Couldn't work out the changes

## Header, badges and rows.

preview-target = Target: { $target }
preview-total-free = { $bytes } to free
preview-total-items = { $count } items
preview-total-changes = { $count } changes
# $what is the undoable size, or the count when nothing is freed.
preview-badge-undoable = { $what } undoable
preview-badge-undoable-days = { $what } undoable for { $days } days
preview-badge-permanent = Some changes are permanent
preview-badge-all-permanent = Every change is permanent
preview-badge-restart = Restart required
preview-badge-no-restart = No restart needed
preview-rev-some-permanent = { $count } permanent
preview-restart = Restart
preview-group-detail = { $action } · { $count } items
preview-group-mixed = { $count } changes
# All changes' Undo column, beside badge-undoable and badge-permanent.
preview-undo-until = Undoable for a limited time
preview-undo-via = Undoable by a reverse step

## Tabs and table.

preview-tab-summary = Summary
preview-tab-changes = All changes ({ $count })
preview-col-action = Action
preview-col-object = Object
preview-col-size = Size
preview-col-size-tip = The item's own size. Items that share their data with others free less; the total at the top counts only what's really freed.
preview-col-undo = Undo
preview-col-group = Group
preview-filter = Filter changes
preview-filter-none = No changes match “{ $filter }”.
preview-sorted-ascending = Sorted ascending
preview-sorted-descending = Sorted descending
preview-copy-row = Copy

## Warnings, each shown only when it applies.

preview-warn-permanent = { $count } of these changes can't be undone
preview-warn-more-reasons = …and { $count } more reasons: see the Undo column.
# When a reason's ID isn't in the catalog (logged).
preview-reason-unknown = DISM Pro can't undo this change.
preview-warn-offline = These changes apply to { $target }, not to the Windows that's running.
preview-warn-restart = Windows needs a restart to finish { $count } of these changes. DISM Pro won't restart it for you.
preview-warn-hidden = { $count } of these were checked on the page but are hidden by its filter.
preview-warn-no-stop = This can't stop partway: Cancel waits for the current step to end.

## The command box.

preview-cli-label = Same action from the command line
preview-cli-copied = Command copied.
# A small label when an argument needed PowerShell's quoting.
preview-cli-shell = PowerShell
preview-cli-long = Longer than Command Prompt accepts ({ $max } characters): run it from PowerShell or a script.
preview-cli-too-long = Longer than Windows accepts for one command ({ $max } characters).

## The footer.

preview-apply = Apply
preview-apply-hold = Hold to apply
preview-apply-hold-tip = Hold until the bar fills to apply, or confirm by typing.
preview-confirm-typing = Confirm by typing instead
preview-confirm-label = Type { $count } to apply all { $count } changes
preview-confirm-label-permanent = { $permanent } of { $count } changes are permanent. Type { $count } to apply them all.
preview-confirm-apply = Apply { $count } changes
preview-confirm-mismatch = Type exactly { $count }.
preview-not-started = Not started.

## Why a plan went stale.

preview-stale-build = Windows was updated from build { $then } to build { $now }.
preview-stale-servicing = Windows servicing changed this installation's packages or features.
preview-stale-other-job = Another job changed this installation.
preview-stale-files = { $count } of the files in this plan changed.
preview-stale-gone = { $target } isn't available any more.

## Errors.

preview-error-journal = DISM Pro couldn't write its journal on { $volume }, so it didn't start.
# Never expected: it means a UI bug, and it's logged.
preview-error-approval = The confirmation didn't match this plan, so nothing was applied.
preview-error-unknown = { $name } isn't on { $target }.
preview-error-unsigned = { $inf } isn't signed, so it isn't in the plan.
preview-error-inbox = { $name } ships with Windows and can't be removed.
preview-error-boot-critical = { $name } is needed to start Windows, so it isn't in the plan.
preview-error-not-inf = { $path } isn't a driver (.inf) file.
preview-error-no-inf = { $folder } has no driver (.inf) files.
preview-error-io = Couldn't read { $path }.
preview-error-internal = DISM Pro made an inconsistent plan. Nothing was changed; the log has the details.

## Announcements.

preview-announce-ready = { $total }. { $count } changes, { $permanent } permanent.
