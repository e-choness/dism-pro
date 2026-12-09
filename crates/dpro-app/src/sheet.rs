//! The in-app folder picker as the shell runs it (TD-0009 A3.8, A5.5): Choose a folder… where
//! Windows has no file dialog (`WinPE`) or the dialog failed.
//!
//! The folder's listing runs off the UI thread on the binary's lister: the sheet asks for it with
//! [`Effect::List`](crate::app::Effect::List), and the batches come back as
//! [`PickerMsg::Listed`]. The view formats nothing: the error's text is the binary's, from
//! [`PickerSheet::error`].

use std::path::{Path, PathBuf};

use crate::picker::{Activated, FolderModel, ListBatch, ListError, ListRequest, Listing, Mode};

/// The sheet's state.
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts about the sheet (open, its drive list open, details shown, the path refused), not states of one machine"
)]
pub struct PickerSheet {
    pub open: bool,
    pub folder: FolderModel,
    /// The drives the drive list offers, as the binary found them when the sheet opened.
    pub drives: Vec<PathBuf>,
    /// The drive list is open (the window's popup).
    pub drives_open: bool,
    /// The error panel's details are shown.
    pub details: bool,
    /// The path field's last refusal, until the next go.
    refused: bool,
}

/// The sheet's messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerMsg {
    /// The system dialog isn't there, or failed: the sheet opens on the first of these drives that
    /// isn't a floppy's.
    Open(Vec<PathBuf>),
    /// The path field's text: bytes `start..end` replaced by `insert`.
    Edit {
        start: u32,
        end: u32,
        insert: String,
    },
    /// Enter in the path field.
    Go,
    /// Up, Alt+Up, Backspace in the table.
    Up,
    /// The drive list opens, or closes.
    Drives,
    /// A drive picked in the list, by its place.
    Drive(u32),
    /// The table's current row.
    Current(u32),
    /// Enter or a double-click on a row: the folder opens.
    Activate(u32),
    /// Entries the lister found.
    Listed(ListBatch),
    /// Select this folder.
    Select,
    /// The error panel's Details.
    Details,
    /// Close, Cancel and Esc.
    Close,
    /// A table event the sheet has no use for (sorting, columns).
    Ignored,
}

/// Why the sheet shows its error panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetError {
    /// The typed path isn't a full one (`ui-picker-refused`).
    Refused,
    /// The folder couldn't be listed.
    Listing(ListError),
}

/// What a message leads to, for the app.
#[derive(Debug, PartialEq, Eq)]
pub enum SheetStep {
    Nothing,
    /// List this folder.
    List(ListRequest),
    /// This folder was chosen: the sheet closed.
    Chose(PathBuf),
}

impl Default for PickerSheet {
    fn default() -> Self {
        Self {
            open: false,
            folder: FolderModel::new(Mode::Folder),
            drives: Vec::new(),
            drives_open: false,
            details: false,
            refused: false,
        }
    }
}

impl PickerSheet {
    /// Handles `msg`. Messages for a closed sheet but `Open` and `Listed` are dropped; a batch
    /// for a folder no longer shown is dropped by the folder model.
    pub fn update(&mut self, msg: PickerMsg) -> SheetStep {
        if !self.open && !matches!(msg, PickerMsg::Open(_) | PickerMsg::Listed(_)) {
            return SheetStep::Nothing;
        }
        match msg {
            PickerMsg::Open(drives) => {
                self.open = true;
                self.drives_open = false;
                self.details = false;
                self.refused = false;
                self.drives = drives;
                let start = self.drives.iter().find(|d| !floppy(d)).cloned();
                return start.map_or(SheetStep::Nothing, |d| self.open_at(&d));
            }
            PickerMsg::Edit { start, end, insert } => {
                let path = self.folder.path_mut();
                let (start, end) = (start as usize, end as usize);
                if start <= end && path.is_char_boundary(start) && path.is_char_boundary(end) {
                    path.replace_range(start..end, &insert);
                }
            }
            PickerMsg::Go => match self.folder.go() {
                Ok(request) => {
                    self.refused = false;
                    return SheetStep::List(request);
                }
                Err(_) => self.refused = true,
            },
            PickerMsg::Up => {
                self.refused = false;
                if let Some(request) = self.folder.up() {
                    return SheetStep::List(request);
                }
            }
            PickerMsg::Drives => self.drives_open = !self.drives_open,
            PickerMsg::Drive(at) => {
                self.drives_open = false;
                let drive = self.drives.get(at as usize).cloned();
                return drive.map_or(SheetStep::Nothing, |d| self.open_at(&d));
            }
            PickerMsg::Current(at) => self.folder.table_mut().set_current(at),
            PickerMsg::Activate(at) => match self.folder.activate(at) {
                Some(Activated::Open(request)) => return SheetStep::List(request),
                Some(Activated::Chose(path)) => return self.chose(path),
                None => {}
            },
            PickerMsg::Listed(batch) => {
                self.folder.accept(batch);
            }
            PickerMsg::Select => {
                if let Some(path) = self.folder.choice() {
                    return self.chose(path);
                }
            }
            PickerMsg::Details => self.details = !self.details,
            PickerMsg::Close => self.close(),
            PickerMsg::Ignored => {}
        }
        SheetStep::Nothing
    }

