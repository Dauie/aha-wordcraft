//! Keys that arrive together in one slow frame of a browser do what they do when each has a frame of its own.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use craft::ui::shell::embed;
use egui::{Event, Key, Modifiers};

use crate::{Services, WordApp};
use wordcraft_engine::Session;

/// The editor with a blank page, run frame by frame as the browser's shell runs it.
struct Page {
    ctx: egui::Context,
    app: WordApp,
    keys_after_hook: Vec<Key>,
}

impl Page {
    fn new() -> Self {
        let app = WordApp::new(Session::new(wordcraft_doc::Document::new()), Services::default());
        let mut page = Self { ctx: crate::test_harness::context(), app, keys_after_hook: Vec::new() };
        page.frames(6);
        let ctx = page.ctx.clone();
        page.app.canvas.focus_page(&ctx);
        page.frames(3);
        assert!(page.app.canvas.focused(&ctx), "the page has the keyboard");
        page
    }

    fn frame(&mut self, events: Vec<Event>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let mut raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let app = &mut self.app;
        embed::before_input(&self.ctx, |out| app.frame_input(out));
        app.hand_over_keys(&self.ctx, &mut raw);
        self.keys_after_hook.clear();
        self.keys_after_hook.extend(raw.events.iter().filter_map(|event| match event {
            Event::Key { key, pressed: true, .. } => Some(*key),
            _ => None,
        }));
        self.ctx
            .run_ui(raw, |ui| {
                crate::test_harness::logic(ui.ctx(), app);
                app.ui(ui);
            })
            .drop_without_applying_deltas();
    }

    fn frames(&mut self, count: usize) {
        (0..count).for_each(|_| self.frame(Vec::new()));
    }

    /// Gives the window all of `strokes`, together in one frame or each with frames of its own.
    fn give(&mut self, strokes: &[Vec<Event>], together: bool) {
        if together {
            self.frame(strokes.concat());
            self.frames(16);
            return;
        }
        for stroke in strokes {
            self.frame(stroke.clone());
            self.frames(6);
        }
    }

    fn text(&self) -> String {
        self.app.session.doc.plain_text(wordcraft_doc::StoryRef::Body)
    }
}

fn stroke(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec()
}

fn letters(text: &str) -> Vec<Event> {
    text.chars().map(|letter| Event::Text(letter.to_string())).collect()
}

#[test]
fn a_word_typed_right_after_ctrl_f_goes_into_the_search() {
    for together in [false, true] {
        let mut page = Page::new();
        page.give(&[letters("Plan"), stroke(Key::F, Modifiers::COMMAND), letters("needle")], together);
        assert_eq!(page.app.nav_query, "needle", "together: {together}");
        assert_eq!(page.text(), "Plan", "together: {together}");
    }
}

#[test]
fn lines_typed_at_once_keep_every_letter() {
    let [paused, at_once] = [false, true].map(|together| {
        let mut page = Page::new();
        let enter = || stroke(Key::Enter, Modifiers::NONE);
        page.give(&[letters("one"), enter(), letters("two"), enter(), letters("three")], together);
        page.text()
    });
    // AutoCorrect capitalizes the preceding paragraph when Return commits it.
    assert_eq!(paused.split_whitespace().collect::<Vec<_>>(), ["One", "Two", "three"]);
    assert_eq!(at_once, paused);
}

#[test]
fn end_tab_and_return_reach_the_page_in_their_input_frames() {
    use wordcraft_doc::Pos;

    let mut page = Page::new();
    page.give(&[letters("abcdef")], false);
    let caret = page.app.session.layout().caret(&Pos::body(0, 1)).expect("first line caret");
    let at = crate::canvas::page_to_screen(&mut page.app, caret.page, caret.x, caret.top + caret.height / 2.0).expect("first line is visible");
    let mut events = vec![Event::PointerMoved(at)];
    events.extend([true, false].map(|pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }));
    events.extend(stroke(Key::End, Modifiers::NONE));
    page.frame(events);
    assert_eq!(page.keys_after_hook, [Key::End], "the app hook leaves End in the clicked frame");
    // Craft's pointer handling defers the tail after the press to this pass.
    page.frame(Vec::new());
    assert_eq!(page.app.session.sel.focus, Pos::body(0, 6), "End moves the caret past the whole line, not to the clicked character");
    page.frame(stroke(Key::Tab, Modifiers::NONE));
    assert_eq!(page.keys_after_hook, [Key::Tab]);
    assert!(page.app.canvas.focused(&page.ctx));
    assert_eq!(page.text(), "abcdef\t", "one standalone Tab is typed immediately");
    page.frame(stroke(Key::Enter, Modifiers::NONE));
    assert_eq!(page.keys_after_hook, [Key::Enter]);
    assert_eq!(page.app.session.sel.focus, Pos::body(1, 0), "Return starts exactly one new paragraph immediately");
}
