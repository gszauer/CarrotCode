//! The app's questions and small windows, one at a time on the window's dialog host: save changes, reload a file
//! changed on disk, errors and Go To Line. (Preferences is its own window: `prefs`.)

use crate::app::{CarrotApp, Prompt};
use craft::quit::{CloseAnswer, CloseScope};
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::{
    Alert, Dialog, DialogHost, DialogId, DialogResult, DialogStack, HostedAlert, PromptChoice, StackDialog, StandardPrompt, UnsavedChangesDialog,
    dialog_id,
};
use craft::ui::display::Text;
use craft::ui::runtime::env::WindowKey;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::shell::WindowDialogs;
use craft::ui::text::TextField;
use egui::Ui;

/// Opens the next queued prompt and applies the answer of the open one.
pub fn show(app: &mut CarrotApp, ui: &mut Ui) {
    let dialogs = WindowDialogs::of(ui.ctx(), &WindowKey::main());
    dialogs.with(|host| {
        if app.active_prompt.is_none() && !app.prompts.is_empty() {
            let prompt = app.prompts.remove(0);
            open(app, host, &prompt);
            app.active_prompt = Some(prompt);
        }
        take(app, host);
    });
}

fn doc_name(app: &CarrotApp, doc: u64) -> String {
    app.ws.docs.get(&doc).map_or_else(|| "the document".to_owned(), |d| d.title())
}

fn open(app: &CarrotApp, host: &mut DialogHost, prompt: &Prompt) {
    match prompt {
        Prompt::SaveChanges { doc, .. } => {
            let scope = if app.closing.quit { CloseScope::Quit } else { CloseScope::Close };
            let remaining = app.closing.tabs.len().saturating_sub(1);
            // Moonlighter (Linux) asks Save / Don't Save / Cancel like its own apps, not Windows' Yes / No / Cancel
            host.open(UnsavedChangesDialog::new(scope, doc_name(app, *doc)).remaining(remaining).document_wording(cfg!(target_os = "linux")));
        }
        Prompt::Reload { doc } => {
            let name = doc_name(app, *doc);
            host.open(
                StandardPrompt::custom(format!("\"{name}\" was changed by another program, and it has unsaved changes here."))
                    .title("File Changed")
                    .paragraph("Reload it and lose the changes made here?")
                    .button(PromptChoice::Proceed, "Reload")
                    .button(PromptChoice::Cancel, "Keep My Changes"),
            );
        }
        Prompt::Missing { doc } => {
            let name = doc_name(app, *doc);
            host.open(
                StandardPrompt::custom(format!("\"{name}\" no longer exists on disk."))
                    .title("File Missing")
                    .paragraph("Keep it open? It stays marked as unsaved, and Save writes it again.")
                    .button(PromptChoice::Proceed, "Keep")
                    .button(PromptChoice::Cancel, "Close"),
            );
        }
        Prompt::Error { title, message } => {
            host.open(HostedAlert::new(Alert::new(title.clone(), message.clone())));
        }
        Prompt::GoToLine { text } => {
            let lines = app.ws.active_doc().map_or(1, |d| d.doc.len_lines());
            host.open(GoToLine { text: text.clone(), lines });
        }
    }
}

fn take(app: &mut CarrotApp, host: &mut DialogHost) {
    let Some(prompt) = app.active_prompt.take() else { return };
    match prompt {
        Prompt::SaveChanges { tab, doc } => match host.take::<UnsavedChangesDialog>() {
            Some(DialogResult::Ok(answer)) => {
                let save = match answer.answer {
                    CloseAnswer::Save => Some(true),
                    CloseAnswer::DontSave => Some(false),
                    _ => None,
                };
                app.answer_save(tab, doc, save);
            }
            Some(_) => app.answer_save(tab, doc, None),
            None => app.active_prompt = Some(Prompt::SaveChanges { tab, doc }),
        },
        Prompt::Reload { doc } => match host.take::<StandardPrompt>() {
            Some(result) => {
                if result.ok().is_some_and(|a| a.choice == PromptChoice::Proceed) {
                    app.reload_doc(doc, None);
                }
            }
            None => app.active_prompt = Some(Prompt::Reload { doc }),
        },
        Prompt::Missing { doc } => match host.take::<StandardPrompt>() {
            Some(result) => {
                if !result.ok().is_some_and(|a| a.choice == PromptChoice::Proceed) {
                    let tabs = app.ws.tabs_of(doc);
                    for tab in tabs {
                        app.force_close(tab);
                    }
                }
            }
            None => app.active_prompt = Some(Prompt::Missing { doc }),
        },
        Prompt::Error { title, message } => {
            if host.take::<HostedAlert>().is_none() {
                app.active_prompt = Some(Prompt::Error { title, message });
            }
        }
        Prompt::GoToLine { text } => match host.take::<GoToLine>() {
            Some(DialogResult::Ok(text)) => {
                app.go_to_line(&text);
            }
            Some(_) => app.focus_editor = true,
            None => app.active_prompt = Some(Prompt::GoToLine { text }),
        },
    }
}

/// Shows `dialog` with OK and Cancel (or one Close button) and maps its close to a result.
fn run_dialog<T>(ui: &mut Ui, title: &'static str, buttons: &[(&'static str, DialogRole)], body: impl FnMut(&mut Ui) -> Option<T>, accept: impl FnOnce() -> T) -> Option<DialogResult<T>> {
    let mut open = true;
    let mut body = body;
    let mut early = None;
    let shown = Dialog::new(title)
        .opened(Bind::bound(&mut open))
        .buttons(buttons.iter().map(|(label, role)| FooterButton::new(*label, *role)))
        .show(ui, |ui, _| {
            if let Some(v) = body(ui) {
                early = Some(v);
            }
        });
    if let Some(v) = early {
        return Some(DialogResult::Ok(v));
    }
    match shown.output.picked.map(|i| buttons.get(i).map(|b| b.1)) {
        Some(Some(DialogRole::Accept)) => Some(DialogResult::Ok(accept())),
        Some(_) => Some(DialogResult::Cancel),
        None if !open || shown.output.closed.is_some() => Some(DialogResult::Cancel),
        None => None,
    }
}

struct GoToLine {
    text: String,
    lines: usize,
}

impl StackDialog for GoToLine {
    type Result = String;

    fn id(&self) -> DialogId {
        dialog_id("carrot.goToLine")
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<String>> {
        let lines = self.lines;
        let text = &mut self.text;
        let mut submitted = false;
        let result = run_dialog(
            ui,
            "Go To Line",
            &[("Go", DialogRole::Accept), ("Cancel", DialogRole::Cancel)],
            |ui| {
                Text::new(format!("Line number (1 - {lines}), optionally line:column")).show(ui);
                let field = TextField::new("Line", Bind::bound(&mut *text)).select_on_focus().width_chars(16).submits().show(ui);
                submitted |= field.submitted;
                None::<()>
            },
            || (),
        );
        if submitted {
            return Some(DialogResult::Ok(self.text.clone()));
        }
        result.map(|r| match r {
            DialogResult::Ok(()) => DialogResult::Ok(self.text.clone()),
            _ => DialogResult::Cancel,
        })
    }
}
