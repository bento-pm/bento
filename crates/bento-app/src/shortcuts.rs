//! The list of keyboard shortcuts, opened with ? as in Linear.

use rune::{El, col, el, row};

use crate::state::State;
use crate::theme::{HAIRLINE, MINI_MEDIUM, SECTION, Theme, UI, radius};
use crate::ui::{Tone, button, label};

/// What each key does, in the order they are shown.
fn shortcuts() -> [(&'static str, &'static str); 25] {
    [
        ("⌘ K", t!("shortcuts.open-palette")),
        ("/", t!("shortcuts.search")),
        ("C", t!("shortcuts.create-issue")),
        (t!("shortcuts.keys-go-attention"), t!("shortcuts.go-attention")),
        (t!("shortcuts.keys-go-inbox"), t!("shortcuts.go-inbox")),
        (t!("shortcuts.keys-go-projects"), t!("shortcuts.go-projects")),
        (t!("shortcuts.keys-go-cycles"), t!("shortcuts.go-cycles")),
        (t!("shortcuts.keys-go-settings"), t!("shortcuts.go-settings")),
        ("J / K", t!("shortcuts.next-previous")),
        ("X", t!("shortcuts.check")),
        ("Enter", t!("shortcuts.open")),
        ("S", t!("shortcuts.change-status")),
        ("P", t!("shortcuts.change-priority")),
        ("A", t!("shortcuts.change-assignee")),
        ("L", t!("shortcuts.change-labels")),
        ("H", t!("shortcuts.snooze")),
        ("⇧ H", t!("shortcuts.remind")),
        ("F", t!("shortcuts.filter")),
        ("⇧ V", t!("shortcuts.display")),
        ("⌘ B", t!("shortcuts.board")),
        ("Space", t!("shortcuts.peek")),
        ("T", t!("shortcuts.fold-group")),
        ("Alt ← / →", t!("shortcuts.move-card")),
        ("Esc", t!("shortcuts.close")),
        ("?", t!("shortcuts.show")),
    ]
}

pub fn dialog(s: &State, t: &Theme, window: (f32, f32), layer: &mut Vec<El>) {
    if !s.shortcuts {
        return;
    }
    let lines = shortcuts().into_iter().map(|(keys, what)| {
        let chip = row().px(6.0).h(22.0).center_y().radius(radius::SMALL).fill(t.control).child(label(
            keys,
            MINI_MEDIUM,
            t.text,
        ));
        row()
            .h(32.0)
            .gap(12.0)
            .center_y()
            .role("listitem")
            .label(t!("shortcuts.line", keys = keys, what = what))
            .child(label(what, UI, t.text_secondary).grow(1.0).min_w(0.0))
            .child(chip.a11y_hidden())
    });
    let close = button(t, t!("common.close"), Tone::Secondary, true)
        .key("shortcuts-close")
        .on_press(|s: &mut State| s.shortcuts = false);
    let top = (window.1 * 0.1).clamp(16.0, 96.0);
    let panel = col()
        .key("shortcuts")
        .w(420.0_f32.min(window.0 - 32.0))
        .max_h(window.1 - top - 16.0)
        .radius(radius::DIALOG)
        .fill(t.raised)
        .border(HAIRLINE, t.border_solid)
        .role("dialog")
        .label(t!("shortcuts.title"))
        .modal(true, |s: &mut State| s.shortcuts = false)
        .child(
            row()
                .h(52.0)
                .px(16.0)
                .center_y()
                .child(label(t!("shortcuts.title"), SECTION, t.title).role("heading").level(2).grow(1.0))
                .child(close),
        )
        .child(el().w_full().h(HAIRLINE).fill(t.border).a11y_hidden())
        .child(
            col()
                .key("shortcuts-list")
                .px(16.0)
                .py(8.0)
                .min_h(0.0)
                .shrink()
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
