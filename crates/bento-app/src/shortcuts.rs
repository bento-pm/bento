//! The list of keyboard shortcuts, opened with ? as in Linear.

use rune::{El, col, el, row};

use crate::state::State;
use crate::theme::{HAIRLINE, MINI_MEDIUM, SECTION, Theme, UI, radius};
use crate::ui::{Tone, button, label};

/// What each key does, in the order they are shown.
const SHORTCUTS: &[(&str, &str)] = &[
    ("⌘ K", "Open the command palette"),
    ("/", "Search"),
    ("C", "Create an issue"),
    ("G then I", "Go to Inbox"),
    ("G then P", "Go to Projects"),
    ("G then C", "Go to cycles"),
    ("G then S", "Go to settings"),
    ("J / K", "Next or previous issue"),
    ("X", "Check the issue"),
    ("Enter", "Open the issue"),
    ("S", "Change the status"),
    ("P", "Change the priority"),
    ("A", "Change the assignee"),
    ("L", "Change the labels, on an issue"),
    ("Alt ← / →", "Move a card on the board"),
    ("Esc", "Close, or uncheck the issues"),
    ("?", "Show these shortcuts"),
];

pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    if !s.shortcuts {
        return;
    }
    let lines = SHORTCUTS.iter().map(|(keys, what)| {
        let chip = row().px(6.0).h(22.0).center_y().radius(radius::SMALL).fill(t.control).child(label(
            *keys,
            MINI_MEDIUM,
            t.text,
        ));
        row()
            .h(32.0)
            .gap(12.0)
            .center_y()
            .role("listitem")
            .label(format!("{keys}: {what}"))
            .child(label(*what, UI, t.text_secondary).grow(1.0).min_w(0.0))
            .child(chip.a11y_hidden())
    });
    let close =
        button(t, "Close", Tone::Secondary, true).key("shortcuts-close").on_press(|s: &mut State| s.shortcuts = false);
    let top = (window.1 * 0.1).clamp(16.0, 96.0);
    let panel = col()
        .key("shortcuts")
        .w(420.0_f32.min(window.0 - 32.0))
        .max_h(window.1 - top - 16.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label("Keyboard shortcuts")
        .modal(true, |s: &mut State| s.shortcuts = false)
        .child(
            row()
                .h(52.0)
                .px(16.0)
                .center_y()
                .child(label("Keyboard shortcuts", SECTION, t.title).role("heading").level(2).grow(1.0))
                .child(close),
        )
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(
            col()
                .key("shortcuts-list")
                .px(16.0)
                .py(8.0)
                .min_h(0.0)
                .role("list")
                .scroll(rune::ScrollSpec { stick_bottom: false })
                .children(lines),
        );
    layer.push(
        col()
            .key("shortcuts-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(window.0, window.1)
            .items_center()
            .pt(top)
            .fill(t.overlay)
            .child(t.raise_high(panel)),
    );
}