    /// Why the error panel shows, if it does.
    #[must_use]
    pub fn error(&self) -> Option<SheetError> {
        if self.refused {
            return Some(SheetError::Refused);
        }
        match self.folder.listing() {
            Listing::Failed(e) => Some(SheetError::Listing(e)),
            _ => None,
        }
    }

    fn open_at(&mut self, folder: &Path) -> SheetStep {
        self.refused = false;
        self.folder
            .open(folder)
            .map_or(SheetStep::Nothing, SheetStep::List)
    }

    fn chose(&mut self, path: PathBuf) -> SheetStep {
        self.close();
        SheetStep::Chose(path)
    }

    fn close(&mut self) {
        self.open = false;
        self.drives_open = false;
    }
}

/// `A:\` and `B:\`, which a picker shouldn't start on (a floppy drive may take seconds).
fn floppy(drive: &Path) -> bool {
    let s = drive.to_string_lossy();
    let mut chars = s.chars();
    matches!(chars.next(), Some('A' | 'a' | 'B' | 'b')) && chars.next() == Some(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drive's root here: `C:\` on Windows, `/` elsewhere, where `C:\` has no root.
    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" })
    }

    fn opened() -> PickerSheet {
        let mut sheet = PickerSheet::default();
        let step = sheet.update(PickerMsg::Open(vec![PathBuf::from(r"A:\"), root()]));
        assert!(matches!(step, SheetStep::List(_)), "{step:?}");
        sheet
    }

    #[test]
    fn it_opens_on_the_first_drive_that_isnt_a_floppy() {
        let sheet = opened();
        assert!(sheet.open);
        assert_eq!(Path::new(sheet.folder.path()), root());
    }

    #[test]
    fn a_closed_sheet_hears_nothing_but_open_and_batches() {
        let mut sheet = PickerSheet::default();
        assert_eq!(sheet.update(PickerMsg::Drives), SheetStep::Nothing);
        assert!(!sheet.drives_open);
        assert!(!sheet.open);
    }

    #[test]
    fn a_relative_path_is_refused_until_the_next_go() {
        let mut sheet = opened();
        let len = u32::try_from(sheet.folder.path().len()).unwrap();
        sheet.update(PickerMsg::Edit {
            start: 0,
            end: len,
            insert: "..\\Windows".into(),
        });
        assert_eq!(sheet.update(PickerMsg::Go), SheetStep::Nothing);
        assert_eq!(sheet.error(), Some(SheetError::Refused));
        sheet.update(PickerMsg::Drive(1));
        assert_eq!(
            sheet.error(),
            None,
            "a drive picked opens it, and clears the refusal"
        );
        assert_eq!(Path::new(sheet.folder.path()), root());
    }

    #[test]
    fn the_drive_list_toggles_and_closes_with_the_sheet() {
        let mut sheet = opened();
        sheet.update(PickerMsg::Drives);
        assert!(sheet.drives_open);
        sheet.update(PickerMsg::Close);
        assert!(!sheet.open && !sheet.drives_open);
    }

    #[test]
    fn an_edit_off_a_char_boundary_is_dropped() {
        let mut sheet = opened();
        let len = u32::try_from(sheet.folder.path().len()).unwrap();
        sheet.update(PickerMsg::Edit {
            start: len,
            end: len,
            insert: "é".into(),
        });
        let before = sheet.folder.path().to_owned();
        assert!(before.ends_with('é'));
        sheet.update(PickerMsg::Edit {
            start: len + 1,
            end: len + 1,
            insert: "x".into(),
        });
        assert_eq!(sheet.folder.path(), before);
    }
}
