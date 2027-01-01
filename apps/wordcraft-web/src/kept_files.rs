//! Standalone browser file picks, ordered writes, and the continuation of a prepared write.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

use craft::host::{FileError, FileHandle, Files, PendingPick, PickId, PickKind, PickRequest, Picked, WriteIntent};
use craft::platform::browser_files::BrowserFiles;
use wordcraft_ui_egui::{BrowserSaveQuestion, CompletedBrowserSave, DOCUMENT_PURPOSE, Services, tl};

use crate::browser_write_queue::{
    self, Destination, DownloadBaseline, Intent, Outcome, PendingRequests, PreparedWrite, ProjectRules, ReadFile, Request, SaveMode,
};

struct Pick {
    request: PickRequest,
    answer: Option<Picked>,
}

struct Write {
    request: Request<PickId>,
    equal_waiting: Vec<PickId>,
    same: Option<(u64, u64)>,
}

struct Plan {
    document: u64,
    name: String,
    plain: bool,
    same: Option<(u64, u64)>,
    prepared: Option<PreparedWrite>,
}

#[derive(Default)]
struct Queue {
    active: bool,
    waiting: PendingRequests<Write>,
    needs_gesture: Option<Write>,
    plan: Option<Plan>,
    last_files: HashMap<u64, String>,
}

thread_local! {
    static WRITES: RefCell<Queue> = RefCell::default();
    static OPENED: RefCell<HashMap<PickId, ReadFile>> = RefCell::default();
}

/// The page's one file service. Browser handles and requests remain on the browser thread.
#[derive(Clone)]
pub struct KeptFiles {
    inner: Arc<BrowserFiles>,
    picks: Arc<Mutex<HashMap<PickId, Pick>>>,
    completed: Arc<Mutex<Vec<CompletedBrowserSave>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

fn save_intent(document: u64, mode: SaveMode) -> Intent {
    Intent::Save { document, mode, download_baseline: DownloadBaseline::KeepLastFile }
}

fn plain_save(intent: Intent) -> Option<u64> {
    match intent {
        Intent::Save { document, mode: SaveMode::Save, .. } => Some(document),
        _ => None,
    }
}

fn project_rules(name: &str, intent: Intent) -> Option<ProjectRules> {
    if !matches!(intent, Intent::Save { .. }) {
        return None;
    }
    let suffix = Path::new(name).extension()?.to_str()?;
    let (_, formats) = wordcraft_ui_egui::open_filters("document").first()?;
    let suffix = formats.iter().copied().find(|format| format.eq_ignore_ascii_case(suffix))?;
    // Standalone Open does not impose the embedding message's byte cap.
    Some(ProjectRules { suffix, max_bytes: None })
}

impl KeptFiles {
    pub fn new(inner: Arc<BrowserFiles>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { inner, picks: Arc::default(), completed: Arc::default(), wake: Arc::new(wake) }
    }

    pub fn connect(&self, services: &mut Services) {
        let results = self.clone();
        services.take_browser_saves = Some(Box::new(move || std::mem::take(&mut *lock(&results.completed))));
        let advance = self.clone();
        services.advance_browser_saves = Some(Box::new(move || advance.advance()));
        let question = self.clone();
        services.browser_save_question = Some(BrowserSaveQuestion {
            waiting: Box::new(|| WRITES.with_borrow(|queue| queue.needs_gesture.is_some())),
            answer: Box::new(move |proceed| question.answer_continue(proceed)),
        });
        let results = self.clone();
        services.prepare_browser_save = Some(Box::new(move |plan| {
            let awaiting_receipt = !lock(&results.completed).is_empty();
            WRITES.with_borrow_mut(|queue| {
                let prepared = if plan.plain && !awaiting_receipt && !queue.active && queue.needs_gesture.is_none() && queue.waiting.is_empty() {
                    browser_write_queue::prepare_write(save_intent(plan.document, SaveMode::Save), plan.name)
                } else {
                    None
                };
                queue.plan = Some(Plan { document: plan.document, name: plan.name.to_owned(), plain: plan.plain, same: plan.same, prepared });
            });
        }));
        services.has_browser_file = Some(Box::new(|document| WRITES.with_borrow(|queue| queue.last_files.contains_key(&document))));
        services.remember_browser_open = Some(Box::new(|ticket, owner| {
            let read = OPENED.with_borrow_mut(|files| files.remove(&ticket));
            if let (Some(read), Some((previous, document))) = (read, owner) {
                let name = read.file.name().to_owned();
                browser_write_queue::remember_open(previous, document, read);
                WRITES.with_borrow_mut(|queue| {
                    queue.last_files.remove(&previous);
                    queue.last_files.insert(document, name);
                });
            }
        }));
    }

    fn reserve(&self, request: PickRequest) -> PickId {
        // The inner files own the ticket space. A folder pick reserves an ID without showing a picker.
        let id = self.inner.pick(PickRequest::folder("wordcraft-file-ticket"));
        self.inner.forget(id);
        lock(&self.picks).insert(id, Pick { request, answer: None });
        id
    }

