// SPDX-License-Identifier: GPL-3.0-only

//! Office documents: spreadsheets as tables; word-processor documents and
//! presentations through LibreOffice when it is installed, otherwise from
//! what the package itself carries (text, embedded thumbnails).

pub mod convert;
pub mod document;
pub mod package;
pub mod page;
pub mod sheet;
pub mod thumb;
pub mod view;

use crate::registry::{Rank, Viewer};
use crate::viewers::load::{CancelToken, LoadGuard};
use mime::Mime;
use package::{Budget, Package};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest the built-in readers spend on one file.
pub const READ_LIMIT: Duration = Duration::from_secs(10);
/// Shown with a built-in preview of a document LibreOffice would lay out.
pub const INSTALL_NOTE: &str = "Install LibreOffice for a full preview";
/// The same note inside the Flatpak sandbox, where a LibreOffice installed
/// on the system cannot be run.
pub const SANDBOX_NOTE: &str = "Full previews need LibreOffice, which the Flatpak cannot run";

/// The note for a document shown without LibreOffice.
pub fn missing_libreoffice_note(in_flatpak: bool) -> &'static str {
    if in_flatpak { SANDBOX_NOTE } else { INSTALL_NOTE }
}

/// Whether this process runs inside a Flatpak sandbox.
pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Spreadsheet(sheet::Format),
    Docx,
    Doc,
    Odt,
    Rtf,
    Pptx,
    Ppt,
    Odp,
}

impl Kind {
    /// The kind a file's extension names.
    pub fn from_extension(ext: &str) -> Option<Self> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "xlsx" | "xlsm" => Kind::Spreadsheet(sheet::Format::Xlsx),
            "xls" => Kind::Spreadsheet(sheet::Format::Xls),
            "ods" => Kind::Spreadsheet(sheet::Format::Ods),
            "docx" => Kind::Docx,
            "doc" => Kind::Doc,
            "odt" => Kind::Odt,
            "rtf" => Kind::Rtf,
            "pptx" => Kind::Pptx,
            "ppt" => Kind::Ppt,
            "odp" => Kind::Odp,
            _ => return None,
        })
    }

    /// The kind a MIME type names.
    pub fn from_mime(essence: &str) -> Option<Self> {
        Some(match essence {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            | "application/vnd.ms-excel.sheet.macroenabled.12"
            | "application/vnd.ms-excel.sheet.macroEnabled.12" => {
                Kind::Spreadsheet(sheet::Format::Xlsx)
            }
            "application/vnd.ms-excel" => Kind::Spreadsheet(sheet::Format::Xls),
            "application/vnd.oasis.opendocument.spreadsheet" => {
                Kind::Spreadsheet(sheet::Format::Ods)
            }
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                Kind::Docx
            }
            "application/msword" => Kind::Doc,
            "application/vnd.oasis.opendocument.text" => Kind::Odt,
            "application/rtf" | "text/rtf" => Kind::Rtf,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                Kind::Pptx
            }
            "application/vnd.ms-powerpoint" => Kind::Ppt,
            "application/vnd.oasis.opendocument.presentation" => Kind::Odp,
            _ => return None,
        })
    }

    /// The file's kind, by extension first, then by MIME type.
    pub fn of(mime: &str, path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
            .or_else(|| Self::from_mime(mime))
    }

    /// Whether LibreOffice gives this kind a better preview than the
    /// built-in reader. Spreadsheets read better as a table than as pages.
    pub fn wants_conversion(self) -> bool {
        !matches!(self, Kind::Spreadsheet(_))
    }

    /// Whether its package can say what size its pages are.
    pub fn declares_page(self) -> bool {
        matches!(self, Kind::Docx | Kind::Odt | Kind::Pptx | Kind::Odp)
    }
}

pub struct OfficeViewer;

impl Viewer for OfficeViewer {
    fn id(&self) -> &'static str {
        "office"
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        if Kind::of(mime.essence_str(), path).is_some() {
            Rank::Preferred
        } else {
            Rank::None
        }
    }
}

/// What the built-in readers make of a file.
#[derive(Clone, Debug)]
pub enum Preview {
    Sheets(sheet::Workbook),
    Document(document::Document),
    /// A picture the package carries of itself.
    Picture(image::DynamicImage),
    /// Nothing to show beyond the info card.
    Nothing,
}

/// The built-in preview of `path`, read within `READ_LIMIT`.
pub fn load(path: &Path, kind: Kind, cancel: &CancelToken) -> Result<Preview, String> {
    let budget = Budget::new(cancel.clone(), READ_LIMIT);
    match kind {
        Kind::Spreadsheet(format) => sheet::load(path, format, &budget).map(Preview::Sheets),
        Kind::Docx => {
            let mut pkg = Package::open(path, &budget)?;
            document::load_docx(&mut pkg).map(Preview::Document)
        }
        Kind::Pptx => {
            let mut pkg = Package::open(path, &budget)?;
            if let Some(img) = pkg.picture("docProps/thumbnail.jpeg")? {
                return Ok(Preview::Picture(img));
            }
            document::load_pptx(&mut pkg).map(Preview::Document)
        }
        Kind::Odt | Kind::Odp => {
            let mut pkg = Package::open(path, &budget)?;
            pkg.picture("Thumbnails/thumbnail.png")?
                .map(Preview::Picture)
                .ok_or_else(|| "this file carries no preview picture".to_string())
        }
        Kind::Doc | Kind::Ppt | Kind::Rtf => Ok(Preview::Nothing),
    }
}

