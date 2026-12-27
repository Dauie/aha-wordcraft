//! The files of the page when it keeps its own work: Save writes into the file the user chose before.
//!
//! Everything else, the pickers, downloads and exported copies, is the browser service's.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::host::{FileError, FileHandle, Files, PendingPick, PickId, PickRequest, Picked, WriteIntent};
use craft::platform::browser_files::BrowserFiles;
use wordcraft_ui_egui::DOCUMENT_PURPOSE;

use crate::save_dialog::{self, Saved};

/// A document's save, from the request until its answer is taken.
struct Save {
    id: PickId,
    request: PickRequest,
    answer: Option<Picked>,
}

/// The browser's files, with the chosen file of each document.
pub struct KeptFiles {
    inner: Arc<BrowserFiles>,
    saves: Arc<Mutex<Vec<Save>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl KeptFiles {
    /// `wake` runs when a save has ended, for the pass that takes its answer.
    pub fn new(inner: Arc<BrowserFiles>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { inner, saves: Arc::default(), wake: Arc::new(wake) }
    }
}

fn lock(saves: &Mutex<Vec<Save>>) -> MutexGuard<'_, Vec<Save>> {
    saves.lock().unwrap_or_else(|e| e.into_inner())
}

impl Files for KeptFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.inner.pick(request)
    }

    fn pick_with_read_limit(&self, request: PickRequest, limit: usize) -> PickId {
        self.inner.pick_with_read_limit(request, limit)
    }

    fn take_handles(&self, id: PickId) -> Option<Vec<FileHandle>> {
        self.inner.take_handles(id)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut saves = lock(&self.saves);
        let Some(at) = saves.iter().position(|save| save.id == id) else {
            return self.inner.take_answer(id);
        };
        let answer = saves.get_mut(at)?.answer.take()?;
        saves.remove(at);
        Some(answer)
    }

    fn forget(&self, id: PickId) {
        lock(&self.saves).retain(|save| save.id != id);
        self.inner.forget(id);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        let open = lock(&self.saves).iter().find(|save| save.answer.is_none()).map(|save| save.request.clone());
        open.map(|request| PendingPick { request, sheet: false }).or_else(|| self.inner.pending_pick())
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.inner.read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8], intent: WriteIntent) -> Result<bool, FileError> {
        self.inner.write(path, bytes, intent)
    }

    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        self.inner.last_folder(purpose)
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        let name = request.file_name.clone().unwrap_or_default();
        if !request.purpose.starts_with(DOCUMENT_PURPOSE) || name.is_empty() || !save_dialog::available() {
            return self.inner.save(request, bytes);
        }
        // The inner files own the id space: a Folder pick opens no picker and only yields an id.
        let id = self.inner.pick(PickRequest::folder("kept-save"));
        self.inner.forget(id);
        let (document, same_file) = (request.purpose.clone(), !request.save_as);
        lock(&self.saves).push(Save { id, request, answer: None });
        let (inner, saves, wake) = (self.inner.clone(), self.saves.clone(), self.wake.clone());
        save_dialog::save(&document, &name.clone(), "Document", same_file, bytes, move |saved| {
            let answer = match saved {
                Saved::File(name) => Picked::Saved { path: name.into(), file_type: None },
                Saved::Cancelled => Picked::Cancelled,
                Saved::Failed(error) => Picked::Failed(error),
                Saved::NoDialog(bytes) => match inner.write(Path::new(&name), &bytes, WriteIntent::Save) {
                    Ok(_) => Picked::Downloaded(name),
                    Err(error) => Picked::Failed(error.to_string()),
                },
            };
            // A forgotten save is no longer in the list.
            if let Some(save) = lock(&saves).iter_mut().find(|save| save.id == id) {
                save.answer = Some(answer);
            }
            wake();
        });
        id
    }

    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }

    fn browser_saves(&self) -> bool {
        true
    }
}