    fn advance(&self) {
        if !lock(&self.completed).is_empty() {
            return; // The app has not applied the last receipt yet.
        }
        if let Some(write) = WRITES.with_borrow_mut(|queue| queue.waiting.next(queue.active || queue.needs_gesture.is_some())) {
            self.start(write);
        }
    }

    fn start(&self, mut write: Write) {
        let request = &mut write.request;
        if request.prepared.is_none() && request.deferred {
            if let Some(doc) = plain_save(request.intent)
                && let Some(name) = WRITES.with_borrow(|queue| queue.last_files.get(&doc).cloned())
                && request.rules.is_some_and(|rules| rules.check(&name, request.bytes.len() as u64).is_ok())
            {
                request.name = name;
            }
            request.prepared = browser_write_queue::prepare_write(request.intent, &request.name);
        }
        WRITES.with_borrow_mut(|queue| queue.active = true);
        let file = self.clone();
        let inner = self.inner.clone();
        let intent = request.intent;
        // Keep the exact bytes for Continue, not a second encoding of a potentially edited document.
        let retry = Request {
            ticket: request.ticket,
            intent,
            destination: Destination::Pick,
            name: request.name.clone(),
            kind: request.kind.clone(),
            bytes: Rc::clone(&request.bytes),
            rules: request.rules,
            prepared: None,
            deferred: true,
        };
        browser_write_queue::submit(
            write.request,
            move |name, bytes| inner.write(Path::new(name), bytes, WriteIntent::Save).map(|_| ()).map_err(|error| error.to_string()),
            move |ticket, outcome| {
                WRITES.with_borrow_mut(|queue| queue.active = false);
                if matches!(outcome, Outcome::NeedsGesture) {
                    WRITES.with_borrow_mut(|queue| {
                        queue.needs_gesture = Some(Write { request: retry, equal_waiting: write.equal_waiting, same: write.same })
                    });
                } else {
                    file.finish(ticket, intent, write.equal_waiting, outcome);
                }
                (file.wake)();
            },
        );
    }

    fn answer_continue(&self, proceed: bool) {
        let Some(mut write) = WRITES.with_borrow_mut(|queue| queue.needs_gesture.take()) else { return };
        if proceed {
            write.request.prepared = browser_write_queue::prepare_write(write.request.intent, &write.request.name);
            self.start(write);
        } else {
            self.finish(write.request.ticket, write.request.intent, write.equal_waiting, Outcome::PickerCancelled);
            (self.wake)();
        }
    }

    fn finish(&self, ticket: PickId, intent: Intent, equal_waiting: Vec<PickId>, outcome: Outcome) {
        let mut skipped = Vec::new();
        if matches!(outcome, Outcome::PickerCancelled)
            && let Intent::Save { document, .. } = intent
        {
            WRITES.with_borrow_mut(|queue| {
                queue.waiting.retain(|waiting| {
                    if plain_save(waiting.request.intent) == Some(document) {
                        skipped.extend_from_slice(&waiting.equal_waiting);
                        skipped.push(waiting.request.ticket);
                        false
                    } else {
                        true
                    }
                });
            });
        }
        let mut event = CompletedBrowserSave { ticket, displaced: None, suggested_name: None, picker_unwritten: None };
        let answer = match outcome {
            Outcome::File { name, suggested_name, displaced } => {
                WRITES.with_borrow_mut(|queue| {
                    if let Some(owner) = displaced {
                        queue.last_files.remove(&owner);
                    }
                    if let Intent::Save { document, .. } = intent {
                        queue.last_files.insert(document, suggested_name.clone().unwrap_or_else(|| name.clone()));
                    }
                });
                event.displaced = displaced;
                event.suggested_name = suggested_name;
                Picked::Saved { path: name.into(), file_type: None }
            }
            Outcome::Downloaded(name) => Picked::Downloaded(name),
            Outcome::PickerUnwritten { affected } => {
                WRITES.with_borrow_mut(|queue| {
                    for owner in &affected {
                        queue.last_files.remove(owner);
                    }
                });
                event.picker_unwritten = Some(affected);
                Picked::Failed(tl!("The file was not saved. The file you picked may now be empty.").into())
            }
            Outcome::Cancelled | Outcome::PickerCancelled | Outcome::NeedsGesture => Picked::Cancelled,
            Outcome::Failed(error) => Picked::Failed(error.to_string()),
        };
        let mut picks = lock(&self.picks);
        let mut completed = lock(&self.completed);
        for id in equal_waiting.into_iter().chain(std::iter::once(ticket)) {
            if let Some(pick) = picks.get_mut(&id) {
                pick.answer = Some(answer.clone());
                completed.push(CompletedBrowserSave {
                    ticket: id,
                    displaced: if id == ticket { event.displaced } else { None },
                    suggested_name: event.suggested_name.clone(),
                    picker_unwritten: event.picker_unwritten.clone(),
                });
            }
        }
        for ticket in skipped {
            if let Some(pick) = picks.get_mut(&ticket) {
                pick.answer = Some(Picked::Cancelled);
                completed.push(CompletedBrowserSave { ticket, displaced: None, suggested_name: None, picker_unwritten: None });
            }
        }
    }