/// What the view shows from the built-in reader.
#[derive(Clone, Debug)]
pub enum Shown {
    Loading,
    Sheets {
        book: sheet::Workbook,
        /// Index of the sheet on screen.
        current: usize,
    },
    Document(document::Document),
    Picture(cosmic::widget::image::Handle),
    /// The reader had nothing to show, and why.
    Failed(String),
}

/// Where the LibreOffice conversion stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Conversion {
    /// Not wanted for this kind, or LibreOffice is not installed.
    Off,
    Running,
    Failed(String),
}

/// An office file on screen: the built-in preview, plus a LibreOffice
/// conversion that replaces it with the PDF viewer when it finishes.
pub struct State {
    pub path: PathBuf,
    pub kind: Kind,
    pub shown: Shown,
    pub conversion: Conversion,
    pub converter: Option<convert::Converter>,
    /// Cancels both background jobs when the view goes away.
    pub guard: LoadGuard,
    /// Kills a running LibreOffice when the view goes away.
    pub killer: convert::KillOnDrop,
    /// The page's width over height, once the file has been read for it
    /// (see [`page`]).
    pub page: Option<f32>,
}

impl State {
    /// The view for `path` before its jobs run; `converter` is the
    /// LibreOffice to use, if any.
    pub fn new(path: &Path, kind: Kind, converter: Option<convert::Converter>) -> Self {
        let converter = converter.filter(|_| kind.wants_conversion());
        Self {
            path: path.to_path_buf(),
            kind,
            shown: Shown::Loading,
            conversion: if converter.is_some() {
                Conversion::Running
            } else {
                Conversion::Off
            },
            converter,
            guard: LoadGuard::default(),
            killer: convert::KillOnDrop::default(),
            page: (!kind.declares_page()).then(|| page::assumed(kind)),
        }
    }

    /// Whether a finished job for `path` with `token` belongs to this view.
    pub fn awaits(&self, path: &Path, token: &CancelToken) -> bool {
        self.path == path && self.guard.issued(token)
    }

    /// Takes the built-in reader's result.
    pub fn loaded(&mut self, result: Result<Preview, String>) {
        self.shown = match result {
            Ok(Preview::Sheets(book)) => Shown::Sheets { book, current: 0 },
            Ok(Preview::Document(doc)) => Shown::Document(doc),
            Ok(Preview::Picture(img)) => Shown::Picture(crate::viewers::image::to_handle(&img)),
            Ok(Preview::Nothing) => {
                Shown::Failed(missing_libreoffice_note(in_flatpak()).to_string())
            }
            Err(reason) => Shown::Failed(reason),
        };
    }

    /// Takes the page shape the file declares, if any.
    pub fn page_read(&mut self, declared: Option<f32>) {
        self.page = Some(declared.unwrap_or_else(|| page::assumed(self.kind)));
    }

    /// Takes a failed conversion's reason.
    pub fn conversion_failed(&mut self, reason: String) {
        crate::viewers::info::log_failure(&self.path, &reason);
        self.conversion = Conversion::Failed(reason);
    }

    /// The reason to give up on this view for the info card, once neither
    /// job has anything left to show.
    pub fn give_up(&self) -> Option<String> {
        let Shown::Failed(reason) = &self.shown else {
            return None;
        };
        match &self.conversion {
            Conversion::Running => None,
            Conversion::Failed(_) => Some(crate::viewers::info::NOT_CONVERTED.to_string()),
            Conversion::Off => Some(reason.clone()),
        }
    }

    /// The line shown above a built-in preview, if any.
    pub fn note(&self) -> Option<String> {
        match &self.conversion {
            Conversion::Running => Some("Converting with LibreOffice…".to_string()),
            Conversion::Failed(_) => Some(crate::viewers::info::NOT_CONVERTED.to_string()),
            Conversion::Off if self.kind.wants_conversion() => {
                Some(missing_libreoffice_note(in_flatpak()).to_string())
            }
            Conversion::Off => None,
        }
    }

    /// Moves to the sheet `delta` away, staying within the workbook.
    pub fn step_sheet(&mut self, delta: i32) {
        if let Shown::Sheets { book, current } = &mut self.shown {
            let last = book.sheets.len().saturating_sub(1) as i64;
            *current = (*current as i64 + i64::from(delta)).clamp(0, last) as usize;
        }
    }

    pub fn show_sheet(&mut self, index: usize) {
        if let Shown::Sheets { book, current } = &mut self.shown
            && index < book.sheets.len()
        {
            *current = index;
        }
    }
}

#[cfg(test)]
mod tests;
