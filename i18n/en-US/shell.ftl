# dismpro.exe's shell (TD-0009 A5.4). Source locale: en-US (ADR-0005).

## The title bar.

shell-title = DISM Pro
shell-caption-minimize = Minimize
shell-caption-maximize = Maximize
shell-caption-restore = Restore
shell-caption-close = Close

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
