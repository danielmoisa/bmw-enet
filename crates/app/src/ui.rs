//! The GPUI screens: the connect form first, then the fault table with an
//! expandable details panel per fault.

use std::sync::Arc;

use gpui_kit::base::{IndexPath, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Sizable as _, TITLE_BAR_HEIGHT, TitleBar,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    label::Label,
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};
use gpui_kit::*;

use crate::{
    Fault, FaultDetails, Shared, VehicleInfo, code_hex, fault_details, op_connect, op_disconnect,
    op_read_faults, parse_target, status_label,
};

const DEFAULT_HOST: &str = "172.25.224.1:6801";
const DEFAULT_TARGET: &str = "0x12";
const DEFAULT_STATUS: &str = "enter connection details and press Connect";
const HSFZ: &str = "HSFZ";
const DOIP: &str = "DoIP";

/// Which screen is up. The only way back to `Connect` is Disconnect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Connect,
    Faults,
}

/// The whole UI: connection form, live session, and the fault table.
pub struct AppModel {
    shared: Arc<Shared>,
    host: Entity<InputState>,
    target: Entity<InputState>,
    select: Entity<SelectState<SearchableVec<String>>>,
    screen: Screen,
    status: String,
    /// True when `status` reports a failure rather than progress.
    status_error: bool,
    vehicle: Option<VehicleInfo>,
    faults: Vec<Fault>,
    /// The fault whose details panel is open, as `(addr, code)`.
    details_key: Option<(u16, u32)>,
    details: Option<Result<FaultDetails, String>>,
    details_loading: bool,
    connecting: bool,
    reading: bool,
    target_error: Option<String>,
}

