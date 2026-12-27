//! The standalone page serializes browser writes by physical file. Exporting a copy joins the
//! same queue as a document save, but never takes ownership of the picked destination.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::host::{FileError, FileHandle, Files, PendingPick, PickId, PickRequest, Picked, WriteIntent};
use craft::platform::browser_files::BrowserFiles;
use wordcraft_ui_egui::{CompletedBrowserSave, DOCUMENT_PURPOSE, tl};

use crate::browser_write_queue::{self, Destination, DownloadBaseline, Error, Intent, Outcome, Request, SaveMode};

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
    completed: Arc<Mutex<Vec<CompletedBrowserSave>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl KeptFiles {
    /// `wake` runs when a save has ended, for the pass that takes its answer.
    pub fn new(inner: Arc<BrowserFiles>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { inner, saves: Arc::default(), completed: Arc::default(), wake: Arc::new(wake) }
    }

    pub fn take_completed(&self) -> Vec<CompletedBrowserSave> {
        std::mem::take(&mut *lock(&self.completed))
    }
}

fn lock<T>(saves: &Mutex<T>) -> MutexGuard<'_, T> {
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
        // Hold leaving the page until the app has applied the outcome and any displacement.
        let open = lock(&self.saves).first().map(|save| save.request.clone());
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
        let name = request.file_name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| "Document.docx".into());
        let mode = if request.save_as { SaveMode::SaveAs } else { SaveMode::Save };
        let intent = match request.purpose.strip_prefix(DOCUMENT_PURPOSE).and_then(|key| key.parse().ok()) {
            Some(document) => Intent::Save { document, mode, download_baseline: DownloadBaseline::Handoff },
            None => Intent::Copy,
        };
        // The inner files own the id space: a Folder pick opens no picker and only yields an id.
        let id = self.inner.pick(PickRequest::folder("kept-save"));
        self.inner.forget(id);
        lock(&self.saves).push(Save { id, request, answer: None });
        let (inner, saves, completed, wake) = (self.inner.clone(), self.saves.clone(), self.completed.clone(), self.wake.clone());
        browser_write_queue::submit(
            Request { ticket: id, intent, destination: Destination::Pick, name, kind: tl!("Document").into(), bytes },
            move |name, bytes| inner.write(Path::new(name), bytes, WriteIntent::Save).map(|_| ()).map_err(|error| error.to_string()),
            move |ticket, outcome| {
                let mut event = CompletedBrowserSave { ticket, displaced: None, suggested_name: None };
                let answer = match outcome {
                    Outcome::File { name, suggested_name, displaced } => {
                        event.displaced = displaced;
                        event.suggested_name = suggested_name;
                        Picked::Saved { path: name.into(), file_type: None }
                    }
                    Outcome::Cancelled => Picked::Cancelled,
                    Outcome::Failed(error) => Picked::Failed(match error {
                        Error::IdentityUnknown => tl!("The browser could not verify which file was chosen.").into(),
                        Error::FileChanged => tl!("The document's file changed. Please save again.").into(),
                        Error::Browser(error) => error,
                    }),
                    Outcome::Downloaded(name) => Picked::Downloaded(name),
                };
                if let Some(save) = lock(&saves).iter_mut().find(|save| save.id == ticket) {
                    save.answer = Some(answer);
                    lock(&completed).push(event);
                }
                wake();
            },
        );
        id
    }

    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }

    fn browser_saves(&self) -> bool {
        true
    }
}
