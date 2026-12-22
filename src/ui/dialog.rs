//! A modal dialog asking to confirm an action. See [`ConfirmDialog`] and
//! [`confirm`].

use std::cell::RefCell;
use std::rc::Rc;

use fluid::{listen, Context, ListenerOptions, Signal};
use fluid_macro::html;
use gloo_utils::window;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlElement, KeyboardEvent};

use crate::ui::button;

/// What a [`ConfirmDialog`] asks.
pub struct Confirm {
  /// Heading, the action, such as "Delete game".
  pub title: String,
  /// What it's done to, such as "game-1a2b3c4d".
  pub subject: String,
  /// What happens, such as "The saved game is gone for good."
  pub message: String,
  /// The confirming button's label, such as "Delete".
  pub confirm: &'static str,
  /// Shown in red: confirming destroys something.
  pub danger: bool,
  /// Runs once confirmed.
  pub on_confirm: Box<dyn FnOnce()>,
}

/// The words of an open [`ConfirmDialog`].
#[derive(Clone, Debug, PartialEq)]
struct Shown {
  title: String,
  subject: String,
  message: String,
  confirm: &'static str,
  danger: bool,
}

thread_local! {
  /// The page's dialog, once mounted ([`ConfirmDialog::new`]).
  static DIALOG: RefCell<Option<Rc<ConfirmDialog>>> = const { RefCell::new(None) };
}

/// Asks `request` in the page's [`ConfirmDialog`]. Does nothing before it's
/// built.
pub fn confirm(request: Confirm) {
  let dialog = DIALOG.with(|d| d.borrow().clone());
  if let Some(dialog) = dialog {
    dialog.ask(request);
  }
}

/// A modal dialog over a darkened, slightly blurred backdrop (the menus behind
/// recede), styled as the menus' panels: a small uppercase heading, the
/// subject and message, and **Cancel** and confirm buttons (the confirm button
/// in red text when `danger` is set). `Enter` confirms; `Escape` or a click on
/// the backdrop cancels. While open, it intercepts all keys except `Tab`.
///
/// One per page: build it once with [`Self::new`], append [`Self::element`],
/// and ask through [`confirm`].
pub struct ConfirmDialog {
  /// Backdrop and modal container mounted to the DOM.
  root: Element,
  /// Active prompt copy while open (`None` when closed).
  shown: Rc<Signal<Option<Shown>>>,
  /// Pending confirmation callback, cleared on close.
  on_confirm: RefCell<Option<Box<dyn FnOnce()>>>,
  /// Confirm button element, focused when the dialog opens.
  confirm_button: Element,
}

