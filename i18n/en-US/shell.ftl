# dismpro.exe's shell (TD-0009 A5.4). Source locale: en-US (ADR-0005).

## The title bar.

shell-title = DISM Pro
shell-caption-minimize = Minimize
shell-caption-maximize = Maximize
shell-caption-restore = Restore
shell-caption-close = Close
# How a screen reader names the title bar when it lists the window's landmarks.
shell-landmark-title-bar = title bar
# How a screen reader names the in-app folder picker's sheet among the landmarks.
shell-landmark-sheet = sheet
# The title bar's search box: it opens the command palette.
shell-search-placeholder = Search commands and pages

## The target pill: the kind, then the detail.

shell-target-online = This PC
shell-target-offline = Offline install
shell-target-image = Mounted image
shell-target-winpe = This WinPE
shell-target-detail = { $edition } { $version } · { $path }
shell-target-none = No Windows found
shell-target-gone = { $path } is no longer available
shell-target-arg-invalid = “{ $spec }” isn't a Windows installation DISM Pro can open.

## The target switcher, under the pill.

shell-target-item = { $kind } · { $edition } { $version } · { $path }
shell-target-row = { $kind } · { $path }
shell-target-refresh = Refresh list
shell-target-choose-folder = Choose a folder…

## The rail and the pages.

shell-nav-pages = Pages
shell-nav-overview = Overview
shell-nav-activity = Activity
shell-nav-settings = Settings
shell-rail-show = Show page names
shell-rail-hide = Hide page names

## Activity, until jobs reach it (slice 5d).

shell-activity-empty = Changes DISM Pro makes will show here.
shell-activity-intro = Everything DISM Pro changes is recorded before it happens.
# The Activity button's name while jobs that were interrupted wait to be resolved. $count (Number)
shell-activity-button-interrupted = Activity, interrupted jobs: { $count }
shell-history-title = History
shell-history-col-job = Job
shell-history-col-state = State
# $when (String) - when the job started, as fmt-utc writes it; $changes (Number) - changes it applied
shell-history-meta = { $when } · changes applied: { $changes }
shell-history-undone = Undone
shell-history-undo = Undo…
shell-history-empty = Nothing has been changed on this target yet.
shell-history-unreadable = This target's journal can't be read. DISM Pro needs to run as an administrator to read it.
# $job (String) - the job's title, as Activity lists it
shell-interrupted-toast = “{ $job }” was interrupted. Activity shows what was applied.

## Settings › Appearance.

shell-settings-appearance = Appearance
shell-settings-theme = Theme
shell-settings-theme-system = Use Windows’ setting
shell-settings-theme-light = Light
shell-settings-theme-dark = Dark
shell-settings-glass = Transparency (glass)

## Overview: the active target's facts.

shell-fact-edition = Edition
shell-fact-version = Version
shell-fact-folder = Windows folder
shell-fact-unknown = Unknown

## The engine.

shell-engine-busy = DISM Pro is busy. Try again in a moment.
shell-engine-stopped = DISM Pro's engine stopped. Restart DISM Pro; anything interrupted can be reviewed in Activity.

## Startup.

shell-no-directwrite = DISM Pro can't draw text here because DirectWrite is missing. Use dismpro-cli instead.

## The command palette's entries (TD-0009 A5.4). Keywords are other words that find a command.

# $page (String) - a page's name
shell-palette-go = Go to { $page }
# $target (String) - the target's kind, "This PC" or "Offline install"
shell-palette-switch-target = Switch to { $target }
shell-cmd-palette = Open the command palette
shell-cmd-palette-keywords = search find run
shell-cmd-switch-target = Switch target
shell-cmd-switch-target-keywords = windows installation offline image change
shell-cmd-choose-folder = Choose a folder to look in for Windows
shell-cmd-choose-folder-keywords = browse open offline installation drive
shell-cmd-refresh = Refresh
shell-cmd-refresh-keywords = reload update rescan
shell-cmd-back = Go back
shell-cmd-back-keywords = previous page history
shell-cmd-forward = Go forward
shell-cmd-forward-keywords = next page history
shell-cmd-rail = Show or hide page names
shell-cmd-rail-keywords = navigation rail sidebar menu collapse expand

## Key names, as accelerators show them.

shell-key-ctrl = Ctrl
shell-key-alt = Alt
shell-key-shift = Shift
shell-key-left = Left
shell-key-right = Right
shell-key-esc = Esc
