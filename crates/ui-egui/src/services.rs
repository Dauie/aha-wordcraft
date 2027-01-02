/// Shows the selected printer's driver dialog, owned by the requesting viewport.
pub type PrintProperties = Box<dyn Fn(&mut craft::print::Job, &egui::Context, egui::ViewportId) -> Result<bool, String>>;

/// A physical form advertised by a system queue. CUPS also supplies its exact submission key.
pub struct PrintPaper {
    pub name: String,
    pub size: (f32, f32),
    pub media: Option<String>,
}

/// A browser save-picker outcome, queued in completion order. Its ordinary file answer still
/// comes from the files service under this ticket.
pub struct CompletedBrowserSave {
    pub ticket: craft::host::PickId,
    /// The open document whose file was successfully replaced, including by an export of itself.
    pub displaced: Option<u64>,
    /// Next picker suggestion, not the identity of the file that was written.
    pub suggested_name: Option<String>,
    /// The browser picked a file but never confirmed a write; it may have emptied these files.
    pub picker_unwritten: Option<Vec<u64>>,
}

pub struct BrowserSaveQuestion {
    pub waiting: Box<dyn Fn() -> bool>,
    pub answer: Box<dyn Fn(bool)>,
}

pub struct BrowserSavePlan<'a> {
    pub document: u64,
    pub name: &'a str,
    /// Plain Save stays distinct from Save As even when the document has not yet picked a file.
    pub plain: bool,
    /// For default options only: edits or password changes make another snapshot, even under the same name.
    pub same: Option<(u64, u64)>,
}

pub type BrowserPrepareSave = Box<dyn Fn(BrowserSavePlan<'_>)>;
pub type BrowserRememberOpen = Box<dyn Fn(craft::host::PickId, Option<(u64, u64)>)>;

/// Platform services injected by the host. Files, the clipboard, animations and preferences
/// reach the app through the framework's host, not through here.
#[derive(Default)]
pub struct Services {
    /// Printing: the print job layer over the host's jobs (desktop printers, the browser's print
    /// dialog on the web).
    pub print: Option<craft::print::spool::Spool>,
    /// Windows: per-job printer properties. The host resolves the viewport's native owner.
    pub print_properties: Option<PrintProperties>,
    /// Reads the selected queue's forms on a worker. Browser hosts leave this unset.
    pub print_papers: Option<fn(&str) -> Vec<PrintPaper>>,
    /// Web: told whether the document has unsaved changes after each pass, for the browser's
    /// leave-page guard (`beforeunload` runs between frames and can't ask the app).
    pub on_dirty: Option<Box<dyn Fn(bool)>>,
    /// Standalone web only: take the retained-file picker outcomes since the previous frame.
    pub take_browser_saves: Option<Box<dyn Fn() -> Vec<CompletedBrowserSave>>>,
    /// A parent page owns the file and its existing delivery protocol.
    pub parent_page_saves: bool,
    pub prepare_browser_save: Option<BrowserPrepareSave>,
    pub browser_save_question: Option<BrowserSaveQuestion>,
    pub advance_browser_saves: Option<Box<dyn Fn()>>,
    pub remember_browser_open: Option<BrowserRememberOpen>,
    /// Whether the standalone picker retained a file for this document.
    pub has_browser_file: Option<Box<dyn Fn(u64) -> bool>>,
    /// Web: keep a font the user added (stored file name, original bytes) for the next visit
    /// (#582). Desktop fonts are stored by the font database itself, in the app's font folder.
    pub store_font: Option<Box<dyn Fn(&str, &[u8])>>,
    /// Web: forget a stored font (its stored file name) once the user removes it.
    pub forget_font: Option<Box<dyn Fn(&str)>>,
    /// Desktop: refresh the picker catalog after the private font store gains or loses a file.
    pub refresh_user_fonts: Option<Box<dyn Fn()>>,
    /// Web: request browser to query and load local installed fonts (`window.queryLocalFonts()`).
    pub load_system_fonts: Option<Box<dyn Fn(std::collections::BTreeSet<String>)>>,
    /// Desktop: File › Options › General › Make WordCraft the default for Word documents (#295),
    /// only from that button (never a programmatic command). Windows opens the Settings app's
    /// Default apps page (apps can't set defaults themselves); Linux and BSD set it with
    /// `xdg-mime`. `None` (web, macOS) hides the button; macOS shows how to do it in Finder
    /// instead. An error means nothing changed.
    #[cfg(not(target_arch = "wasm32"))]
    pub make_default_app: Option<Box<dyn Fn() -> Result<craft::platform::default_app::DefaultApp, craft::platform::default_app::DefaultAppError>>>,
    /// Desktop: the app's own user templates folder (`Templates` in the settings folder, #2852),
    /// used while File › Options names none. File › New lists personal templates from it and Save
    /// as Word Template starts in it. `None` (web) hides personal templates.
    pub templates_dir: Option<std::path::PathBuf>,
    /// Files the system asked the app to open, and files dropped on a window, read once per frame.
    pub intake: Option<craft::platform::open::FileIntake>,
    /// Desktop (Linux/BSD): publish `text` to the X11/Wayland primary selection (#6473).
    pub set_primary_text: Option<Box<dyn Fn(&str) -> bool>>,
}
