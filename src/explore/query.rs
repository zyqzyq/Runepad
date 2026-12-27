//! One-row text fields for line-based searches and log filters.
use super::*;
use component::{Sizable, input::Textarea};

// Kit's single-line Input strips tabs from both selections and pasted text.
// Each caller validates the committed query against its own byte limit.
pub(crate) fn query_field(
    seed: String,
    hint: &'static str,
    w: &mut Window,
    cx: &mut Cx,
) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(w, cx)
            .auto_grow(1, 1)
            .soft_wrap(false)
            .searchable(false)
            .default_value(seed)
            .placeholder(hint)
    })
}

pub(crate) fn query_value(field: &TextareaState, max: usize) -> Option<SharedString> {
    // Check the rope before allocating a string for an oversized paste.
    if field.text().len() > max || field.text().lines_len() > 1 {
        return None;
    }
    let value = field.value();
    (!value.contains('\r')).then_some(value)
}

fn move_query_focus(s: &Workspace, backwards: bool, w: &mut Window, cx: &mut Cx) {
    cx.stop_propagation();
    if s.composing(cx) {
        return;
    }
    if s.explore.visible() {
        // A textarea handles Tab as indentation. Route it to the same Kit
        // root actions as the buttons so the dialog's focus trap also wraps
        // from this field. Kit registers these actions by name only.
        let name = if backwards {
            "root::TabPrev"
        } else {
            "root::Tab"
        };
        if let Ok(action) = cx.build_action(name, None) {
            w.dispatch_action(action, cx);
        }
    } else if backwards {
        w.focus_prev(cx);
    } else {
        w.focus_next(cx);
    }
}

pub(crate) fn query_view(
    id: &'static str,
    input: &Entity<TextareaState>,
    label: &'static str,
    readonly: bool,
    cx: &mut Cx,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| {
            move_query_focus(s, false, w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| {
            move_query_focus(s, true, w, cx);
        }))
        .child(
            Textarea::new(input)
                .accessibility_id(id)
                .role(Role::TextInput)
                .aria_label(label)
                .readonly(readonly)
                .small(),
        )
}