    fn pick_document(&self, request: PickRequest, limit: Option<usize>) -> PickId {
        if request.kind != PickKind::Open || request.purpose != "document" {
            return match limit {
                Some(limit) => self.inner.pick_with_read_limit(request, limit),
                None => self.inner.pick(request),
            };
        }
        let extensions = wordcraft_ui_egui::open_filters("document").first().map(|(_, exts)| *exts).unwrap_or_default();
        let result = browser_write_queue::pick_open(tl!("Documents"), extensions);
        let pending = match result {
            Ok(None) => {
                return match limit {
                    Some(limit) => self.inner.pick_with_read_limit(request, limit),
                    None => self.inner.pick(request),
                };
            }
            Ok(Some(pending)) => pending,
            Err(error) => {
                let ticket = self.reserve(request);
                if let Some(pick) = lock(&self.picks).get_mut(&ticket) {
                    pick.answer = Some(Picked::Failed(error));
                }
                return ticket;
            }
        };
        let ticket = self.reserve(request);
        let files = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let answer = match pending.await {
                Ok(Some(file)) => match browser_write_queue::read_open(file, limit.map(|bytes| bytes as u64)).await {
                    Ok(mut read) => {
                        let selected = (read.file.name().to_owned(), std::mem::take(&mut read.bytes));
                        OPENED.with_borrow_mut(|open| open.insert(ticket, read));
                        Picked::Contents(vec![selected])
                    }
                    Err(error) => Picked::Failed(error.to_string()),
                },
                Ok(None) => Picked::Cancelled,
                Err(error) => Picked::Failed(error.to_string()),
            };
            if let Some(pick) = lock(&files.picks).get_mut(&ticket) {
                pick.answer = Some(answer);
            } else {
                OPENED.with_borrow_mut(|open| open.remove(&ticket));
            }
            (files.wake)();
        });
        ticket
    }
}

impl Files for KeptFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.pick_document(request, None)
    }

    fn pick_with_read_limit(&self, request: PickRequest, limit: usize) -> PickId {
        self.pick_document(request, Some(limit))
    }

    fn take_handles(&self, id: PickId) -> Option<Vec<FileHandle>> {
        self.inner.take_handles(id)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut picks = lock(&self.picks);
        if let Some(pick) = picks.get_mut(&id) {
            let answer = pick.answer.take()?;
            picks.remove(&id);
            Some(answer)
        } else {
            self.inner.take_answer(id)
        }
    }

    fn forget(&self, id: PickId) {
        lock(&self.picks).remove(&id);
        OPENED.with_borrow_mut(|open| open.remove(&id));
        self.inner.forget(id);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        let open = lock(&self.picks).iter().min_by_key(|(ticket, _)| *ticket).map(|(_, pick)| pick.request.clone());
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
        let document = request.purpose.strip_prefix(DOCUMENT_PURPOSE).and_then(|key| key.parse().ok());
        let fallback_save_as = request.save_as;
        let ticket = self.reserve(request);
        let awaiting_receipt = !lock(&self.completed).is_empty();
        WRITES.with_borrow_mut(|queue| {
            let plan = queue.plan.take().filter(|plan| Some(plan.document) == document && plan.name == name);
            let plain = plan.as_ref().map_or(!fallback_save_as, |plan| plan.plain);
            let mode = if plain { SaveMode::Save } else { SaveMode::SaveAs };
            let intent = document.map_or(Intent::Copy, |document| save_intent(document, mode));
            let same = plan.as_ref().and_then(|plan| plan.same);
            let prepared = plan.and_then(|plan| plan.prepared);
            let deferred = awaiting_receipt || queue.active || queue.needs_gesture.is_some() || !queue.waiting.is_empty();
            let rules = project_rules(&name, intent);
            let write = Write {
                request: Request {
                    ticket,
                    intent,
                    destination: Destination::Pick,
                    name,
                    kind: tl!("Document").into(),
                    bytes: Rc::new(bytes),
                    rules,
                    prepared,
                    deferred,
                },
                equal_waiting: Vec::new(),
                same,
            };
            queue.waiting.push_or_merge(write, |last, next| {
                let first = &mut last.request;
                let second = &next.request;
                if plain_save(first.intent).is_none()
                    || plain_save(first.intent) != plain_save(second.intent)
                    || first.name != second.name
                    || last.same.is_none()
                    || last.same != next.same
                {
                    return false;
                }
                // Same document state: keep the newer serialization (including its save stamp)
                // and settle both tickets in order when that one write answers.
                last.equal_waiting.push(first.ticket);
                first.ticket = second.ticket;
                first.bytes = Rc::clone(&second.bytes);
                true
            });
        });
        self.advance();
        ticket
    }

    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }

    fn browser_saves(&self) -> bool {
        true
    }
}
