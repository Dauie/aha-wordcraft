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
}

impl Page {
    fn new() -> Self {
        let app = WordApp::new(Session::new(wordcraft_doc::Document::new()), Services::default());
        let mut page = Self { ctx: crate::test_harness::context(), app };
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
    assert_eq!(paused.split_whitespace().collect::<Vec<_>>(), ["one", "two", "three"]);
    assert_eq!(at_once, paused);
}
