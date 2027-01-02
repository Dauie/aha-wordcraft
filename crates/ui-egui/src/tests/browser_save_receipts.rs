use super::*;

fn page_command(app: &mut WordApp, command: &str, params: Value) -> Value {
    let (request, _) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    match crate::control::handle(app, &crate::test_harness::context(), &request) {
        Reply::Done(reply) => reply,
        _ => panic!("page command did not return a reply"),
    }
}

#[test]
fn a_confirmed_overwrite_makes_the_other_open_copy_ask_before_close() {
    let (mut app, saves, outcomes) = retained_picker_app();
    let first = app.session.document_id();
    app.run("file.saveAs", json!({"path": "novel.docx"})).unwrap();
    finish_retained(&saves, &outcomes, saves.last(), Ended::Saved, None);
    app.settle_saves();
    let bytes = saves.0.file(std::path::Path::new("novel.docx")).expect("written DOCX");
    let remembered = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let history = remembered.clone();
    app.services.remember_browser_open = Some(Box::new(move |_, owner| history.borrow_mut().push(owner)));
    app.open_dialog();
    assert!(saves.0.answer_to(saves.last(), Picked::Contents(vec![("novel.docx".into(), bytes)])));
    app.poll_file_dialog().unwrap().unwrap();
    let duplicate = app.session.document_id();
    assert_ne!(first, duplicate);
    assert_eq!(&*remembered.borrow(), &[None]);
    assert!(!app.session.document_dirty(duplicate));

    app.show_document(first).unwrap();
    app.run("text.insert", json!({"text": "A new last line."})).unwrap();
    app.run("file.save", json!({})).unwrap();
    finish_retained(&saves, &outcomes, saves.last(), Ended::Saved, None);
    app.settle_saves();
    assert!(!app.session.document_dirty(first));
    app.show_document(duplicate).unwrap();
    assert!(body_text(&app).contains(UNSAVED));
    assert!(!body_text(&app).contains("A new last line."));
    app.run("file.close", json!({})).unwrap();
    assert_eq!(prompt(&app), Some("saveChanges"));
    assert!(app.session.is_open(duplicate), "the old copy still has work to keep");
}

#[test]
fn a_late_receipt_names_the_file_that_was_saved_not_the_document_on_screen() {
    let (mut app, saves, outcomes) = retained_picker_app();
    let first = app.session.document_id();
    app.run("file.saveAs", json!({"path": "novel.docx"})).unwrap();
    let ticket = saves.last();
    app.run("file.new", json!({})).unwrap();
    let second = app.session.document_id();
    assert_ne!(second, first);
    app.run("text.insert", json!({"text": "Second document is still unsaved"})).unwrap();
    finish_retained(&saves, &outcomes, ticket, Ended::Saved, None);
    app.settle_saves();
    assert_eq!(app.session.document_id(), second);
    assert!(app.session.dirty);
    assert!(!app.session.document_dirty(first));
    let status = status_text(&app).expect("save receipt visible");
    assert!(status.contains("Saved") && status.contains("novel.docx"), "the receipt must identify the file: {status:?}");
}

#[test]
fn a_confirmed_file_with_a_refused_comment_draft_is_not_reported_saved() {
    let (mut app, saves, outcomes) = retained_picker_app();
    let id = app.run("review.newComment", json!({"text": "Original comment."})).unwrap()["id"].as_u64().unwrap();
    let thread = craft::review::ThreadId(id);
    app.canvas.comments.editing = Some((thread, 0, "Refused draft.".into()));
    app.canvas.comment_draft_id = u32::try_from(id).ok();
    app.session.doc.settings.protection = Some("readOnly".into());
    app.run("file.saveAs", json!({"path": "novel.docx"})).unwrap();
    assert!(status_text(&app).is_some_and(|s| s.contains("protected")), "the draft was refused");
    finish_retained(&saves, &outcomes, saves.last(), Ended::Saved, None);
    app.settle_saves();
    assert!(saves.0.file(std::path::Path::new("novel.docx")).is_some());
    assert_eq!(app.canvas.comments.editing.as_ref().map(|(_, _, s)| s.as_str()), Some("Refused draft."));
    assert!(status_text(&app).is_some_and(|s| s.contains("protected")), "the write must not replace the refusal with Saved");
    assert!(app.document_unsaved());
    assert!(app.has_unsaved_documents(), "the page's leave guard must still hold");
    app.run("file.close", json!({})).unwrap();
    assert_eq!(prompt(&app), Some("saveChanges"));
}