impl ConfirmDialog {
  /// Builds the page's dialog, owned by `ctx`.
  pub fn new(ctx: &Context) -> Rc<Self> {
    let shown: Rc<Signal<Option<Shown>>> = ctx.create_signal(None);
    let cell: Rc<RefCell<Option<std::rc::Weak<ConfirmDialog>>>> = Rc::new(RefCell::new(None));
    let this = {
      let cell = cell.clone();
      move || cell.borrow().as_ref().and_then(std::rc::Weak::upgrade)
    };
    let (root, confirm_button) = ctx.run(|| {
      let (show, hide) = (shown.clone(), shown.clone());
      let (title, subject, message, label) = (shown.clone(), shown.clone(), shown.clone(), shown.clone());
      let (danger, safe) = (shown.clone(), shown.clone());
      let on_cancel = this.clone();
      let cancel = button("Cancel", move |_| {
        if let Some(d) = on_cancel() {
          d.close(false);
        }
      });
      let on_yes = this.clone();
      let confirm_button = html! {
        button
          type="button"
          class:text-rose-400={ move || danger.with(|s| s.as_ref().is_some_and(|s| s.danger)) }
          class:text-white={ move || safe.with(|s| s.as_ref().is_some_and(|s| !s.danger)) }
        {
          { move || label.with(|s| s.as_ref().map_or("", |s| s.confirm).to_owned()) }
        }
      };
      listen::<Event>(&confirm_button, "click", ListenerOptions::new(), move |_| {
        if let Some(d) = on_yes() {
          d.close(true);
        }
      })
      .owned();
      let text = |shown: Rc<Signal<Option<Shown>>>, part: fn(&Shown) -> &String| {
        move || shown.with(|s| s.as_ref().map(|s| part(s).clone()).unwrap_or_default())
      };
      let (title, subject, message) = (text(title, |s| &s.title), text(subject, |s| &s.subject), text(message, |s| &s.message));
      let panel = html! {
        div
          role="alertdialog"
          aria-modal="true"
          aria-labelledby="confirm-dialog-title"
          aria-describedby="confirm-dialog-message"
          class="flex w-72 max-w-[calc(100vw-32px)] flex-col rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 text-white backdrop-blur-[10px]"
        {
          div id="confirm-dialog-title" class="py-2 text-xs font-semibold uppercase tracking-wide text-white/55" {
            { move || title() }
          }
          div class="flex min-w-0 flex-col py-2" {
            span class="truncate text-sm font-semibold text-white" { { move || subject() } }
            span id="confirm-dialog-message" class="text-[11px] leading-snug text-white/55" { { move || message() } }
          }
          div class="flex justify-end gap-2.5 py-2.5" {
            { cancel }
            { confirm_button.clone() }
          }
        }
      };
      // Presses on the panel aren't on the backdrop.
      listen::<Event>(&panel, "click", ListenerOptions::new(), |e| e.stop_propagation()).owned();
      let root = html! {
        div
          class="fixed inset-0 z-[70] place-items-center bg-black/20 backdrop-blur-[3px]"
          class:grid={ move || show.with(Option::is_some) }
          class:hidden={ move || hide.with(Option::is_none) }
        {
          { panel }
        }
      };
      let on_backdrop = this.clone();
      listen::<Event>(&root, "click", ListenerOptions::new(), move |_| {
        if let Some(d) = on_backdrop() {
          d.close(false);
        }
      })
      .owned();
      // First of all keys while open: the game, the builder and the menus
      // don't see them.
      let on_key = this.clone();
      listen::<KeyboardEvent>(&window(), "keydown", ListenerOptions::new().capture(), move |e| {
        let Some(d) = on_key() else { return };
        if !d.is_open() {
          return;
        }
        match e.key().as_str() {
          "Escape" => d.close(false),
          "Enter" => d.close(true),
          "Tab" => return,
          _ => {}
        }
        if e.key() != "Tab" {
          e.prevent_default();
        }
        e.stop_immediate_propagation();
      })
      .owned();
      (root, confirm_button)
    });
    let dialog = Rc::new(Self { root, shown, on_confirm: RefCell::new(None), confirm_button });
    *cell.borrow_mut() = Some(Rc::downgrade(&dialog));
    DIALOG.with(|d| *d.borrow_mut() = Some(dialog.clone()));
    dialog
  }

  /// Root element; append it to the DOM.
  pub fn element(&self) -> &Element {
    &self.root
  }

  /// Whether it's asking something.
  pub fn is_open(&self) -> bool {
    self.shown.with(Option::is_some)
  }

  /// Shows `request`, replacing any open one (which is cancelled).
  pub fn ask(&self, request: Confirm) {
    *self.on_confirm.borrow_mut() = Some(request.on_confirm);
    self.shown.set(Some(Shown {
      title: request.title,
      subject: request.subject,
      message: request.message,
      confirm: request.confirm,
      danger: request.danger,
    }));
    if let Some(button) = self.confirm_button.dyn_ref::<HtmlElement>() {
      let _ = button.focus();
    }
  }

  /// Closes it, running the action if `confirmed`.
  fn close(&self, confirmed: bool) {
    let action = self.on_confirm.borrow_mut().take();
    self.shown.set(None);
    if let (true, Some(action)) = (confirmed, action) {
      action();
    }
  }
}
