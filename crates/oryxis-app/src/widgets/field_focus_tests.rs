//! The window root tells the terminal canvas that a text field has the
//! keyboard: a chord both could answer is the field's, on whichever side
//! of the pane the field is laid out.

use std::sync::{Arc, Mutex};

use iced::advanced::renderer::Headless as _;
use iced::advanced::{mouse, shell};
use iced::widget::{column, text_editor, text_input, Id};
use iced::{keyboard, window, Element, Event, Length, Size};
use iced::Widget as _;
use iced_runtime::user_interface::{Cache, UserInterface};
use oryxis_terminal::widget::{TerminalChordAction, TerminalState, TerminalView};

use super::ime_host;

const FIELD: &str = "field-focus-probe";

#[derive(Clone, Copy)]
enum Field {
    Input,
    Editor,
}

/// Whether select-all, pressed once, selected the terminal's buffer.
fn terminal_selects(field: Field, field_first: bool, focus: bool) -> bool {
    let term = Arc::new(Mutex::new(
        TerminalState::new_no_pty(80, 24).expect("a PTY-less terminal builds"),
    ));
    let content = text_editor::Content::new();
    let pane = iced::widget::canvas(
        TerminalView::<()>::new(Arc::clone(&term))
            .focused(true)
            .with_terminal_chords(Box::new(|_| Some(TerminalChordAction::SelectAll))),
    )
    .width(Length::Fill)
    .height(300)
    .boxed();
    let field: Element<'_, ()> = match field {
        Field::Input => text_input::<(), iced::Theme>("", "")
            .id(Id::new(FIELD))
            .on_input(|_| ())
            .boxed(),
        Field::Editor => text_editor(&content)
            .id(Id::new(FIELD))
            .on_action(|_| ())
            .boxed(),
    };
    let view = if field_first { column![field, pane] } else { column![pane, field] };

    let mut renderer = crate::renderer_probe::block_on(iced::Renderer::new(
        iced::advanced::renderer::Settings::default(),
        Some("vello-cpu"),
    ))
    .expect("vello-cpu renders headless");
    let mut ui = UserInterface::build(
        ime_host(view.boxed(), None),
        Size::new(800.0, 600.0),
        Cache::default(),
        &mut renderer,
    );
    if focus {
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::focusable::focus::<()>(Id::new(FIELD)),
        );
    }
    let key = keyboard::Key::Character("a".into());
    let mut messages = shell::Bus::new();
    let _ = ui.update(
        &window::Headless,
        &shell::Waker::noop(),
        &[Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyA),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::COMMAND,
            text: None,
            repeat: false,
        })],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut messages,
    );
    drop(ui);
    term.lock().unwrap().live_selection().is_some()
}

#[test]
fn a_focused_field_keeps_select_all_from_the_terminal() {
    for field in [Field::Input, Field::Editor] {
        for field_first in [true, false] {
            assert!(!terminal_selects(field, field_first, true));
        }
    }
}

#[test]
fn an_unfocused_field_leaves_select_all_to_the_terminal() {
    for field in [Field::Input, Field::Editor] {
        for field_first in [true, false] {
            assert!(terminal_selects(field, field_first, false));
        }
    }
}