#[test]
fn browser_macro_force_cannot_close_a_document_changed_by_an_earlier_step() {
    let (mut app, saves, outcomes) = retained_picker_app();
    let target = app.session.document_id();
    app.run("file.saveAs", json!({"path": "novel.docx"})).unwrap();
    finish_retained(&saves, &outcomes, saves.last(), Ended::Saved, None);
    app.settle_saves();
    assert!(!app.session.dirty);
    let define = page_command(
        &mut app,
        "tools.macros",
        json!({"define": {"name": "Change then close", "steps": [
            {"command": "text.insert", "params": {"text": "From the macro"}},
            {"command": "file.closeDocument", "params": {"id": target, "force": true}},
        ]}}),
    );
    assert_eq!(define["ok"], true, "{define}");
    let run = page_command(&mut app, "tools.macros", json!({"run": "Change then close"}));
    assert_eq!(run["ok"], false, "expected the close step to refuse unsaved work: {run}");
    assert!(run["error"].to_string().contains("unsaved changes"), "{run}");
    assert!(app.session.is_open(target));
    assert_eq!(app.session.document_id(), target);
    assert!(body_text(&app).contains(UNSAVED), "the pre-existing document survives");
}

#[test]
fn browser_macro_close_keeps_a_refused_comment_draft_in_the_background() {
    let (mut app, saves, outcomes) = retained_picker_app();
    let first = app.session.document_id();
    let draft = "Refused background draft.";
    let id = app.run("review.newComment", json!({"text": "Original comment."})).unwrap()["id"].as_u64().unwrap();
    app.canvas.comments.editing = Some((craft::review::ThreadId(id), 0, draft.into()));
    app.canvas.comment_draft_id = Some(u32::try_from(id).unwrap());
    app.session.doc.settings.protection = Some("readOnly".into());
    app.run("file.saveAs", json!({"path": "novel.docx"})).unwrap();
    assert!(status_text(&app).is_some_and(|s| s.contains("protected")), "the draft was refused");
    finish_retained(&saves, &outcomes, saves.last(), Ended::Saved, None);
    app.settle_saves();
    assert!(saves.0.file(std::path::Path::new("novel.docx")).is_some());
    assert!(!app.document_unsaved_by_id(first), "the document itself was saved and confirmed");

    app.run("file.new", json!({})).unwrap();
    let second = app.session.document_id();
    assert_ne!(first, second);
    assert!(app.document_has_comment_drafts(first));
    let addressed = |app: &mut WordApp, params: Value| {
        let (request, _) = ControlRequest::new("engine.execute", json!({"command": "tools.macros", "doc": first, "params": params}));
        match crate::control::handle(app, &crate::test_harness::context(), &request) {
            Reply::Done(reply) => reply,
            _ => panic!("page command did not return a reply"),
        }
    };
    let define = addressed(&mut app, json!({"define": {"name": "Close background", "steps": [{"command": "file.close", "params": {}}]}}));
    assert_eq!(define["ok"], true, "{define}");
    let run = addressed(&mut app, json!({"run": "Close background"}));
    assert_eq!(run["ok"], true, "the macro dispatched its close request: {run}");
    assert_eq!(run["result"]["steps"], 1);
    assert_eq!(app.session.document_id(), second);
    assert!(app.session.is_open(first), "the background document still has its refused draft");
    assert_eq!(app.parked[&first].comments.editing.as_ref().map(|(_, _, text)| text.as_str()), Some(draft));
}
