use super::*;
use component::menu::PopupMenu;

// A single active popup lets the pointer move across the title bar. Keep
// Kit's menu, submenus, keyboard bindings and editor action context.
pub(crate) struct TitleMenu {
    id: &'static str,
    popup: Entity<PopupMenu>,
    _dismiss: Subscription,
}

impl Workspace {
    pub(super) fn menu_trigger(
        &self,
        id: &'static str,
        label: &'static str,
        panel: Panel,
        tight: bool,
        p: Palette,
        cx: &Cx,
    ) -> impl IntoElement + use<> {
        let active = self.tabs[self.layout.active].id;
        let popup = self.title_menu.as_ref().filter(|menu| menu.id == id);
        let opened = popup.is_some();
        let owner = cx.weak_entity();
        let show = move |hover: bool, w: &mut Window, cx: &mut App| {
            let Ok(Some(builder)) = owner.update(cx, |s, cx| {
                if s.tabs.get(s.layout.active).is_none_or(|t| t.id != active)
                    || s.native_dialog
                    || s.composing(cx)
                    || (hover && s.title_menu.as_ref().is_none_or(|menu| menu.id == id))
                {
                    return None;
                }
                if !hover && opened {
                    s.title_menu = None;
                    s.tabs[s.layout.active].editor.focus_handle(cx).focus(w, cx);
                    cx.notify();
                    return None;
                }
                Some(s.menu(panel, cx))
            }) else {
                return;
            };
            // The builder reads Workspace, so release the update borrow first.
            let popup = PopupMenu::build(w, cx, |menu, w, cx| {
                builder(menu.accessibility_label(label), w, cx)
            });
            let _ = owner.update(cx, |s, cx| {
                let dismiss = cx.subscribe(&popup, |s, menu, _: &DismissEvent, cx| {
                    if s.title_menu.as_ref().is_some_and(|m| m.popup == menu) {
                        s.title_menu = None;
                        cx.notify();
                    }
                });
                popup.focus_handle(cx).focus(w, cx);
                s.title_menu = Some(TitleMenu {
                    id,
                    popup,
                    _dismiss: dismiss,
                });
                cx.notify();
            });
        };
        let press = show.clone();
        let keyboard = show.clone();
        div()
            .id((id, active))
            .relative()
            .flex_shrink_0()
            .occlude()
            .child(
                Button::new(id)
                    .ghost()
                    .small()
                    .h(px(30.))
                    .rounded(px(6.))
                    .text_color(p.ink)
                    .when(tight, |b| b.compact().px_1())
                    .label(label)
                    .aria_expanded(opened)
                    .selected(opened)
                    .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        press(false, w, cx);
                    })
                    .on_click(move |event, w, cx| {
                        if !matches!(event, ClickEvent::Mouse(_)) {
                            keyboard(false, w, cx);
                        }
                    }),
            )
            .on_hover(move |hovered, w, cx| {
                if *hovered {
                    show(true, w, cx);
                }
            })
            .when_some(popup, |el, menu| {
                el.child(deferred(
                    anchored()
                        .snap_to_window_with_margin(px(6.))
                        .child(div().top_1().occlude().child(menu.popup.clone())),
                ))
            })
    }
}