impl AppModel {
    pub fn new(shared: Arc<Shared>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).default_value(DEFAULT_HOST));
        let target = cx.new(|cx| InputState::new(window, cx).default_value(DEFAULT_TARGET));
        let select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(vec![HSFZ.to_string(), DOIP.to_string()]),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        Self {
            shared,
            host,
            target,
            select,
            screen: Screen::Connect,
            status: DEFAULT_STATUS.to_string(),
            status_error: false,
            vehicle: None,
            faults: Vec::new(),
            details_key: None,
            details: None,
            details_loading: false,
            connecting: false,
            reading: false,
            target_error: None,
        }
    }

    /// The protocol currently chosen in the picker, as the core spells it.
    fn protocol(&self, cx: &App) -> &'static str {
        let label = self.select.read(cx).selected_value().cloned();
        match label.as_deref() {
            Some(l) if l.eq_ignore_ascii_case(DOIP) => "doip",
            _ => "hsfz",
        }
    }

    fn set_status(&mut self, status: impl Into<String>, error: bool) {
        self.status = status.into();
        self.status_error = error;
    }

    /// Validate the target, then connect on the tokio runtime and swap screens
    /// once the gateway has identified itself.
    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting {
            return;
        }
        let raw = self.target.read(cx).value().to_string();
        let target = match parse_target(&raw) {
            Ok(target) => {
                self.target_error = None;
                target
            }
            Err(err) => {
                self.target_error = Some(err);
                cx.notify();
                return;
            }
        };

        let host = self.host.read(cx).value().to_string();
        let protocol = self.protocol(cx);
        let shared = self.shared.clone();
        self.connecting = true;
        self.set_status(format!("connecting to {host}…"), false);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = shared
                .rt
                .spawn(op_connect(shared.clone(), host, protocol, target))
                .await
                .unwrap_or_else(|err| Err(err.to_string()));
            this.update(cx, |model, cx| {
                model.connecting = false;
                match result {
                    Ok(vehicle) => {
                        model.vehicle = Some(vehicle);
                        model.faults.clear();
                        model.details_key = None;
                        model.details = None;
                        model.screen = Screen::Faults;
                        model.set_status("connected — press Read faults", false);
                    }
                    Err(err) => model.set_status(format!("connect failed: {err}"), true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Read DTCs from every ECU that answers and rebuild the table.
    fn read_faults(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.reading = true;
        self.set_status("reading faults…", false);
        cx.notify();

        let shared = self.shared.clone();
        cx.spawn(async move |this, cx| {
            let result = shared
                .rt
                .spawn(op_read_faults(shared.clone()))
                .await
                .unwrap_or_else(|err| Err(err.to_string()));
            this.update(cx, |model, cx| {
                model.reading = false;
                match result {
                    Ok(faults) => {
                        let mut ecus: Vec<&str> = faults.iter().map(|f| f.ecu.as_str()).collect();
                        ecus.sort_unstable();
                        ecus.dedup();
                        let ecu_count = ecus.len();
                        let count = faults.len();
                        model.faults = faults;
                        model.details_key = None;
                        model.details = None;
                        model.set_status(
                            if count == 0 {
                                "no DTCs reported by any scanned ECU".to_string()
                            } else {
                                format!("{count} fault(s) across {ecu_count} ECU(s)")
                            },
                            false,
                        );
                    }
                    Err(err) => model.set_status(format!("read failed: {err}"), true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Drop the session, clear everything, and return to the connect form.
    fn disconnect(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        self.screen = Screen::Connect;
        self.vehicle = None;
        self.faults.clear();
        self.details_key = None;
        self.details = None;
        self.details_loading = false;
        self.connecting = false;
        self.reading = false;
        self.set_status(DEFAULT_STATUS, false);
        cx.notify();

        cx.spawn(async move |_, _| {
            shared.rt.spawn(op_disconnect(shared.clone())).await.ok();
        })
        .detach();
    }

    /// Open the details panel for `(addr, code)`, or close it if already open.
    /// The lookup runs off the UI thread: the fault DB is tens of megabytes.
    fn toggle_details(&mut self, key: (u16, u32), cx: &mut Context<Self>) {
        if self.details_key == Some(key) {
            self.details_key = None;
            self.details = None;
            self.details_loading = false;
            cx.notify();
            return;
        }

        self.details_key = Some(key);
        self.details = None;
        self.details_loading = true;
        cx.notify();

        let (addr, code) = key;
        cx.spawn(async move |this, cx| {
            let task = cx
                .background_executor()
                .spawn(async move { fault_details(addr, code) });
            let result = task.await;
            this.update(cx, |model, cx| {
                model.details_loading = false;
                model.details = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Open the browser on a fault-code search — the offline DB has no
    /// workshop instructions, the web does.
    fn search_online(code: u32) {
        let url = format!("https://www.duckduckgo.com/search?q=BMW%20{code:06X}%20fault%20code");
        if let Err(err) = open::that_detached(&url) {
            eprintln!("could not open a browser: {err}");
        }
    }

    fn render_connect(&self, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let panel = cx.theme().popover;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;

        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(Label::new("BMW ENET diagnostics"))
            .child(Label::new("OBD over Ethernet").text_color(muted))
            .child(
                div()
                    .v_flex()
                    .w_96()
                    .p_6()
                    .gap_4()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .bg(panel)
                    .child(
                        div()
                            .v_flex()
                            .gap_2()
                            .child(Label::new("Host"))
                            .child(Input::new(&self.host)),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_2()
                            .child(Label::new("Target ECU (hex)"))
                            .child(Input::new(&self.target))
                            .children(
                                self.target_error
                                    .as_ref()
                                    .map(|err| Label::new(err.clone()).text_color(danger)),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_2()
                            .child(Label::new("Protocol"))
                            .child(Select::new(&self.select).w_full()),
                    )
                    .child(
                        Button::new("connect")
                            .primary()
                            .label("Connect")
                            .loading(self.connecting)
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    )
                    .child(
                        Label::new(self.status.clone())
                            .text_sm()
                            .text_color(if self.status_error { danger } else { muted }),
                    ),
            )
    }

    fn render_faults(&self, cx: &mut Context<Self>) -> Div {
        let background = cx.theme().background;
        let foreground = cx.theme().foreground;
        let border = cx.theme().border;
        let selected = cx.theme().secondary;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let red = cx.theme().red;
        let amber = cx.theme().warning;

        let identity = match &self.vehicle {
            Some(vehicle) => {
                let mut text = match &vehicle.vin {
                    Some(vin) => format!("VIN {vin}"),
                    None => "connected".to_string(),
                };
                if let Some(year) = vehicle.year {
                    text.push_str(&format!(" · {year}"));
                }
                if let Some(mac) = &vehicle.mac {
                    text.push_str(&format!(" · MAC {mac}"));
                }
                text
            }
            None => "connected".to_string(),
        };

        let rows = div()
            .v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .p_2()
                    .text_sm()
                    .text_color(muted)
                    .child(div().w_24().child(Label::new("Code")))
                    .child(div().w_16().child(Label::new("ECU")))
                    .child(div().w_32().child(Label::new("Status")))
                    .child(Label::new("Description")),
            )
            .children(self.faults.iter().enumerate().map(|(ix, fault)| {
                let key = (fault.addr, fault.code);
                let expanded = self.details_key == Some(key);
                let code_color = if fault.status & 0x01 != 0 { red } else { amber };

                let row = div()
                    .id(("fault", ix))
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_details(key, cx)))
                    .child(
                        div().w_24().child(
                            Label::new(code_hex(fault.code))
                                .text_color(code_color)
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                    )
                    .child(div().w_16().child(Label::new(fault.ecu.clone())))
                    .child(div().w_32().child(Label::new(status_label(fault.status))))
                    .child(div().flex_1().child(Label::new(
                        fault.description.clone().unwrap_or_else(|| "—".to_string()),
                    )));

                if expanded {
                    row.bg(selected).child(self.render_details(fault, cx))
                } else {
                    row
                }
            }));

        div()
            .flex_1()
            .flex()
            .flex_col()
            .bg(background)
            .text_color(foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .border_b_1()
                    .border_color(border)
                    .child(Label::new(identity))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("read")
                                    .primary()
                                    .label("Read faults")
                                    .loading(self.reading)
                                    .on_click(cx.listener(|this, _, _, cx| this.read_faults(cx))),
                            )
                            .child(
                                Button::new("disconnect")
                                    .label("Disconnect")
                                    .on_click(cx.listener(|this, _, _, cx| this.disconnect(cx))),
                            ),
                    ),
            )
            .child(
                div().px_3().py_2().border_b_1().border_color(border).child(
                    Label::new(self.status.clone())
                        .text_sm()
                        .text_color(if self.status_error { danger } else { muted }),
                ),
            )
            .child(
                div()
                    .id("fault-table")
                    .overflow_y_scroll()
                    .flex_1()
                    .child(rows),
            )
    }

    /// The panel that opens under an expanded fault: flags, prose, doc chips
    /// and the online-reference button.
    fn render_details(&self, fault: &Fault, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let panel = cx.theme().popover;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let accent = cx.theme().accent;

        let body = if self.details_loading {
            vec![
                div()
                    .child(Label::new("loading details…").text_color(muted))
                    .into_any_element(),
            ]
        } else {
            match &self.details {
                None => vec![
                    div()
                        .child(Label::new("no details loaded").text_color(muted))
                        .into_any_element(),
                ],
                Some(Err(err)) => vec![
                    div()
                        .child(Label::new(err.clone()).text_color(danger))
                        .into_any_element(),
                ],
                Some(Ok(details)) => {
                    let mut parts: Vec<AnyElement> = Vec::new();
                    let code = fault.code;

                    let mut flags = div().flex().flex_wrap().gap_2().items_center();
                    if let Some(relevance) = details.relevance {
                        flags =
                            flags.child(badge(&format!("relevance {relevance}"), border, muted));
                    }
                    if details.safety {
                        flags = flags.child(badge("safety-relevant", danger, danger));
                    }
                    if let Some(false_fault) = &details.false_fault {
                        flags = flags.child(badge(
                            &format!("false fault: {false_fault}"),
                            border,
                            muted,
                        ));
                    }
                    flags = flags.child(
                        Button::new("search-online")
                            .secondary()
                            .label("Search online")
                            .on_click(cx.listener(move |_, _, _, _| Self::search_online(code))),
                    );
                    parts.push(flags.into_any_element());

                    for text in &details.prose {
                        for line in text.split('\n') {
                            if line.trim().is_empty() {
                                continue;
                            }
                            parts.push(
                                div()
                                    .text_sm()
                                    .child(Label::new(line.to_string()))
                                    .into_any_element(),
                            );
                        }
                    }

                    if !details.docs.is_empty() {
                        parts.push(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .children(details.docs.iter().map(|doc| {
                                    div()
                                        .px_2()
                                        .py_1()
                                        .border_1()
                                        .border_color(border)
                                        .rounded_md()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(Label::new(doc.clone()))
                                }))
                                .into_any_element(),
                        );
                    }
                    parts
                }
            }
        };

        div()
            .v_flex()
            .gap_3()
            .p_3()
            .ml_6()
            .mt_1()
            .border_1()
            .border_color(border)
            .rounded_md()
            .bg(panel)
            .text_color(accent)
            .children(body)
    }
}

/// One title-bar window button (minimize, maximize/restore, close).
fn title_button(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    close: bool,
    on_click: impl Fn(&mut Window) + 'static,
    cx: &App,
) -> impl IntoElement {
    let hover_bg = if close {
        cx.theme().danger
    } else {
        cx.theme().secondary_hover
    };
    let active_bg = if close {
        cx.theme().danger_active
    } else {
        cx.theme().secondary_active
    };
    let hover_fg = if close {
        cx.theme().danger_foreground
    } else {
        cx.theme().secondary_foreground
    };

    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .w(TITLE_BAR_HEIGHT)
        .h_full()
        .flex_shrink_0()
        .justify_center()
        .items_center()
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
        .active(move |style| style.bg(active_bg).text_color(hover_fg))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window);
        })
        .child(Icon::new(icon).small())
}

/// A small pill used for the detail flags.
fn badge(text: &str, border: Hsla, color: Hsla) -> Div {
    div()
        .px_2()
        .py_1()
        .border_1()
        .border_color(border)
        .rounded_full()
        .text_xs()
        .text_color(color)
        .child(Label::new(text.to_string()))
}

impl Render for AppModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.screen {
            Screen::Connect => self.render_connect(cx).into_any_element(),
            Screen::Faults => self.render_faults(cx).into_any_element(),
        };
        let maximized = window.is_maximized();
        let (max_icon, max_label) = if maximized {
            (IconName::WindowRestore, "Restore")
        } else {
            (IconName::WindowMaximize, "Maximize")
        };

        div()
            .size_full()
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .child(
                TitleBar::new()
                    .window_controls(false)
                    .child(Label::new("bmw-enet"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h_full()
                            .flex_shrink_0()
                            .child(title_button(
                                "win-minimize",
                                "Minimize",
                                IconName::WindowMinimize,
                                false,
                                |window| window.minimize_window(),
                                cx,
                            ))
                            .child(title_button(
                                "win-maximize",
                                max_label,
                                max_icon,
                                false,
                                |window| window.zoom_window(),
                                cx,
                            ))
                            .child(title_button(
                                "win-close",
                                "Close",
                                IconName::WindowClose,
                                true,
                                |window| window.remove_window(),
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("main")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
