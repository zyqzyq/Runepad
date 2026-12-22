//! Editing rules that require more context than the generic bracket pairs.
use super::*;
use input::{IndentationRules, language_config::LanguageConfig, set_language_config};
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn configure(cx: &mut App) {
    // Let Kit handle tab width, a deeper following line, paired delimiters,
    // comment/string exclusion, multiple carets and the Enter undo transaction.
    static RULES: LazyLock<LanguageConfig> = LazyLock::new(|| {
        let mut indent = IndentationRules::default();
        indent.increase_indent_pattern = Some(Arc::new(
            Regex::new(
                r"(?x)
                (?: [\[\{(=] | => | && | \|\| | \?\? | [^+-][+-]
                  | ^\s*(?:\}\s*)?(?:else\s+)?(?:if|while|switch|for(?:\s+await)?)\s*
                    \((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)
                )\s*$",
            )
            .expect("static JavaScript indentation rule"),
        ));
        LanguageConfig::default().indentation_rules(indent)
    });
    for language in ["javascript", "typescript", "tsx"] {
        set_language_config(language, RULES.clone(), cx);
    }
}

impl Workspace {
    pub(super) fn jsx_typed(&self, event: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let key = &event.keystroke;
        let slash = match key.key_char.as_deref() {
            Some(">") => false,
            Some("/") => true,
            _ => return,
        };
        let editor = &self.tabs[self.layout.active].editor;
        if event.prefer_character_input
            || key.modifiers.control
            || key.modifiers.platform
            || key.modifiers.alt
            || !editor.focus_handle(cx).is_focused(w)
            || self.composing(cx)
        {
            return;
        }
        let state = editor.read(cx);
        if !matches!(state.language_name().as_ref(), "javascript" | "tsx")
            || !state.is_editable()
            || !state.selected_range().is_empty()
            || state.selections().len() != 1
            || state.text().len() >= LARGE
        {
            return;
        }
        let Some(name) = jsx_name(state, slash) else {
            return;
        };
        cx.stop_propagation();
        editor.update(cx, |state, cx| {
            let pos = state.cursor();
            if slash {
                state.replace(format!("/{name}>"), w, cx);
            } else {
                state.replace(format!("></{name}>"), w, cx);
                state.set_selected_range(pos + 1..pos + 1, cx);
            }
        });
    }
}

fn jsx_name(state: &EditorState, slash: bool) -> Option<String> {
    let pos = state.cursor();
    let text = state.text();
    let before = text.chars_at(pos).reversed().next()?;
    let mut after = text.chars_at(pos);
    let next = after.next();
    if slash {
        if before != '<' || next.is_some_and(|c| c == '>' || c.is_alphanumeric()) {
            return None;
        }
    } else if matches!(before, '/' | '=')
        || matches!(next, Some('>' | '('))
        || matches!(
            (next, after.next()),
            (Some('/'), Some('>')) | (Some('<'), Some('/'))
        )
    {
        return None;
    }

    // A half-typed opener is often an ERROR node. Parse a temporary Rope
    // snapshot with an anonymous closing tag. Its exact start and end must
    // belong to the same JSX element, never a string, comment or comparison.
    let mut candidate = text.clone();
    candidate.insert(pos, if slash { "/>" } else { "></>" });
    let parser = syntax::parse(
        &state.language_name(),
        &candidate,
        Duration::from_millis(10),
    )?;
    let close_at = if slash { pos - 1 } else { pos + 1 };
    let closing = parser
        .tree()?
        .root_node()
        .descendant_for_byte_range(close_at, close_at + 3)?;
    if closing.kind() != "jsx_closing_element" || closing.byte_range() != (close_at..close_at + 3) {
        return None;
    }
    let element = closing.parent()?;
    let opening = element.child_by_field_name("open_tag")?;
    if element.kind() != "jsx_element"
        || opening.has_error()
        || (!slash && opening.end_byte() != pos + 1)
    {
        return None;
    }
    match opening.child_by_field_name("name") {
        None if opening.byte_range().len() == 2 => Some(String::new()),
        Some(name) if name.end_byte() <= pos => Some(text.slice(name.byte_range()).to_string()),
        _ => None,
    }
}
