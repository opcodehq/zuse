//! One recorded-usage controller and presentation for native and browser hosts.
mod chart;
mod computers;
mod menu;
mod prices;
mod scroll;
mod table;
mod view;
use crate::input::TextInput;
use chrono::{DateTime, Duration, Local, TimeZone, Utc};
pub use computers::Computer;
use gpui::{prelude::*, *};
use menu::Menu;
use prices::{Choices, PriceDialog, PriceEvent};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use zuse_protocol::{
    AgentAccountsSnapshot, methods,
    usage::{Overview, Request, ScopedSummary, SessionSort, SessionsPage},
    usage_format as format,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub label: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InternUsage {
    pub id: String,
    pub label: String,
    pub home: String,
    pub conversations: std::collections::BTreeSet<String>,
}

impl From<&zuse_protocol::interns::Intern> for InternUsage {
    fn from(intern: &zuse_protocol::interns::Intern) -> Self {
        Self {
            id: intern.id.clone(),
            label: intern.config.name.clone(),
            home: intern.config.home_device_id.clone(),
            conversations: std::iter::once(intern.coordinator_chat_id.clone())
                .chain(intern.previous_coordinator_chats.iter().cloned())
                .chain(intern.workers.iter().map(|worker| worker.chat_id.clone()))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Properties {
    pub available: bool,
    pub owner: String,
    /// This computer first.
    pub computers: Vec<Computer>,
    pub project: Option<Project>,
    pub interns: Vec<InternUsage>,
}
pub enum Event {
    Call {
        id: u64,
        /// The computer whose own usage is asked for; its device id is also
        /// the params' `targetDeviceId`.
        computer: Option<String>,
        method: &'static str,
        params: Value,
    },
    Cancel(u64),
    ScopeChanged(bool),
    Close,
}
#[derive(Clone, Copy)]
enum Kind {
    Report,
    Sessions,
    Limits,
    Price,
}
#[derive(Clone)]
enum Action {
    Refresh,
    Scope(bool),
    Cloud(bool),
    CloudBreakdown(usize),
    CloudMachine(Option<String>),
    CloudChat(String, String),
    CloudIntern(String),
    Period(i64),
    Measure(bool),
    Contributors(usize),
    Expand,
    ToggleSessions,
    Menu(Menu),
    Computer(Option<String>),
    Provider(Option<&'static str>),
    Sort(SessionSort),
    Page(usize),
    Day(usize),
    ClearDay,
    Prices,
}
pub struct UsageDashboard {
    properties: Properties,
    /// Inside Settings: the page supplies the title, so the bar is omitted.
    embedded: bool,
    visible: bool,
    project_scope: bool,
    cloud: bool,
    cloud_report: Option<ScopedSummary>,
    cloud_machine: Option<String>,
    cloud_chat: Option<String>,
    cloud_intern: Option<String>,
    cloud_breakdown: usize,
    /// Machine and chat labels seen in cloud reports, for the drill-down breadcrumb.
    cloud_names: BTreeMap<String, String>,
    period: i64,
    range: Option<(DateTime<Utc>, DateTime<Utc>, String)>,
    report: Option<Arc<Overview>>,
    /// By report key, then computer.
    report_cache: BTreeMap<String, BTreeMap<String, Arc<Overview>>>,
    report_error: Option<String>,
    /// By computer, for the current report key.
    report_errors: BTreeMap<String, String>,
    /// The one computer shown; `None` for all of them.
    computer: Option<String>,
    sessions: BTreeMap<String, computers::SessionRows>,
    computer_accounts: BTreeMap<String, AgentAccountsSnapshot>,
    page: Option<SessionsPage>,
    page_error: Option<String>,
    accounts: AgentAccountsSnapshot,
    limits_error: Option<String>,
    prices: Option<Entity<PriceDialog>>,
    /// Computers that refused the price being saved, and why.
    price_errors: Vec<String>,
    next: u64,
    requests: BTreeMap<u64, (Kind, String)>,
    query: Entity<TextInput>,
    query_value: String,
    query_task: Option<Task<()>>,
    sessions_open: bool,
    provider: Option<&'static str>,
    menu: Option<Menu>,
    menu_cursor: usize,
    menu_focus: Option<usize>,
    menu_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    sort: SessionSort,
    offset: usize,
    cost: bool,
    contributor: usize,
    expanded: bool,
    hovered: Option<usize>,
    hover_cursor: Option<f32>,
    scroll: ScrollHandle,
    scroll_drag: Option<f32>,
    plot_cache: std::rc::Rc<std::cell::RefCell<Option<chart::Raster>>>,
    plot_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    focus: BTreeMap<String, FocusHandle>,
    root_focus: FocusHandle,
    _query: Subscription,
}
impl EventEmitter<Event> for UsageDashboard {}
impl UsageDashboard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new("Search sessions…", window, cx));
        let observe = cx.observe(&query, |this: &mut Self, query, cx| {
            let value = query.read(cx).value(cx);
            if this.query_value == value {
                return;
            }
            this.query_value = value;
            this.offset = 0;
            this.cancel(Kind::Sessions, cx);
            this.query_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let _ = this.update(cx, |this, cx| this.load_sessions(cx));
            }));
            cx.notify();
        });
        Self {
            properties: Properties {
                available: false,
                owner: String::new(),
                computers: Vec::new(),
                project: None,
                interns: Vec::new(),
            },
            embedded: false,
            visible: false,
            project_scope: false,
            cloud: false,
            cloud_report: None,
            cloud_machine: None,
            cloud_chat: None,
            cloud_intern: None,
            cloud_breakdown: 0,
            cloud_names: BTreeMap::new(),
            period: 7,
            range: None,
            report: None,
            report_cache: Default::default(),
            report_error: None,
            report_errors: Default::default(),
            computer: None,
            sessions: Default::default(),
            computer_accounts: Default::default(),
            page: None,
            page_error: None,
            accounts: Default::default(),
            limits_error: None,
            prices: None,
            price_errors: Vec::new(),
            next: 0,
            requests: Default::default(),
            query,
            query_value: String::new(),
            query_task: None,
            sessions_open: false,
            provider: None,
            menu: None,
            menu_cursor: 0,
            menu_focus: None,
            menu_bounds: Default::default(),
            sort: SessionSort::Tokens,
            offset: 0,
            cost: true,
            contributor: 0,
            expanded: false,
            hovered: None,
            hover_cursor: None,
            scroll: ScrollHandle::new(),
            scroll_drag: None,
            plot_cache: Default::default(),
            plot_bounds: Default::default(),
            focus: Default::default(),
            root_focus: cx.focus_handle(),
            _query: observe,
        }
    }
    pub fn set_embedded(&mut self, embedded: bool, cx: &mut Context<Self>) {
        if self.embedded != embedded {
            self.embedded = embedded;
            cx.notify();
        }
    }
    pub fn embedded(&self) -> bool {
        self.embedded
    }
    pub fn set_properties(&mut self, properties: Properties, cx: &mut Context<Self>) {
        if self.properties == properties {
            return;
        }
        // This computer itself changed, not which others are around.
        let own = |p: &Properties| p.computers.first().map(|c| c.id.clone());
        let owner =
            self.properties.owner != properties.owner || own(&self.properties) != own(&properties);
        let changed = owner
            || self.project_scope
                && self.properties.project.as_ref().map(|p| &p.id)
                    != properties.project.as_ref().map(|p| &p.id);
        let availability_changed = self.properties.available != properties.available;
        let before = std::mem::replace(&mut self.properties, properties).computers;
        if self.project_scope && self.properties.project.is_none() {
            self.project_scope = false;
            cx.emit(Event::ScopeChanged(false));
        }
        let changed = self.drop_missing_computer() || changed;
        if !self.properties.available {
            self.cancel_all(cx);
        }
        if changed {
            self.cancel_all(cx);
            if owner {
                self.forget();
            }
            self.page = None;
            self.report_error = None;
            self.page_error = None;
            self.hovered = None;
            self.hover_cursor = None;
            self.menu = None;
            self.menu_focus = None;
        }
        if self.visible && (changed || availability_changed) {
            self.refresh(false, cx);
        } else if self.visible && !self.cloud && self.properties.available {
            self.read_arrivals(&before, cx);
        }
        cx.notify();
    }
    /// Another account or computer: nothing read so far belongs to it.
    fn forget(&mut self) {
        self.report_cache.clear();
        self.report_errors.clear();
        self.report = None;
        self.sessions.clear();
        self.computer_accounts.clear();
        self.computer = None;
        self.accounts = Default::default();
        self.limits_error = None;
        self.cloud_report = None;
        self.cloud_machine = None;
        self.cloud_chat = None;
        self.cloud_intern = None;
        self.prices = None;
    }
    pub fn open(&mut self, properties: Properties, project: bool, cx: &mut Context<Self>) {
        let previous_report_key = self.report_key();
        self.hide(cx);
        if self.properties.owner != properties.owner
            || self.properties.computers.first().map(|c| &c.id)
                != properties.computers.first().map(|c| &c.id)
        {
            self.forget();
        }
        if self.computer.take().is_some() {
            self.report = None;
        }
        self.cost = true;
        self.contributor = 0;
        self.expanded = false;
        self.sessions_open = false;
        self.provider = None;
        self.sort = SessionSort::Tokens;
        self.query
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.properties = properties;
        self.project_scope = project && self.properties.project.is_some();
        if self.report_key() != previous_report_key {
            self.report = None;
        }
        cx.emit(Event::ScopeChanged(self.project_scope));
        self.page = None;
        self.report_error = None;
        self.page_error = None;
        self.hovered = None;
        self.hover_cursor = None;
        self.menu = None;
        self.scroll.set_offset(Point::default());
        self.scroll_drag = None;
        self.visible = true;
        self.offset = 0;
        self.refresh(false, cx);
        cx.notify();
    }
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.cancel_all(cx);
        self.prices = None;
        self.query_task = None;
        self.menu = None;
        self.menu_focus = None;
        self.hovered = None;
        self.hover_cursor = None;
        cx.notify();
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            if let Some(focus) = self.focus.get(menu.trigger()) {
                window.focus(focus, cx);
            }
        } else {
            cx.emit(Event::Close);
        }
        cx.notify();
    }
    fn pending(&self, kind: Kind) -> bool {
        self.requests
            .values()
            .any(|(k, _)| std::mem::discriminant(k) == std::mem::discriminant(&kind))
    }
    fn cancel(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .requests
            .iter()
            .filter(|(_, (k, _))| std::mem::discriminant(k) == std::mem::discriminant(&kind))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.requests.remove(&id);
            cx.emit(Event::Cancel(id));
        }
    }
    fn cancel_all(&mut self, cx: &mut Context<Self>) {
        for id in std::mem::take(&mut self.requests).into_keys() {
            cx.emit(Event::Cancel(id));
        }
    }
    fn request(
        &mut self,
        kind: Kind,
        computer: Option<&str>,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) {
        let asked = computer.unwrap_or_default();
        if !self.visible
            || self.requests.values().any(|(k, whose)| {
                std::mem::discriminant(k) == std::mem::discriminant(&kind) && whose == asked
            })
        {
            return;
        }
        if !self.properties.available {
            match kind {
                Kind::Report => {
                    self.report_error =
                        Some("Computer unavailable. Reconnect and refresh usage.".into())
                }
                Kind::Sessions => {
                    self.page_error = Some("Computer unavailable. Reconnect and retry.".into())
                }
                Kind::Limits => self.limits_error = Some("Computer unavailable.".into()),
                Kind::Price => self.price_errors.push("Computer unavailable.".into()),
            };
            cx.notify();
            return;
        }
        let computer = computer.filter(|id| !id.is_empty()).map(str::to_owned);
        if let Some(target) = &computer {
            params["targetDeviceId"] = json!(target);
        }
        self.next += 1;
        let id = self.next;
        self.requests.insert(id, (kind, asked.to_owned()));
        cx.emit(Event::Call {
            id,
            computer,
            method,
            params,
        });
    }
    fn query_request(&self, computer: Option<&Computer>, cx: &App) -> Request {
        let since = Local::now()
            .date_naive()
            .checked_sub_signed(Duration::days(self.period - 1))
            .and_then(|day| {
                Local
                    .from_local_datetime(&day.and_hms_opt(0, 0, 0)?)
                    .earliest()
            })
            .map(|date| date.with_timezone(&Utc));
        Request {
            since: self.range.as_ref().map(|r| r.0).or(since),
            until: self.range.as_ref().map(|r| r.1),
            project_id: self
                .project_scope
                .then(|| computer.and_then(|computer| computer.project.clone()))
                .flatten(),
            // Another computer's clock may be in another zone; days are ours.
            timezone: computer
                .filter(|computer| {
                    self.properties
                        .computers
                        .first()
                        .is_some_and(|own| own.id != computer.id)
                })
                .and_then(|_| iana_time_zone::get_timezone().ok()),
            query: self.query.read(cx).value(cx).trim().to_owned(),
            provider_id: self.provider.map(str::to_owned),
            sort: self.sort,
            ..Default::default()
        }
    }
    fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        self.report_error = None;
        if self.cloud {
            let request = self.query_request(None, cx);
            self.cancel(Kind::Report, cx);
            let (method, params) = if let Some(intern) = self.cloud_intern.as_ref().and_then(|id| {
                self.properties
                    .interns
                    .iter()
                    .find(|intern| &intern.id == id)
            }) {
                (
                    zuse_protocol::usage::INTERN_SUMMARY,
                    json!({
                        "since":request.since,"until":request.until,"internId":intern.id,
                        "targetDeviceId":intern.home,"cloudOnly":true,
                    }),
                )
            } else {
                (
                    methods::CLOUD_AGENT_USAGE,
                    json!({
                        "since":request.since,"until":request.until,"machineId":self.cloud_machine,"chatId":self.cloud_chat,
                    }),
                )
            };
            self.request(Kind::Report, None, method, params, cx);
            return;
        }
        self.refresh_computers(force, cx);
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some((kind, computer)) = self.requests.remove(&id) else {
            return;
        };
        match kind {
            Kind::Report if self.cloud => {
                self.cloud_report = None;
                match result.and_then(|mut v| {
                    if v.get("data").is_some() {
                        v = v["data"].take();
                    }
                    serde_json::from_value(v).map_err(|_| "Cloud usage unavailable".into())
                }) {
                    Ok(report) => {
                        let report: ScopedSummary = report;
                        for group in report.by_machine.iter().chain(&report.by_chat) {
                            self.cloud_names
                                .insert(group.key.clone(), group.label.clone());
                        }
                        self.cloud_report = Some(report);
                    }
                    Err(error) => self.report_error = Some(error),
                }
            }
            Kind::Report => {
                self.receive_report(computer, result);
                self.refresh_choices(cx);
            }
            Kind::Price => self.receive_price(computer, result, cx),
            Kind::Sessions => self.receive_sessions(computer, result, cx),
            Kind::Limits => self.receive_limits(computer, result),
        }
        cx.notify();
    }
    fn action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Prices => self.open_prices(window, cx),
            Action::Refresh => {
                if !self.pending(Kind::Report) {
                    self.refresh(true, cx);
                }
            }
            Action::Cloud(cloud) => {
                if self.cloud != cloud {
                    self.cancel_all(cx);
                    self.cloud = cloud;
                    self.cloud_report = None;
                    self.range = None;
                    self.refresh(false, cx);
                }
            }
            Action::CloudBreakdown(value) => self.cloud_breakdown = value,
            Action::CloudIntern(id) => {
                self.cloud_intern = Some(id);
                self.cloud_breakdown = 0;
                self.cloud_report = None;
                self.refresh(false, cx);
            }
            Action::CloudMachine(id) => {
                self.cloud_intern = None;
                self.cloud_machine = id;
                self.cloud_chat = None;
                self.cloud_breakdown = 0;
                self.cloud_report = None;
                self.refresh(false, cx);
            }
            Action::CloudChat(machine, id) => {
                self.cloud_machine = Some(machine);
                self.cloud_chat = Some(id);
                self.cloud_breakdown = 2;
                self.cloud_report = None;
                self.refresh(false, cx);
            }
            Action::Scope(project) => {
                if self.project_scope == project || project && self.properties.project.is_none() {
                    return;
                }
                self.project_scope = project;
                self.drop_missing_computer();
                cx.emit(Event::ScopeChanged(project));
                self.page = None;
                self.offset = 0;
                self.hovered = None;
                self.hover_cursor = None;
                self.refresh(false, cx);
            }
            Action::Period(period) => {
                self.cloud_report = None;
                self.period = period;
                self.range = None;
                self.page = None;
                self.offset = 0;
                self.hovered = None;
                self.hover_cursor = None;
                self.refresh(false, cx);
            }
            Action::Measure(cost) => {
                self.cost = cost;
                self.hovered = None;
                self.hover_cursor = None;
            }
            Action::Contributors(tab) => {
                self.contributor = tab;
                self.expanded = false;
            }
            Action::Expand => self.expanded = !self.expanded,
            Action::ToggleSessions => {
                self.sessions_open = !self.sessions_open;
                self.menu = None;
                if self.sessions_open {
                    self.load_sessions(cx);
                } else {
                    self.cancel(Kind::Sessions, cx);
                }
            }
            Action::Menu(menu) => {
                self.menu = (self.menu != Some(menu)).then_some(menu);
                self.menu_cursor = self
                    .menu_options(menu)
                    .iter()
                    .position(|option| option.selected)
                    .unwrap_or(0);
                self.menu_focus = self.menu.map(|_| self.menu_cursor);
            }
            Action::Computer(computer) => {
                if let Some(focus) = self.focus.get(Menu::Computer.trigger()) {
                    window.focus(focus, cx);
                }
                self.menu = None;
                self.menu_focus = None;
                if self.computer != computer {
                    self.computer = computer;
                    self.report = None;
                    self.page = None;
                    self.offset = 0;
                    self.hovered = None;
                    self.hover_cursor = None;
                    self.refresh(false, cx);
                }
            }
            Action::Provider(provider) => {
                if let Some(focus) = self.focus.get(Menu::Provider.trigger()) {
                    window.focus(focus, cx);
                }
                self.provider = provider;
                self.menu = None;
                self.menu_focus = None;
                self.query_task = None;
                self.offset = 0;
                self.cancel(Kind::Sessions, cx);
                self.load_sessions(cx);
            }
            Action::Sort(sort) => {
                self.sort = sort;
                self.offset = 0;
                self.cancel(Kind::Sessions, cx);
                self.load_sessions(cx);
            }
            Action::Page(offset) => {
                if offset == self.offset || self.pending(Kind::Sessions) {
                    return;
                }
                self.offset = offset;
                self.fill_sessions(cx);
            }
            Action::Day(index) if self.cloud => {
                if let Some(group) = self
                    .cloud_report
                    .as_ref()
                    .and_then(|r| r.by_day.get(r.by_day.len().saturating_sub(90) + index))
                    && let Ok(day) = chrono::NaiveDate::parse_from_str(&group.key, "%Y-%m-%d")
                    && let Some(start) = day.and_hms_opt(0, 0, 0)
                {
                    let start = start.and_utc();
                    self.range = Some((start, start + Duration::days(1), group.label.clone()));
                    self.cloud_report = None;
                    self.refresh(false, cx);
                }
            }
            Action::Day(index) => {
                window.focus(&self.root_focus, cx);
                if let Some(group) = self
                    .report
                    .as_ref()
                    .and_then(|r| r.groups.get(r.groups.len().saturating_sub(90) + index))
                {
                    if let Some(since) = group.started_at {
                        self.range = Some((
                            since,
                            group.ended_at.unwrap_or(since + Duration::days(1)),
                            group.label.clone(),
                        ));
                        self.page = None;
                        self.offset = 0;
                        self.hovered = None;
                        self.hover_cursor = None;
                        self.refresh(false, cx);
                    }
                }
            }
            Action::ClearDay => {
                self.cloud_report = None;
                window.focus(&self.root_focus, cx);
                self.range = None;
                self.page = None;
                self.offset = 0;
                self.hovered = None;
                self.hover_cursor = None;
                self.refresh(false, cx);
            }
        }
        if let Some(menu) = self.menu {
            if let Some(focus) = self.focus.get(menu.trigger()) {
                window.focus(focus, cx);
            }
        }
        cx.notify();
    }
    fn report_key(&self) -> String {
        json!([
            self.period,
            if self.project_scope {
                self.properties.project.as_ref().map(|p| &p.id)
            } else {
                None
            },
            self.range.as_ref().map(|r| (r.0, r.1)),
        ])
        .to_string()
    }
}
impl Render for UsageDashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.view(window, cx)
    }
}
