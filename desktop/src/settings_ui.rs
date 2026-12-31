//! Settings: its navigation, the categories' pages, and how their saves report.
#[path = "generation_settings.rs"]
mod generation_settings;
#[path = "model_diagnostics.rs"]
pub(crate) mod model_diagnostics;
#[path = "service_editor.rs"]
mod service_editor;
#[path = "service_form.rs"]
pub(crate) mod service_form;

use crate::credentials::Secret;
use crate::preferences::{
    self, ApplicationPreferences, Authentication, GenerationPreferences, PreferenceGroup,
    ServiceDraft, ServiceProtocol, ServicePurpose, ServiceVersion,
};
use crate::service_test::{self, TestKind};
use crate::{ConversionOptions, Desktop, Page, RecordsExt as _, symbols, ui};
use crate::{
    course_library::CommandsButton,
    folder_tree::{Command, command_context_menu, with_context_menu},
};
use anyhow::{Result, anyhow};
use gpui::{prelude::*, *};
use gpui_base::slider::{SliderEvent, SliderState};
use gpui_base::{h_flex, v_flex};
use gpui_kit::component::{
    input::{InputEvent, InputState, TextareaState},
    scroll::Scrollbar,
};
use gpui_kit_material::{
    icons::{Icon, SymbolIcon},
    motion,
    prelude::*,
};
use service_form::{FormField, FormOwner, ServiceForm};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use std::{cell::Cell, rc::Rc};

actions!(
    course2md_settings,
    [
        NextSettingsTab,
        PreviousSettingsTab,
        FirstSettingsTab,
        LastSettingsTab
    ]
);

#[derive(Clone, Copy)]
enum EditField {
    LocalModel,
    Languages,
}

struct ServiceEditor {
    form: ServiceForm,
    scroll: ScrollHandle,
    also_default: bool,
    status: Option<String>,
    test_kind: TestKind,
    test_running: Option<Arc<AtomicBool>>,
    evidence: Option<preferences::ServiceTestEvidence>,
    received_tests: BTreeMap<String, preferences::ServiceTestEvidence>,
    test_details_open: bool,
    save_failed: bool,
}

pub struct OrdinaryPreferenceIssue {
    pub group: PreferenceGroup,
    pub message: String,
    pub can_retry: bool,
}

/// What continues once a typed key has been stored and the draft committed.
#[derive(Clone, Copy)]
enum AfterDraftSaved {
    Test,
    Publish,
}

/// A settings menu's width in design px: its longest labels stay whole.
const MENU_WIDTH: f32 = 280.;

/// Pause after the last keystroke before typed settings text is written.
const TEXT_SAVE_DELAY_MS: u64 = 600;

pub(crate) struct State {
    pub(crate) model_diagnostics: model_diagnostics::State,
    /// Arrow keys move among the categories while focus is in their list.
    navigation_focus: FocusHandle,
    /// Settings search in the navigation pane.
    search: Entity<InputState>,
    languages: Entity<InputState>,
    local_model: Entity<InputState>,
    prompt: Entity<TextareaState>,
    editor: Option<ServiceEditor>,
    /// The closed editor, kept until the dialog has played its exit.
    closed_editor: Option<ServiceEditor>,
    /// Which mode's palettes the chooser shows, and whether it is open.
    pub(crate) palette_picker: (bool, bool),
    pub(crate) palette_scroll: ScrollHandle,
    initialized: bool,
    show_prompt: bool,
    custom_languages: bool,
    model_details_open: bool,
    diagnostics_details_open: bool,
    /// The one-column category menu is open.
    category_menu_open: bool,
    /// The last failed save of each group, and what lies behind it.
    failures: BTreeMap<PreferenceGroup, String>,
    failure_details: BTreeMap<PreferenceGroup, String>,
    /// The services' failure is about the choice of backups.
    backup_choice_failed: bool,
    expanded_feedback: BTreeSet<PreferenceGroup>,
    pub(crate) pending_generation: Option<GenerationPreferences>,
    pub(crate) pending_application: Option<ApplicationPreferences>,
    pub(crate) font_scale: Entity<SliderState>,
    pub(crate) scale_slider: Entity<crate::appearance_ui::ScaleSlider>,
    pub(crate) scale_preview: Option<f32>,
    pub(crate) scale_dragging: Rc<Cell<bool>>,
    scale_scroll_pin: bool,
    scale_scroll_target: Option<f32>,
    scale_save: Option<Task<()>>,
    /// Typed text not yet written to disk; flushed after a pause, on blur and on exit.
    unsaved_text: Option<GenerationPreferences>,
    text_flush: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(scale: f32, window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        cx.bind_keys([
            KeyBinding::new("right", NextSettingsTab, Some("SettingsTabs")),
            KeyBinding::new("down", NextSettingsTab, Some("SettingsTabs")),
            KeyBinding::new("left", PreviousSettingsTab, Some("SettingsTabs")),
            KeyBinding::new("up", PreviousSettingsTab, Some("SettingsTabs")),
            KeyBinding::new("home", FirstSettingsTab, Some("SettingsTabs")),
            KeyBinding::new("end", LastSettingsTab, Some("SettingsTabs")),
        ]);
        let mut subscriptions = Vec::new();
        let mut text_input = |field: EditField, window: &mut Window, cx: &mut Context<Desktop>| {
            let input = cx.new(|cx| InputState::new(window, cx));
            subscriptions.push(
                cx.subscribe_in(&input, window, move |this, _, event, _, cx| match event {
                    InputEvent::Change => this.setting_input_changed(field, cx),
                    InputEvent::Blur => this.flush_generation_text(cx),
                    _ => {}
                }),
            );
            input
        };
        let languages = text_input(EditField::Languages, window, cx);
        let local_model = text_input(EditField::LocalModel, window, cx);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(search_placeholder())
                .clean_on_escape()
        });
        subscriptions.push(cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if let InputEvent::Change = event {
                this.settings_search_changed(cx);
            }
        }));
        let prompt = cx.new(|cx| TextareaState::new(window, cx).rows(6));
        subscriptions.push(cx.subscribe(&prompt, |this, _, event, cx| match event {
            InputEvent::Change => this.save_prompt_draft(cx),
            InputEvent::Blur => this.flush_generation_text(cx),
            _ => {}
        }));
        let font_scale = cx.new(|_| {
            SliderState::new()
                .min(f32::from(preferences::FONT_SCALE_MIN_PERCENT))
                .max(f32::from(preferences::FONT_SCALE_MAX_PERCENT))
                .step(f32::from(preferences::FONT_SCALE_STEP_PERCENT))
                .default_value((scale * 100.).round())
        });
        let scale_dragging = Rc::new(Cell::new(false));
        let scale_slider = cx.new(|cx| {
            crate::appearance_ui::ScaleSlider::new(font_scale.clone(), scale_dragging.clone(), cx)
        });
        subscriptions.push(cx.subscribe_in(
            &font_scale,
            window,
            |this, _, event, _, cx| match event {
                SliderEvent::Change(value) => this.preview_font_scale(value.end(), cx),
                SliderEvent::Release(_) => {
                    this.settings_ui.scale_dragging.set(false);
                    this.flush_font_scale(cx);
                }
            },
        ));
        Self {
            model_diagnostics: Default::default(),
            navigation_focus: cx.focus_handle(),
            search,
            languages,
            local_model,
            prompt,
            editor: None,
            closed_editor: None,
            palette_picker: (false, false),
            palette_scroll: ScrollHandle::new(),
            initialized: false,
            show_prompt: false,
            custom_languages: false,
            model_details_open: false,
            diagnostics_details_open: false,
            category_menu_open: false,
            failures: BTreeMap::new(),
            failure_details: BTreeMap::new(),
            backup_choice_failed: false,
            expanded_feedback: Default::default(),
            pending_generation: None,
            pending_application: None,
            font_scale,
            scale_slider,
            scale_preview: None,
            scale_dragging,
            scale_scroll_pin: false,
            scale_scroll_target: None,
            scale_save: None,
            unsaved_text: None,
            text_flush: None,
            _subscriptions: subscriptions,
        }
    }
}

/// The room a dialog leaves its content: the window less the dialog's margins,
/// headline and actions. Titles and actions stay in view while the content scrolls.
pub(crate) fn dialog_body_height(window: &Window) -> Pixels {
    let chrome = rem(152.).to_pixels(window.rem_size()) + px(48.);
    (window.viewport_size().height - chrome).max(px(120.))
}

/// How settings sits in the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingsLayout {
    /// The navigation pane beside the content.
    Pane,
    /// A narrow window: the categories by name alone, in a rail beside the content.
    Rail,
    /// No room for anything beside the content: one column, the categories in a menu.
    Single,
}

/// The rail's narrowest width and its gap, in 100%-scale px.
const SETTINGS_RAIL_MIN: f32 = 184.;
const SETTINGS_RAIL_GAP: f32 = 16.;
/// The widest the rail grows to hold a category's whole name, in 100%-scale px.
const SETTINGS_RAIL_MAX: f32 = 240.;

/// The rail's width in 100%-scale px: wide enough for every category's whole name
/// beside its circle (a list item's 16 inset, 40 circle, 16 gap and 16 trailing
/// inset), measured at the current text scale. A name longer than the widest rail
/// wraps in its row.
fn settings_rail_width(window: &Window) -> f32 {
    let scale = f32::from(window.rem_size()) / gpui_kit_material::tokens::typography::BASE_PX;
    SettingsTab::ALL
        .iter()
        .map(|tab| {
            crate::views::shaped_width(tab.label(), 16. * scale, FontWeight::NORMAL, window) / scale
                + 16.
                + 40.
                + 16.
                + 16.
        })
        .fold(SETTINGS_RAIL_MIN, f32::max)
        .ceil()
        .min(SETTINGS_RAIL_MAX)
}
/// The narrowest content beside the rail that holds a resource row (its circle, name,
/// status and action) and a label beside its control, in 100%-scale px.
const SETTINGS_CONTENT_MIN: f32 = 400.;

impl SettingsLayout {
    /// From the page's width in 100%-scale px, so a larger text size narrows it as a
    /// narrower window would.
    fn of(window: &Window) -> Self {
        if !is_compact(window) {
            return Self::Pane;
        }
        let unit = f32::from(rem(1.).to_pixels(window.rem_size()));
        let width = crate::views::shell_content_width(Page::Settings, window) / unit;
        Self::for_width(width, settings_rail_width(window))
    }

    fn for_width(width: f32, rail: f32) -> Self {
        if width >= rail + SETTINGS_RAIL_GAP + SETTINGS_CONTENT_MIN {
            Self::Rail
        } else {
            Self::Single
        }
    }
}

/// The width a settings row gives its control, in 100%-scale px: the content pane
/// for the current layout, less the scrollbar's gutter and the row's insets.
fn settings_row_width(window: &Window) -> f32 {
    let unit = f32::from(rem(1.).to_pixels(window.rem_size()));
    let shell = crate::views::shell_content_width(Page::Settings, window) / unit;
    let pane = match SettingsLayout::of(window) {
        SettingsLayout::Pane => (shell - 320. - 40.).min(760.),
        SettingsLayout::Rail => shell - settings_rail_width(window) - SETTINGS_RAIL_GAP,
        SettingsLayout::Single => shell.min(760.),
    };
    pane - 24. / unit - 2. * 20.
}

/// Places a small segmented group inline beside its label while both fit the row,
/// and stretches it across the full row width (or stacks vertically) when narrower.
pub(super) fn segmented_field(
    id: impl Into<SharedString>,
    label: &'static str,
    labels: &[&str],
    icons: bool,
    group: ConnectedButtonGroup,
    window: &Window,
) -> ui::Field {
    let row = settings_row_width(window);
    if ui::segmented_fits(labels, icons, (row - 216.).max(0.), window) {
        ui::Field::inline(id, label, group.segmented().fit_content())
    } else {
        let horizontal = ui::segmented_fits(labels, icons, row, window);
        ui::Field::below(id, label, group.segmented().vertical(!horizontal))
    }
}

/// Settings categories in navigation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Appearance,
    Generation,
    Services,
    Storage,
    Application,
}

impl SettingsTab {
    pub(crate) const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Generation,
        Self::Services,
        Self::Storage,
        Self::Application,
    ];

    fn index(self) -> usize {
        self as usize
    }
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => course2md::tr!("外观"),
            Self::Generation => course2md::tr!("生成笔记"),
            Self::Services => course2md::tr!("服务与账号"),
            Self::Storage => course2md::tr!("存储"),
            Self::Application => course2md::tr!("关于应用"),
        }
    }
    fn icon(self) -> SymbolIcon {
        match self {
            Self::Appearance => symbols::palette(),
            Self::Generation => symbols::description(),
            Self::Services => symbols::cloud(),
            Self::Storage => symbols::database(),
            Self::Application => symbols::info(),
        }
    }
    /// What the category holds, under its name in the navigation.
    fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => course2md::tr!("主题、语言、文字大小"),
            Self::Generation => course2md::tr!("字幕、语音识别、AI 处理"),
            Self::Services => course2md::tr!("来源账号、AI 与语音服务"),
            Self::Storage => course2md::tr!("笔记库位置"),
            Self::Application => course2md::tr!("运行检查、版本、许可"),
        }
    }
    /// The labels of the settings a category contains, for settings search.
    fn tint(self) -> Tint {
        match self {
            Self::Appearance => Tint::Orange,
            Self::Generation => Tint::Blue,
            Self::Services => Tint::Teal,
            Self::Storage => Tint::Amber,
            Self::Application => Tint::Green,
        }
    }
    fn keywords(self) -> Vec<&'static str> {
        match self {
            Self::Appearance => vec![
                course2md::tr!("主题"),
                course2md::tr!("外观模式"),
                course2md::tr!("浅色主题"),
                course2md::tr!("深色主题"),
                course2md::tr!("界面偏好"),
                course2md::tr!("界面语言"),
                course2md::tr!("界面缩放"),
                course2md::tr!("界面文字大小"),
                course2md::tr!("减少动态效果"),
            ],
            Self::Generation => vec![
                course2md::tr!("字幕与识别"),
                course2md::tr!("文字来源"),
                course2md::tr!("字幕语言"),
                course2md::tr!("自定义优先级"),
                course2md::tr!("语音识别"),
                course2md::tr!("识别方式"),
                course2md::tr!("识别模型"),
                course2md::tr!("本机引擎"),
                course2md::tr!("AI 处理"),
                course2md::tr!("校对文字和标点"),
                course2md::tr!("在开头生成摘要"),
                course2md::tr!("校对时附带对应截图"),
                course2md::tr!("双语翻译"),
                course2md::tr!("备用 AI 服务"),
                course2md::tr!("自定义校对规则"),
                course2md::tr!("保存与导出"),
                course2md::tr!("保存位置"),
                course2md::tr!("同时导出"),
                course2md::tr!("保留下载的视频"),
            ],
            Self::Services => vec![
                course2md::tr!("来源账号"),
                course2md::tr!("Bilibili 账号"),
                course2md::tr!("AI 服务"),
                course2md::tr!("添加 AI 服务"),
                course2md::tr!("语音服务"),
                course2md::tr!("添加语音服务"),
                course2md::tr!("ChatGPT 账号"),
            ],
            Self::Storage => vec![
                course2md::tr!("添加笔记库位置"),
                course2md::tr!("移动笔记库…"),
                course2md::tr!("设为默认保存位置"),
                course2md::tr!("打开位置"),
            ],
            Self::Application => vec![
                course2md::tr!("运行检查"),
                course2md::tr!("诊断详情"),
                course2md::tr!("关于"),
                course2md::tr!("项目主页"),
                course2md::tr!("发送反馈"),
                course2md::tr!("开源许可"),
                course2md::tr!("首次设置"),
            ],
        }
    }
    /// Whether settings search for `query` finds this category.
    fn matches(self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || [self.label(), self.subtitle()]
                .into_iter()
                .chain(self.keywords())
                .any(|text| text.to_lowercase().contains(&query))
    }
    fn group(self) -> Option<PreferenceGroup> {
        match self {
            Self::Generation => Some(PreferenceGroup::Generation),
            Self::Services => Some(PreferenceGroup::Services),
            Self::Appearance | Self::Application => Some(PreferenceGroup::Application),
            Self::Storage => None,
        }
    }
}

impl Desktop {
    /// The dialogs settings owns. They live in the shell's tree, because any page can
    /// open a service editor or the login.
    pub(crate) fn settings_dialogs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 4] {
        [
            self.service_editor_dialog(window, cx),
            self.palette_dialog(window, cx),
            self.account_dialog(window, cx),
            self.youtube_dialog(window, cx),
        ]
    }

    /// One section of a settings page: its rows scroll into view as they take focus.
    pub(crate) fn settings_fields(
        &self,
        id: &'static str,
        title: &'static str,
        fields: Vec<ui::Field>,
    ) -> ui::FieldTable {
        ui::field_table(id, title, fields).reveal_in(self.scrolls[Page::Settings as usize].clone())
    }
    fn generation_edit_base(&self) -> GenerationPreferences {
        self.settings_ui
            .unsaved_text
            .as_ref()
            .or(self.settings_ui.pending_generation.as_ref())
            .unwrap_or_else(|| self.preferences.generation())
            .clone()
    }
    pub(crate) fn application_edit_base(&self) -> ApplicationPreferences {
        let mut next = self
            .settings_ui
            .pending_application
            .as_ref()
            .unwrap_or_else(|| self.preferences.application())
            .clone();
        if let Some(scale) = self
            .settings_ui
            .scale_preview
            .filter(|_| !self.settings_ui.scale_dragging.get())
        {
            next.font_scale = scale;
        }
        next
    }

    fn pin_appearance_scroll_top(&mut self, target: Option<f32>) {
        self.settings_ui.scale_scroll_pin = true;
        self.settings_ui.scale_scroll_target = target;
        self.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(0.)));
    }

    pub(crate) fn clear_appearance_scroll_pin(&mut self) {
        self.settings_ui.scale_scroll_pin = false;
        self.settings_ui.scale_scroll_target = None;
    }

    fn appearance_scroll_guard(&self, child: impl IntoElement, cx: &Context<Self>) -> AnyElement {
        let active =
            self.settings_tab == SettingsTab::Appearance && self.settings_ui.scale_scroll_pin;
        let view = cx.weak_entity();
        prepaint_bounds(child, move |_, window, cx| {
            if !active {
                return;
            }
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, _| {
                    if this.settings_tab != SettingsTab::Appearance
                        || !this.settings_ui.scale_scroll_pin
                    {
                        return;
                    }
                    let scroll = &this.scrolls[Page::Settings as usize];
                    if scroll.offset() != Point::default() {
                        scroll.set_offset(point(px(0.), px(0.)));
                        window.refresh();
                    }
                    if let Some(target) = this.settings_ui.scale_scroll_target {
                        let expected = gpui_kit_material::tokens::typography::BASE_PX * target;
                        if (f32::from(window.rem_size()) - expected).abs() < 0.01 {
                            this.clear_appearance_scroll_pin();
                        }
                    }
                });
            });
        })
        .into_any_element()
    }

    fn settings_content_scroll(
        &self,
        child: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let scroll = &self.scrolls[Page::Settings as usize];
        div()
            .id("settings-content-scroll")
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.settings_tab == SettingsTab::Appearance && this.settings_ui.scale_scroll_pin
                {
                    this.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }
            }))
            .child(self.appearance_scroll_guard(child, cx))
    }

    pub(crate) fn begin_font_scale(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.scale_save = None;
        self.settings_ui.scale_dragging.set(true);
        self.pin_appearance_scroll_top(None);
        cx.notify();
    }

    pub(crate) fn preview_font_scale(&mut self, percent: f32, cx: &mut Context<Self>) {
        let scale = percent / 100.;
        if !preferences::is_supported_font_scale(scale) {
            return;
        }
        self.settings_ui.scale_preview = Some(scale);
        self.settings_ui.scale_save = None;
        if !self.settings_ui.scale_dragging.get() {
            self.settings_ui.scale_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(TEXT_SAVE_DELAY_MS))
                    .await;
                let _ = this.update(cx, |this, cx| this.flush_font_scale(cx));
            }));
            cx.notify();
        }
    }

    pub(crate) fn flush_font_scale(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.scale_save = None;
        if self.settings_ui.scale_dragging.replace(false) {
            self.settings_ui.scale_preview = None;
            if self.settings_ui.scale_scroll_pin {
                self.pin_appearance_scroll_top(Some(self.preferences.application().font_scale));
                cx.notify();
            }
            return;
        }
        let next = self.application_edit_base();
        let committed = if self.settings_ui.scale_preview.take().is_some()
            && (next != *self.preferences.application()
                || self.settings_ui.pending_application.is_some())
        {
            self.commit_application(next, cx);
            true
        } else {
            false
        };
        if self.settings_ui.scale_scroll_pin {
            self.pin_appearance_scroll_top(Some(self.preferences.application().font_scale));
            if !committed {
                cx.notify();
            }
        }
    }

    pub(crate) fn release_font_scale(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.scale_dragging.set(false);
        self.flush_font_scale(cx);
    }
    fn setting_input(&self, field: EditField, cx: &App) -> String {
        match field {
            EditField::LocalModel => &self.settings_ui.local_model,
            EditField::Languages => &self.settings_ui.languages,
        }
        .read(cx)
        .value()
        .to_string()
    }
    fn hydrate_settings_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_ui.initialized {
            return;
        }
        self.settings_ui.initialized = true;
        // A change whose save failed before the last quit comes back as the pending edit,
        // which the group's notice offers to retry; the saved value stays active until then.
        self.settings_ui.pending_generation = self.preferences.generation_intent().cloned();
        self.settings_ui.pending_application = self.preferences.application_intent().cloned();
        let value = self.generation_edit_base();
        let languages = value
            .subtitle_languages_draft
            .unwrap_or_else(|| value.preferred_subtitle_languages.join(", "));
        let model = value
            .local_model_draft
            .unwrap_or_else(|| value.options.asr_model.unwrap_or_default());
        self.settings_ui
            .languages
            .update(cx, |input, cx| input.set_value(languages, window, cx));
        self.settings_ui
            .local_model
            .update(cx, |input, cx| input.set_value(model, window, cx));
        self.settings_ui.prompt.update(cx, |input, cx| {
            input.set_value(
                value.prompt_draft.or(value.ai.prompt).unwrap_or_default(),
                window,
                cx,
            )
        });
    }
    pub(crate) fn settings_have_problem(&self) -> bool {
        [
            PreferenceGroup::Generation,
            PreferenceGroup::Application,
            PreferenceGroup::Services,
        ]
        .into_iter()
        .any(|group| self.preferences.is_blocked(group))
            || self.settings_ui.pending_generation.is_some()
            || self.settings_ui.pending_application.is_some()
            || !self.settings_ui.failures.is_empty()
            || self
                .settings_ui
                .editor
                .as_ref()
                .is_some_and(|editor| editor.save_failed)
    }

    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings {
            self.settings_origin = Some((self.page, window.focused(cx)));
        }
        self.navigate(Page::Settings, cx);
        // Event-time preparation, not a render side effect: first hydration of inputs
        // and the deduplicated model check.
        self.prepare_settings_view(window, cx);
        self.settings_ui.navigation_focus.focus(window, cx);
    }

    /// Settings returns to where it was opened from, refocusing what opened it.
    pub(crate) fn leave_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_generation_text(cx);
        let (page, focus) = self.settings_origin.take().unwrap_or((Page::New, None));
        if page == Page::New && !self.prepare_workbench_input(window, cx) {
            return;
        }
        self.navigate(page, cx);
        if let Some(focus) = focus {
            window.on_next_frame(move |window, cx| focus.focus(window, cx));
        }
    }

    pub(crate) fn prepare_settings_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hydrate_settings_inputs(window, cx);
        self.ensure_settings_model_diagnostic(cx);
        self.ensure_account_cards(cx);
    }

    pub(crate) fn select_settings_tab(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_generation_text(cx);
        self.flush_font_scale(cx);
        self.clear_appearance_scroll_pin();
        self.settings_tab = tab;
        self.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(0.)));
        // Capture builds can review the lower part of a category.
        #[cfg(feature = "capture")]
        if let Some(offset) = std::env::var("COURSE2MD_CAPTURE_SETTINGS_SCROLL")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
        {
            self.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(-offset)));
        }
        // Capture builds can review every disclosure expanded.
        #[cfg(feature = "capture")]
        if std::env::var_os("COURSE2MD_CAPTURE_SETTINGS_EXPANDED").is_some() {
            let ui = &mut self.settings_ui;
            ui.diagnostics_details_open = true;
            ui.model_details_open = true;
            ui.custom_languages = true;
            ui.show_prompt = true;
        }
        #[cfg(feature = "capture")]
        if let Ok(query) = std::env::var("COURSE2MD_CAPTURE_SETTINGS_SEARCH") {
            self.settings_ui
                .search
                .update(cx, |search, cx| search.set_value(query, window, cx));
            self.settings_search_changed(cx);
        }
        self.settings_ui.navigation_focus.focus(window, cx);
        self.ensure_account_cards(cx);
        cx.notify();
    }

    /// Services and accounts: bring account statuses and permissions up to date.
    fn ensure_account_cards(&mut self, cx: &mut Context<Self>) {
        if self.settings_tab == SettingsTab::Services {
            self.accounts
                .update(cx, |accounts, cx| accounts.refresh_youtube_access(cx));
            if self.codex.status.is_none() && !self.codex.busy() {
                self.codex_refresh_status(desktop_accounts::codex::CodexSurface::Settings, cx);
            }
        }
    }

    /// The categories settings search currently shows, in navigation order.
    fn visible_settings_tabs(&self, cx: &App) -> Vec<SettingsTab> {
        let query = self.settings_ui.search.read(cx).value().to_string();
        SettingsTab::ALL
            .into_iter()
            .filter(|tab| tab.matches(&query))
            .collect()
    }

    /// Search narrows the categories and moves to the first one that matches
    /// when the open category no longer does. Focus stays in the field.
    fn settings_search_changed(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_settings_tabs(cx);
        if !visible.contains(&self.settings_tab)
            && let Some(first) = visible.first()
        {
            self.settings_tab = *first;
            self.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(0.)));
            self.ensure_account_cards(cx);
        }
        cx.notify();
    }

    /// Arrow keys move between the categories search leaves visible.
    fn step_settings_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.visible_settings_tabs(cx);
        if visible.is_empty() {
            return;
        }
        let position = visible
            .iter()
            .position(|tab| *tab == self.settings_tab)
            .unwrap_or(0);
        let next = if forward {
            (position + 1) % visible.len()
        } else {
            (position + visible.len() - 1) % visible.len()
        };
        self.select_settings_tab(visible[next], window, cx);
    }

    fn settings_back_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let origin = self
            .settings_origin
            .as_ref()
            .map_or(Page::New, |(page, _)| *page);
        let name = match origin {
            Page::Library | Page::Result => course2md::tr!("笔记库"),
            Page::Task => course2md::tr!("任务"),
            _ => course2md::tr!("主页"),
        };
        let label = course2md::tr!("返回「{}」", name);
        MaterialTooltip::plain("settings-back-tip", label.clone()).trigger(
            IconButton::new("settings-back", symbols::arrow_back(), label)
                .variant(IconButtonVariant::Tonal)
                .tone(ButtonTone::Neutral)
                .on_click(cx.listener(|this, _, window, cx| this.leave_settings(window, cx))),
        )
    }

    /// The leading pane: the way back, the 设置 title, search and the categories as
    /// segmented lists grouped by relationship. It scrolls on its own.
    /// The categories with the title and search. A narrow window keeps them in a rail
    /// beside the content: the same tinted circles and selection, with the short names (S1).
    fn settings_navigation(&self, rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let visible = self.visible_settings_tabs(cx);
        let groups: [&[SettingsTab]; 3] = if rail {
            [&SettingsTab::ALL, &[], &[]]
        } else {
            [
                &[SettingsTab::Appearance, SettingsTab::Generation],
                &[SettingsTab::Services, SettingsTab::Storage],
                &[SettingsTab::Application],
            ]
        };
        let lists = groups.into_iter().filter_map(|tabs| {
            let items: Vec<_> = tabs
                .iter()
                .filter(|tab| visible.contains(tab))
                .map(|&tab| {
                    ListItem::new(("settings-tab", tab.index()), tab.label())
                        .when(!rail, |item| item.supporting(tab.subtitle()))
                        .leading(ListLeading::Tinted(tab.icon().into(), tab.tint(), 40.))
                        .selected(self.settings_tab == tab)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_settings_tab(tab, window, cx)
                        }))
                })
                .collect();
            (!items.is_empty()).then(|| segmented_list(items))
        });
        let lists: Vec<_> = lists.collect();
        let list = self
            .settings_tab_keys(
                v_flex()
                    .id("settings-categories")
                    .w_full()
                    .min_w_0()
                    .gap(rem(16.)),
                cx,
            )
            .children(lists);
        div()
            .id("settings-navigation")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(rem(16.))
                    .pb(rem(64.))
                    .child(self.settings_header(cx))
                    .child(self.settings_search(cx))
                    .child(list),
            )
            .into_any_element()
    }

    /// The way back and the 设置 title.
    fn settings_header(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .min_h(rem(56.))
            .items_center()
            .gap(rem(16.))
            .child(self.settings_back_button(cx))
            .child(
                ui::page_title("settings-page-title", course2md::tr!("设置"))
                    .min_w_0()
                    .truncate(),
            )
    }

    /// Narrow or wide, the search stays: the pane is narrower, not poorer (V2).
    fn settings_search(&self, cx: &mut Context<Self>) -> SearchField {
        {
            SearchField::new(&self.settings_ui.search)
                .id("settings-search")
                .field_style(SearchFieldStyle::Surface)
                .leading(
                    Icon::from(symbols::search())
                        .size(rem(24.))
                        .color(color(ColorRole::ON_SURFACE_VARIANT)),
                )
                .when(
                    !self.settings_ui.search.read(cx).value().is_empty(),
                    |field| {
                        field.trailing(
                            IconButton::new(
                                "settings-search-clear",
                                symbols::close(),
                                course2md::tr!("清除搜索"),
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settings_ui
                                        .search
                                        .update(cx, |state, cx| state.set_value("", window, cx));
                                    this.settings_search_changed(cx);
                                },
                            )),
                        )
                    },
                )
        }
    }

    /// The categories as one menu field, for a window and text size that leave no
    /// room for a pane beside the content: it names the current category with its
    /// icon, and lists every category the search leaves.
    fn settings_category_menu(&self, cx: &mut Context<Self>) -> ExposedDropdown {
        let visible = self.visible_settings_tabs(cx);
        let selected = visible.iter().position(|tab| *tab == self.settings_tab);
        let options = visible.iter().map(|tab| tab.label().to_owned());
        ExposedDropdown::new("settings-category", course2md::tr!("设置分类"))
            .variant(TextFieldVariant::Outlined)
            .shape(TextFieldShape::Rounded)
            .leading_icon(Icon::from(self.settings_tab.icon()))
            .options(options)
            .selected(selected)
            .full_width()
            .open(self.settings_ui.category_menu_open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.settings_ui.category_menu_open = *open;
                cx.notify();
            }))
            .on_select(cx.listener(move |this, index: &usize, window, cx| {
                this.settings_ui.category_menu_open = false;
                if let Some(tab) = visible.get(*index) {
                    this.select_settings_tab(*tab, window, cx);
                }
                cx.notify();
            }))
    }

    /// The categories' keyboard: arrows and Home/End choose, as in a list.
    fn settings_tab_keys(&self, list: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        list.key_context("SettingsTabs")
            .track_focus(&self.settings_ui.navigation_focus)
            .tab_stop(false)
            .on_action(cx.listener(|this, _: &NextSettingsTab, window, cx| {
                this.step_settings_tab(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousSettingsTab, window, cx| {
                this.step_settings_tab(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FirstSettingsTab, window, cx| {
                if let Some(first) = this.visible_settings_tabs(cx).first() {
                    this.select_settings_tab(*first, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &LastSettingsTab, window, cx| {
                if let Some(last) = this.visible_settings_tabs(cx).last() {
                    this.select_settings_tab(*last, window, cx)
                }
            }))
    }

    /// What is wrong with this category's saves, and a way to the others' failures.
    fn settings_notices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut notices = Vec::new();
        for (group, target) in [
            (PreferenceGroup::Generation, SettingsTab::Generation),
            (PreferenceGroup::Services, SettingsTab::Services),
            (PreferenceGroup::Application, SettingsTab::Appearance),
        ] {
            let failed = self
                .settings_group_notice(group)
                .filter(|(_, error)| *error);
            if self.settings_tab.group() == Some(group) {
                if self.preferences.is_blocked(group) || failed.is_some() {
                    notices.push(self.group_feedback(group, cx).into_any_element());
                }
            } else if let Some((message, _)) = failed {
                notices.push(
                    notice_banner(
                        ("settings-failed-group", target.index()),
                        NoticeKind::Danger,
                        message,
                    )
                    .child(
                        material_button(
                            ("open-failed-settings-group", target.index()),
                            ButtonVariant::Text,
                        )
                        .child(course2md::tr!("前往「{}」", target.label()))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.select_settings_tab(target, window, cx);
                            },
                        )),
                    )
                    .into_any_element(),
                );
            }
        }
        notices
    }

    pub fn settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Rendering has no side effects: hydration and diagnostics run from event entries such as
        // open_settings, select_settings_tab and restore_ordinary_preferences.
        let layout = SettingsLayout::of(window);
        let compact = layout == SettingsLayout::Rail;
        // A search that matches nothing says so here, where the category would be, and
        // shows none of the categories it ruled out (V7).
        let no_match = self.visible_settings_tabs(cx).is_empty();
        let content = match self.settings_tab {
            _ if no_match => self.settings_no_match(cx),
            SettingsTab::Generation => self.generation_settings_page(window, cx),
            SettingsTab::Services => self.services_settings_page(window, cx),
            SettingsTab::Storage => self.storage_settings_page(cx),
            SettingsTab::Application => self.application_settings_page(cx),
            SettingsTab::Appearance => self.appearance_page(window, cx),
        };
        let single = layout == SettingsLayout::Single;
        let heading = (!no_match).then(|| {
            v_flex()
                .w_full()
                .min_w_0()
                .gap(rem(6.))
                // In one column the category menu names the category.
                .when(!single, |heading| {
                    heading.child(h_flex().min_h(rem(56.)).child(ui::page_title(
                        "settings-category-heading",
                        self.settings_tab.label(),
                    )))
                })
                .when(self.settings_tab == SettingsTab::Generation, |view| {
                    view.child(TileScale::Regular.support(
                        "generation-default-explanation",
                        course2md::tr!(
                            "每次转换都使用这里的设置；更改会用于之后开始的处理，包括还在等待的任务"
                        ),
                    ))
                })
        });
        if self.settings_tab == SettingsTab::Appearance && self.settings_ui.scale_scroll_pin {
            self.scrolls[Page::Settings as usize].set_offset(point(px(0.), px(0.)));
        }
        let scroll = &self.scrolls[Page::Settings as usize];
        let notices: Vec<_> = self.settings_notices(cx).into_iter().collect();
        if single {
            return self.settings_single_column(heading, notices, content, cx);
        }
        let navigation = self.settings_navigation(compact, cx);
        let panel = v_flex()
            .relative()
            .id("settings-panel")
            .flex_1()
            .max_w(rem(760.))
            .min_w_0()
            .min_h_0()
            .h_full()
            .gap(rem(16.))
            .when(!notices.is_empty(), |panel| {
                panel.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .pr(px(24.))
                        .gap(rem(8.))
                        .children(notices),
                )
            })
            .child(
                self.settings_content_scroll(
                    // Ordinary category navigation retains stable composition without
                    // page re-entry fades; the right inset is the scrollbar's gutter.
                    div().w_full().min_w_0().pr(px(24.)).pb(rem(64.)).child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap(rem(28.))
                            .children(heading)
                            .child(content),
                    ),
                    cx,
                )
                .flex_1()
                .w_full(),
            )
            .child(Scrollbar::vertical(scroll));
        h_flex()
            .size_full()
            .max_w(rem(1120.))
            .mx_auto()
            .min_h_0()
            .items_start()
            .pt(rem(8.))
            .gap(rem(if compact { 16. } else { 40. }))
            .child(
                div()
                    // Narrow, the list keeps its circles and whole names.
                    .w(rem(if compact {
                        settings_rail_width(window)
                    } else {
                        320.
                    }))
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .child(navigation),
            )
            .child(panel)
            .into_any_element()
    }

    /// Settings in one column, for a window and text size that leave no room for a
    /// pane beside the content: the way back, the search and the category menu
    /// scroll with the category, so nothing is cut at any text size.
    fn settings_single_column(
        &self,
        heading: Option<Div>,
        notices: Vec<AnyElement>,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scroll = &self.scrolls[Page::Settings as usize];
        let has_tabs = !self.visible_settings_tabs(cx).is_empty();
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(
                self.settings_content_scroll(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .max_w(rem(760.))
                        .mx_auto()
                        .pt(rem(8.))
                        .pr(px(24.))
                        .pb(rem(64.))
                        .gap(rem(16.))
                        .child(self.settings_header(cx))
                        .child(self.settings_search(cx))
                        .when(has_tabs, |column| {
                            column.child(self.settings_category_menu(cx))
                        })
                        .children(notices)
                        .child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .pt(rem(12.))
                                .gap(rem(28.))
                                .children(heading)
                                .child(content),
                        ),
                    cx,
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(scroll))
            .into_any_element()
    }

    /// The content pane while the search matches no category: what happened and the
    /// way back to every category.
    fn settings_no_match(&self, cx: &mut Context<Self>) -> AnyElement {
        crate::course_library::empty_state(
            symbols::search(),
            course2md::tr!("没有匹配的设置"),
            None,
        )
        .mt(rem(64.))
        .child(
            material_button("settings-no-match-clear", ButtonVariant::Text)
                .icon(symbols::close())
                .child(course2md::tr!("清除搜索"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settings_ui
                        .search
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    this.settings_search_changed(cx);
                })),
        )
        .into_any_element()
    }

    fn services_settings_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut view = v_flex().w_full().min_w_0().gap(rem(28.));
        let (account, youtube) = self.accounts.update(cx, |accounts, cx| {
            (
                accounts.account_row(course2md::tr!("Bilibili 账号"), window, cx),
                accounts.youtube_row(window, cx),
            )
        });
        view = view.child(self.settings_fields(
            "account-settings-heading",
            course2md::tr!("来源账号"),
            vec![
                ui::Field::content("bilibili-account-row", account),
                ui::Field::content("youtube-account-row", youtube),
            ],
        ));
        let latest = self.preferences.latest_versions();
        for (purpose, heading_id, heading, add_label) in [
            (
                ServicePurpose::Ai,
                "ai-services-heading",
                course2md::tr!("AI 服务"),
                course2md::tr!("添加 AI 服务"),
            ),
            (
                ServicePurpose::Speech,
                "speech-services-heading",
                course2md::tr!("语音服务"),
                course2md::tr!("添加语音服务"),
            ),
        ] {
            let services: Vec<_> = latest
                .values()
                .filter(|version| {
                    version.config.protocol.purpose() == purpose
                        && !self
                            .preferences
                            .service_retired_in_snapshot(&version.service_id)
                })
                .collect();
            // Without a speech service, recognition runs on this device.
            let hint = if purpose == ServicePurpose::Speech && services.is_empty() {
                course2md::tr!("未添加时使用本机识别")
            } else {
                ""
            };
            let mut fields: Vec<_> = services
                .iter()
                .map(|version| self.service_row(version, cx))
                .collect();
            fields.push(
                ui::Field::add(
                    format!("add-service-{}", purpose as usize),
                    add_label,
                    cx.listener(move |this, _, window, cx| {
                        this.open_settings_service_editor(purpose, None, window, cx);
                    }),
                )
                .hint(hint),
            );
            view = view.child(self.settings_fields(heading_id, heading, fields));
        }
        view.into_any_element()
    }

    /// One saved service: what it is, whether it works, and its commands in a menu that
    /// the row's ⋯ button and a right-click open alike. The row itself opens the editor.
    fn service_row(&self, version: &ServiceVersion, cx: &mut Context<Self>) -> ui::Field {
        let id = version.id.clone();
        let protocol = version.config.protocol;
        let purpose = protocol.purpose();
        let defaults = self.preferences.default_refs();
        let default_version = match purpose {
            ServicePurpose::Speech => defaults.asr.as_deref(),
            ServicePurpose::Ai => defaults.llm.as_deref(),
        }
        .and_then(|id| self.preferences.version(id))
        .filter(|default| default.service_id == version.service_id);
        let is_default = default_version.is_some_and(|default| default.id == version.id);
        // Backups stand behind a default AI service, which is not its own backup.
        let backup =
            (purpose == ServicePurpose::Ai && defaults.llm.is_some() && default_version.is_none())
                .then(|| {
                    self.preferences
                        .backup_services()
                        .iter()
                        .any(|backup| backup.id == version.id)
                });
        let tests = self.service_tests(version);
        let mut detail = vec![protocol.choice_label().to_owned()];
        let host = version.config.host();
        if protocol != ServiceProtocol::CodexResponses && !host.is_empty() {
            detail.push(host);
        }
        detail.push(version.config.model.clone());
        let mut lines = vec![(detail.join(" · "), false)];
        if let Some(default) = default_version.filter(|default| default.id != version.id) {
            lines.push((
                course2md::tr!(
                    "以后生成的笔记仍使用修改前的配置 · {}",
                    default.config.model
                ),
                false,
            ));
        }
        // An account action started here reports here.
        if protocol == ServiceProtocol::CodexResponses {
            lines.extend(
                self.codex
                    .notice_on(desktop_accounts::codex::CodexSurface::Settings),
            );
        }
        lines.extend(
            tests
                .iter()
                .filter(|(_, evidence)| evidence.outcome != preferences::TestOutcome::Passed)
                .map(|(kind, evidence)| {
                    (
                        course2md::tr!("{}：{}", kind.label(), evidence.message),
                        false,
                    )
                }),
        );
        let mut status = vec![self.service_status(version, &tests)];
        if is_default {
            status.insert(0, (StatusKind::Tonal, course2md::tr!("默认")));
        } else if backup == Some(true) {
            status.insert(0, (StatusKind::Tonal, course2md::tr!("备用")));
        }
        let actions = self.service_actions(version, is_default, backup, cx);
        let menu = CommandsButton {
            id: ElementId::Name(format!("service-actions-{id}").into()),
            label: course2md::tr!("服务操作").into(),
            subject: Some(course2md::tr!("{} 操作", version.config.name).into()),
            commands: actions.clone(),
            width: Some(MENU_WIDTH),
            tonal: false,
        };
        let row = ui::Resource {
            id: SharedString::from(format!("saved-service-{id}")),
            icon: service_form::protocol_icon(protocol).into(),
            tint: if purpose == ServicePurpose::Ai {
                Tint::Purple
            } else {
                Tint::Teal
            },
            title: version.config.name.clone().into(),
            status,
            busy: false,
            lines,
            mono: false,
            below: Vec::new(),
            actions: vec![menu.into_any_element()],
        }
        .row(cx);
        let open_version = id.clone();
        let open = cx.listener(move |this, _, window, cx| {
            this.open_settings_service_editor(purpose, Some(open_version.clone()), window, cx);
        });
        ui::Field::tile(format!("saved-service-row-{id}"), move |outer| {
            with_context_menu(
                SharedString::from(format!("service-context-{id}")),
                command_context_menu(
                    SharedString::from(format!("service-context-menu-{id}")),
                    Some(MENU_WIDTH),
                    actions,
                ),
                TileScale::Regular
                    .button(SharedString::from(format!("saved-service-{id}")), outer)
                    .on_click(open)
                    .child(row),
            )
            .w_full()
            .min_w_0()
            .into_any_element()
        })
    }

    /// 打开 → 处理 → 管理 → 危险, the order every context menu follows.
    fn service_actions(
        &self,
        version: &ServiceVersion,
        is_default: bool,
        backup: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Vec<Command> {
        let desktop = cx.weak_entity();
        let purpose = version.config.protocol.purpose();
        let open = |test: bool| {
            let id = version.id.clone();
            move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                if this.open_settings_service_editor(purpose, Some(id.clone()), window, cx) && test
                {
                    this.start_service_test(window, cx);
                }
            }
        };
        let (default_id, service_id) = (version.id.clone(), version.service_id.clone());
        let mut actions = vec![
            Command::new(
                course2md::tr!("测试连接"),
                symbols::science(),
                &desktop,
                open(true),
            ),
            Command::new(
                course2md::tr!("编辑…"),
                symbols::edit(),
                &desktop,
                open(false),
            ),
            Command::new(
                if is_default {
                    course2md::tr!("已是默认服务")
                } else {
                    course2md::tr!("设为默认服务")
                },
                symbols::check_circle(),
                &desktop,
                move |this, window, cx| {
                    this.confirm_default_service(default_id.clone(), window, cx)
                },
            )
            .disabled(is_default),
        ];
        if let Some(is_backup) = backup {
            let id = version.id.clone();
            actions.push(Command::new(
                if is_backup {
                    course2md::tr!("不再作为备用服务")
                } else {
                    course2md::tr!("设为备用服务")
                },
                symbols::swap_vert(),
                &desktop,
                move |this, _, cx| this.set_backup_service(&id, !is_backup, cx),
            ));
        }
        if let Some(last) = actions.pop() {
            actions.push(last.ends_group());
        }
        if version.config.protocol == ServiceProtocol::CodexResponses
            && matches!(
                self.codex.status,
                Some(course2md::login::codex::LoginStatus::Connected)
            )
        {
            actions.push(
                Command::new(
                    course2md::tr!("退出 ChatGPT 账号"),
                    symbols::logout(),
                    &desktop,
                    |this, _, cx| {
                        this.codex_logout(desktop_accounts::codex::CodexSurface::Settings, cx)
                    },
                )
                .disabled(self.codex.busy()),
            );
        }
        actions.push(
            Command::new(
                course2md::tr!("删除服务…"),
                symbols::delete(),
                &desktop,
                move |this, window, cx| this.confirm_delete_service(service_id.clone(), window, cx),
            )
            .danger(),
        );
        actions
    }

    fn service_tests(
        &self,
        version: &ServiceVersion,
    ) -> Vec<(TestKind, &preferences::ServiceTestEvidence)> {
        let kinds: &[TestKind] = if version.config.protocol.purpose() == ServicePurpose::Speech {
            &[TestKind::Speech]
        } else {
            &[TestKind::Proofread, TestKind::Summary, TestKind::Vision]
        };
        kinds
            .iter()
            .filter_map(|kind| {
                self.preferences
                    .test_evidence(&version.config, kind.contract())
                    .map(|evidence| (*kind, evidence))
            })
            .collect()
    }

    /// One status per service: an account's sign-in state, otherwise what its tests
    /// established.
    fn service_status(
        &self,
        version: &ServiceVersion,
        tests: &[(TestKind, &preferences::ServiceTestEvidence)],
    ) -> (StatusKind, &'static str) {
        if version.config.protocol == ServiceProtocol::CodexResponses {
            return crate::codex_ui::codex_badge(&self.codex);
        }
        if tests.is_empty() {
            (StatusKind::Neutral, course2md::tr!("尚未测试"))
        } else if tests
            .iter()
            .all(|(_, evidence)| evidence.outcome == preferences::TestOutcome::Passed)
        {
            (StatusKind::Success, course2md::tr!("测试通过"))
        } else {
            (StatusKind::Warning, course2md::tr!("测试未通过"))
        }
    }

    fn setting_input_changed(&mut self, field: EditField, cx: &mut Context<Self>) {
        if !self.settings_ui.initialized {
            return;
        }
        let input = self.setting_input(field, cx);
        let mut next = self.generation_edit_base();
        match field {
            EditField::LocalModel => {
                let model = input.trim();
                let desired = (!model.is_empty()).then(|| model.to_owned());
                if next.options.asr_model == desired && next.local_model_draft.is_none() {
                    return;
                }
                next.options.asr_model = desired;
                next.local_model_draft = None;
            }
            EditField::Languages => {
                if valid_subtitle_languages(&input) {
                    let languages = parse_subtitle_languages(&input);
                    if next.preferred_subtitle_languages == languages
                        && next.subtitle_languages_draft.is_none()
                    {
                        return;
                    }
                    next.preferred_subtitle_languages = languages;
                    next.subtitle_languages_draft = None;
                } else {
                    if next.subtitle_languages_draft.as_deref() == Some(input.as_str()) {
                        return;
                    }
                    next.subtitle_languages_draft = Some(input);
                }
            }
        }
        self.stage_generation_text(next, cx);
    }
    fn save_prompt_draft(&mut self, cx: &mut Context<Self>) {
        if !self.settings_ui.initialized {
            return;
        }
        let text = self.settings_ui.prompt.read(cx).value().to_string();
        let trimmed = text.trim();
        let desired = (!trimmed.is_empty() && trimmed != course2md::llm::DEFAULT_PROMPT.trim())
            .then(|| trimmed.to_owned());
        let mut next = self.generation_edit_base();
        if next.ai.prompt == desired && next.prompt_draft.is_none() {
            return;
        }
        next.ai.prompt = desired;
        next.prompt_draft = None;
        self.stage_generation_text(next, cx);
    }
    fn stage_generation_text(&mut self, next: GenerationPreferences, cx: &mut Context<Self>) {
        self.settings_ui.unsaved_text = Some(next);
        self.settings_ui.text_flush = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TEXT_SAVE_DELAY_MS))
                .await;
            let _ = this.update(cx, |this, cx| this.flush_generation_text(cx));
        }));
    }
    /// Writes typed text that is still only in memory.
    pub(crate) fn flush_generation_text(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.text_flush = None;
        if let Some(next) = self.settings_ui.unsaved_text.take() {
            self.save_generation_text_draft(next, cx);
        }
    }
    /// Whole-value commits include any typed text, so the staged copy is superseded.
    pub(crate) fn discard_staged_generation_text(&mut self) {
        self.settings_ui.text_flush = None;
        self.settings_ui.unsaved_text = None;
    }
    fn save_generation_text_draft(&mut self, next: GenerationPreferences, cx: &mut Context<Self>) {
        let previous = self
            .ordinary_preferences_submit_issue()
            .map(|issue| issue.message);
        let result = self.preferences.save_generation(next.clone());
        self.settings_ui.pending_generation = pending_after_save(&result, next);
        match result {
            Ok(()) => {
                self.clear_settings_failure(PreferenceGroup::Generation);
                self.refresh_preference_defaults(cx);
                self.clear_resolved_generation_errors(previous);
            }
            Err(error) => {
                self.set_settings_save_failure(PreferenceGroup::Generation, &error);
            }
        }
        cx.notify();
    }
    /// Runs a blocking credential step off the UI thread, then continues in
    /// this window with its result. The system vault can block on a prompt or
    /// a locked keychain, so the interface never waits on it.
    pub(crate) fn run_vault_step<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn crate::credentials::CredentialVault) -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let vault = self.preferences.vault();
        let task = crate::spawn_blocking_io(move || work(vault.as_ref()));
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let Some(result) = task.await else {
                return;
            };
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |this, cx| then(this, result, window, cx));
            });
        })
        .detach();
    }

    /// Forgets credentials no configuration uses, off the UI thread. A
    /// failure leaves an orphaned entry that no configuration refers to.
    /// The settings search says what it does in the interface language.
    pub(crate) fn relocalize_settings_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_ui.search.update(cx, |input, cx| {
            input.set_placeholder(search_placeholder(), window, cx)
        });
    }

    pub(crate) fn forget_credentials(&self, references: Vec<crate::credentials::CredentialRef>) {
        if references.is_empty() {
            return;
        }
        let vault = self.preferences.vault();
        drop(crate::spawn_blocking_io(move || {
            preferences::Store::remove_credentials(vault.as_ref(), &references)
        }));
    }

    /// Records why a group's save failed; it shows until the next save succeeds.
    pub(crate) fn set_settings_failure(&mut self, group: PreferenceGroup, message: String) {
        self.settings_ui.failure_details.remove(&group);
        self.settings_ui.backup_choice_failed = false;
        self.settings_ui.failures.insert(group, message);
    }
    pub(crate) fn clear_settings_failure(&mut self, group: PreferenceGroup) {
        self.settings_ui.failures.remove(&group);
        self.settings_ui.failure_details.remove(&group);
        self.settings_ui.expanded_feedback.remove(&group);
    }
    pub(crate) fn set_settings_save_failure(
        &mut self,
        group: PreferenceGroup,
        error: &anyhow::Error,
    ) {
        self.set_settings_failure(group, preferences::save_failure_message(group, error));
        self.settings_ui.failure_details.insert(
            group,
            course2md::tr!(
                "设置目录：{}\n{}",
                self.preferences.root().display(),
                format!("{error:#}")
            ),
        );
    }
    pub(crate) fn settings_group_notice(&self, group: PreferenceGroup) -> Option<(String, bool)> {
        if let Some(message) = self.settings_ui.failures.get(&group) {
            return Some((message.clone(), true));
        }
        self.preferences
            .issues()
            .iter()
            .rev()
            .find(|issue| issue.group == group)
            .map(|issue| {
                (
                    issue.message.clone(),
                    issue.kind != preferences::SettingsIssueKind::Recovered,
                )
            })
    }
    /// A group's failure with its recovery: retry a kept edit, read what went wrong,
    /// or set aside a file that cannot be read. The edit stays until one of them works.
    pub(crate) fn group_feedback(&self, group: PreferenceGroup, cx: &mut Context<Self>) -> Div {
        let index = group as usize;
        let (message, error) = self.settings_group_notice(group).unwrap_or_default();
        let pending = match group {
            PreferenceGroup::Generation => self.settings_ui.pending_generation.is_some(),
            PreferenceGroup::Application => self.settings_ui.pending_application.is_some(),
            PreferenceGroup::Services => false,
        };
        let detail = self
            .settings_ui
            .failure_details
            .get(&group)
            .cloned()
            .or_else(|| {
                self.preferences
                    .issues()
                    .iter()
                    .rev()
                    .find(|issue| issue.group == group)
                    .and_then(|issue| issue.detail.clone())
            });
        let expanded = self.settings_ui.expanded_feedback.contains(&group);
        let toggle = detail.is_some().then(|| {
            material_button(("settings-feedback-details", index), ButtonVariant::Text)
                .icon(symbols::info())
                .child(if expanded {
                    course2md::tr!("收起技术详情")
                } else {
                    course2md::tr!("查看技术详情")
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.settings_ui.expanded_feedback.remove(&group) {
                        this.settings_ui.expanded_feedback.insert(group);
                    }
                    cx.notify();
                }))
        });
        let banner = notice_banner(
            ("settings-group-feedback", index),
            if error {
                NoticeKind::Danger
            } else {
                NoticeKind::Info
            },
            message,
        )
        .when(error && pending, |banner| {
            banner.child(
                material_button(("retry-settings-save", index), ButtonVariant::Tonal)
                    .icon(symbols::refresh())
                    .child(course2md::tr!("重试保存"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry_ordinary_preferences(group, cx);
                    })),
            )
        })
        .children(toggle)
        .when(self.preferences.is_blocked(group), |banner| {
            banner.child(
                material_button(("reset-settings-group", index), ButtonVariant::Text)
                    .icon(symbols::refresh())
                    .child(course2md::tr!("保留原文件并重置这些设置"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.restore_ordinary_preferences(group, window, cx);
                    })),
            )
        });
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(rem(8.))
            .child(banner)
            .when_some(detail.filter(|_| expanded), |view, detail| {
                view.child(
                    div()
                        .id(("settings-feedback-technical-scroll", index))
                        .w_full()
                        .min_w_0()
                        .max_h(rem(140.))
                        .overflow_y_scroll()
                        .px(rem(12.))
                        .child(
                            TileScale::Regular
                                .support(("settings-feedback-technical", index), detail),
                        ),
                )
            })
    }
    pub(super) fn register_storage_location(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick = crate::pick_single_path(true, course2md::tr!("添加笔记库位置"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = match pick.await {
                crate::PathPick::Selected(path) => Some(path),
                crate::PathPick::Cancelled => None,
                crate::PathPick::Failed(error) => {
                    let message = course2md::tr!("无法选择文件夹：{}", format!("{error:#}"));
                    let _ = this.update(cx, |this, cx| this.storage_location_failed(message, cx));
                    None
                }
                crate::PathPick::Interrupted(error) => {
                    let message = course2md::tr!("无法打开文件选择器：{}", error);
                    let _ = this.update(cx, |this, cx| this.storage_location_failed(message, cx));
                    None
                }
            };
            let Some(path) = path else { return };
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or(course2md::tr!("笔记库"))
                .to_owned();
            let lists = this.update(cx, |this, cx| {
                let libraries = &this.workspace(cx)?.state.libraries;
                Some((
                    libraries.iter().map(|l| l.root.clone()).collect::<Vec<_>>(),
                    libraries.iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
                ))
            });
            let Ok(Some((roots, ids))) = lists else {
                return;
            };
            let prepared = crate::spawn_blocking_result(move || {
                crate::workspace::Workspace::prepare_library(path, name, false, &roots, &ids)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let registered = prepared.and_then(|prepared| {
                    this.with_workspace(cx, |workspace| {
                        workspace.register_prepared_library(&prepared)
                    })
                    .ok_or_else(|| anyhow!(course2md::tr!("笔记库记录暂时不可用")))??;
                    Ok(prepared.duplicate)
                });
                match registered {
                    Ok(duplicate) => {
                        this.message = Some(
                            if duplicate {
                                course2md::tr!("这个文件夹已是笔记库位置")
                            } else {
                                course2md::tr!("已添加笔记库位置")
                            }
                            .into(),
                        );
                        this.refresh_library(cx);
                    }
                    Err(error) => this.storage_location_failed(
                        course2md::tr!("笔记库位置尚未添加：{}", format!("{error:#}")),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn storage_location_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if self.page == Page::Library {
            self.library_ui.notice = Some(message);
        } else {
            self.storage_ui.error = Some(message);
        }
        cx.notify();
    }
    fn application_settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w_full()
            .min_w_0()
            .gap(rem(28.))
            .child(self.settings_fields(
                "diagnostics-heading",
                course2md::tr!("运行检查"),
                self.environment_fields(cx),
            ))
            .child(
                self.settings_fields(
                    "about-heading",
                    course2md::tr!("关于"),
                    crate::about::fields(ui::Field::inline(
                        "restart-onboarding-row",
                        course2md::tr!("首次设置"),
                        material_button("restart-onboarding", ButtonVariant::Outlined)
                            .tone(ButtonTone::Accent)
                            .icon(symbols::restart_alt())
                            .child(course2md::tr!("重新运行"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_onboarding(window, cx);
                            })),
                    )),
                ),
            )
            .into_any_element()
    }
    pub(crate) fn commit_application(
        &mut self,
        next: ApplicationPreferences,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous_scale = self.preferences.application().font_scale;
        self.settings_ui.scale_preview = None;
        self.settings_ui.scale_save = None;
        self.settings_ui.scale_dragging.set(false);
        let saved = match self.preferences.save_application(next.clone()) {
            Ok(()) => {
                self.settings_ui.pending_application = None;
                self.desktop_settings = self.preferences.application().desktop.clone();
                cx.set_reduce_motion(self.desktop_settings.reduce_motion);
                self.clear_settings_failure(PreferenceGroup::Application);
                if self.page == Page::Settings
                    && self.settings_tab == SettingsTab::Appearance
                    && (self.preferences.application().font_scale - previous_scale).abs()
                        > f32::EPSILON
                {
                    self.pin_appearance_scroll_top(Some(self.preferences.application().font_scale));
                }
                true
            }
            Err(error) => {
                self.settings_ui.pending_application = Some(next);
                self.set_settings_save_failure(PreferenceGroup::Application, &error);
                false
            }
        };
        cx.notify();
        saved
    }
    /// Programs the app runs, and whether each was found.
    fn program_facts(
        &self,
        environment: &crate::environment::Environment,
    ) -> Vec<(&'static str, bool)> {
        let mut tools = vec![
            (course2md::tr!("转换程序"), environment.engine),
            ("ffmpeg", environment.ffmpeg),
            ("ffprobe", environment.ffprobe),
            ("yt-dlp", environment.ytdlp),
        ];
        if matches!(
            self.preferences
                .generation()
                .options
                .provider
                .unwrap_or_else(|| self.recommended_local_provider()),
            course2md::config::AsrProvider::Cpu | course2md::config::AsrProvider::Gpu
        ) {
            tools.push(("llama-server", environment.llama));
            if cfg!(windows) {
                tools.push((
                    course2md::tr!("Microsoft Visual C++ 运行库"),
                    environment.vc_runtime,
                ));
            }
        }
        tools
    }

    /// 运行检查: one conclusion, the capabilities it covers, then 诊断详情 with the facts
    /// behind it. Failures stay visible: the conclusion says so and each capability says
    /// whether it is ready.
    fn environment_fields(&self, cx: &mut Context<Self>) -> Vec<ui::Field> {
        let Some(e) = &self.environment else {
            let status = ui::AsyncStatus::Busy(course2md::tr!("正在检查本机能力…").into());
            return vec![ui::Field::content(
                "diagnostic-checking",
                div().children(ui::async_status(
                    "diagnostic-checking-status",
                    &status,
                    None,
                    cx,
                )),
            )];
        };
        let provider = self
            .preferences
            .generation()
            .options
            .provider
            .unwrap_or_else(|| self.recommended_local_provider());
        let speech_service = provider == course2md::config::AsrProvider::Api;
        let local_ready = e.engine
            && match provider {
                course2md::config::AsrProvider::Coreml => e.apple,
                course2md::config::AsrProvider::Gpu => e.llama && e.vc_runtime && e.gpu.is_some(),
                course2md::config::AsrProvider::Cpu => e.llama && e.vc_runtime,
                course2md::config::AsrProvider::Npu => e.npu(),
                course2md::config::AsrProvider::Api => false,
            };
        let capabilities = [
            (
                course2md::tr!("视频处理与导出"),
                e.engine && e.ffmpeg && e.ffprobe,
                false,
            ),
            (course2md::tr!("读取在线视频"), e.ytdlp, false),
            (course2md::tr!("本机识别环境"), local_ready, speech_service),
        ];
        let checked = capabilities.iter().filter(|(_, _, unused)| !unused).count();
        let failed = capabilities
            .iter()
            .filter(|(_, ready, unused)| !ready && !unused)
            .count();
        let recheck = material_button("refresh-environment", ButtonVariant::Tonal)
            .icon(symbols::refresh())
            .child(course2md::tr!("重新检查"))
            .on_click(cx.listener(|this, _, _, cx| this.refresh_environment(cx)));
        let (summary_icon, summary_tint, summary_title, summary_detail) = if failed == 0 {
            (
                symbols::check_circle(),
                Tint::Green,
                SharedString::from(course2md::tr!("一切正常")),
                Some(if checked == 1 {
                    course2md::tr!("1 项检查已通过").to_owned()
                } else {
                    course2md::tr!("{} 项检查全部通过", checked)
                }),
            )
        } else {
            // The conclusion names what does not work; the chips below say the rest.
            let broken: Vec<&str> = capabilities
                .iter()
                .filter(|(_, ready, unused)| !ready && !unused)
                .map(|(label, _, _)| *label)
                .collect();
            (
                symbols::warning(),
                Tint::Amber,
                SharedString::from(course2md::tr!("{}不可用", broken.join("、"))),
                None,
            )
        };
        // The capabilities sit on the summary's text ruler.
        let chips = capabilities
            .iter()
            .enumerate()
            .map(|(index, (label, ready, unused))| {
                let (kind, state) = if *unused {
                    (StatusKind::Neutral, course2md::tr!("当前未使用"))
                } else if *ready {
                    (StatusKind::Success, course2md::tr!("可用"))
                } else {
                    (StatusKind::Warning, course2md::tr!("待修复"))
                };
                status_fact_chip(
                    ("diagnostic-capability", index),
                    course2md::tr!("{}：{}", *label, state),
                    kind,
                )
                .child(*label)
            });
        // The circle leads; the conclusion, its recheck and the chips share one ruler
        // beside it, so whatever wraps lines up with the text (U23).
        let summary = h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(rem(16.))
            .child(tinted_icon(summary_icon, summary_tint, ui::RESOURCE_ICON))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(rem(16.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .min_h(ui::RESOURCE_ICON)
                            .items_center()
                            // The recheck stays at the conclusion's end; a long
                            // conclusion wraps in its own column.
                            .gap(rem(16.))
                            .child(
                                TileScale::Regular
                                    .text(
                                        "diagnostic-summary",
                                        summary_title,
                                        summary_detail.map(Into::into),
                                    )
                                    .flex_1()
                                    .flex_basis(rem(200.)),
                            )
                            .child(div().flex_shrink_0().child(recheck)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(rem(8.))
                            .flex_wrap()
                            .children(chips),
                    ),
            );
        let mut fields = vec![ui::Field::content("diagnostic-conclusion", summary)];
        if !speech_service
            && !local_ready
            && let Some(issue) = self
                .engine_issue(provider)
                .filter(|issue| *issue != model_diagnostics::DeviceIssue::Engine)
        {
            fields.push(ui::Field::content(
                "diagnostic-engine-obstacle-row",
                self.engine_obstacle("diagnostic-engine-obstacle", issue, false, cx),
            ));
        }
        // A missing media program: its repair beside the check, not inside the details.
        let missing_tools: Vec<&str> = [
            ("ffmpeg", e.ffmpeg),
            ("ffprobe", e.ffprobe),
            ("yt-dlp", e.ytdlp),
        ]
        .into_iter()
        .filter_map(|(name, found)| (!found).then_some(name))
        .collect();
        if e.engine && !missing_tools.is_empty() {
            let command = media_install_command();
            let actions = h_flex()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .child(
                    material_button("repair-media-download-app", ButtonVariant::Text)
                        .icon(symbols::download())
                        .child(course2md::tr!("下载完整应用"))
                        .on_click(|_, _, cx| {
                            cx.open_url("https://github.com/mizorewww/course2md/releases")
                        }),
                )
                .child(
                    material_button("repair-media-copy-command", ButtonVariant::Text)
                        .icon(symbols::content_copy())
                        .child(course2md::tr!("复制安装命令"))
                        .on_click(move |_, _, cx| {
                            crate::clipboard::write(ClipboardItem::new_string(command.into()), cx)
                        }),
                )
                .into_any_element();
            fields.push(ui::Field::content(
                "repair-media-tools",
                div().children(ui::async_status(
                    "repair-media-tools-status",
                    &ui::AsyncStatus::Warning(
                        course2md::tr!("缺少 {}", missing_tools.join("、")).into(),
                    ),
                    Some(actions),
                    cx,
                )),
            ));
        }
        if !e.engine {
            fields.push(ui::Field::inline(
                "repair-bundled-engine",
                course2md::tr!("转换程序无法运行，重新安装应用后笔记仍会保留"),
                material_button("download-repair-app", ButtonVariant::Outlined)
                    .tone(ButtonTone::Accent)
                    .icon(symbols::download())
                    .child(course2md::tr!("下载安装包"))
                    .on_click(|_, _, cx| {
                        cx.open_url("https://github.com/mizorewww/course2md/releases")
                    }),
            ));
        }
        fields.push(ui::Field::disclosure(
            "toggle-diagnostics-details",
            course2md::tr!("诊断详情"),
            self.settings_ui.diagnostics_details_open,
            cx.listener(|this, _, _, cx| {
                this.settings_ui.diagnostics_details_open =
                    !this.settings_ui.diagnostics_details_open;
                cx.notify();
            }),
            self.diagnostic_details(e, cx),
        ));
        fields
    }

    fn diagnostic_details(
        &self,
        environment: &crate::environment::Environment,
        cx: &mut Context<Self>,
    ) -> Div {
        let tools = self.program_facts(environment);
        // A found tool says where it runs from: shipped with the app or installed.
        let programs = tools.iter().enumerate().map(|(index, (name, found))| {
            let state = if !*found {
                course2md::tr!("未安装")
            } else {
                match environment.origins.get(name) {
                    Some(course2md::tools::Origin::Bundled) => {
                        course2md::tools::Origin::Bundled.label()
                    }
                    Some(course2md::tools::Origin::Override) => {
                        course2md::tools::Origin::Override.label()
                    }
                    _ => course2md::tr!("已安装"),
                }
            };
            let icon = if *found {
                Icon::from(symbols::check()).color(color(ColorRole::SUCCESS))
            } else {
                Icon::from(symbols::warning()).color(color(ColorRole::WARNING))
            };
            ListItem::new(("diagnostic-tool", index), *name)
                .density(ListDensity::Compact)
                .leading(ListLeading::Icon(icon))
                .supporting(state)
        });
        let repair =
            (!environment.ffmpeg || !environment.ffprobe || !environment.ytdlp).then(|| {
                let command = media_install_command();
                let help = if cfg!(target_os = "macos") {
                    course2md::tr!("在终端运行")
                } else if cfg!(target_os = "windows") {
                    course2md::tr!("在 PowerShell 运行")
                } else {
                    course2md::tr!("用系统包管理器安装 ffmpeg，再运行")
                };
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(rem(4.))
                    .items_start()
                    .child(TileScale::Regular.support("install-media-tools-help", help))
                    .child(accessible_text("install-media-tools-command", command))
                    .child(
                        material_button("copy-media-install-command", ButtonVariant::Text)
                            .icon(symbols::content_copy())
                            .child(course2md::tr!("复制安装命令"))
                            .on_click(move |_, _, cx| {
                                crate::clipboard::write(
                                    ClipboardItem::new_string(command.into()),
                                    cx,
                                )
                            }),
                    )
            });
        // The copied text is what the page shows, one fact per line.
        let mut report = vec![course2md::tr!("所需程序").to_owned()];
        report.extend(tools.iter().map(|(name, found)| {
            format!(
                "{name}: {}",
                if *found {
                    course2md::tr!("已安装")
                } else {
                    course2md::tr!("未安装")
                }
            )
        }));
        report.push(course2md::tr!("设备与运行时").to_owned());
        report.extend(
            self.hardware_facts()
                .iter()
                .map(|(_, label, value)| format!("{label}: {value}")),
        );
        let report = report.join("\n");
        v_flex()
            .gap(rem(20.))
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(rem(8.))
                    .child(section_heading(
                        "diagnostic-programs-heading",
                        symbols::code(),
                        course2md::tr!("所需程序"),
                    ))
                    .child(segmented_list(programs.collect::<Vec<_>>()))
                    .children(repair),
            )
            .children(self.model_hardware_details(cx))
            .child(
                h_flex().w_full().justify_end().child(
                    material_button("copy-diagnostics", ButtonVariant::Text)
                        .icon(symbols::content_copy())
                        .child(course2md::tr!("复制诊断信息"))
                        .on_click(move |_, _, cx| {
                            crate::clipboard::write(ClipboardItem::new_string(report.clone()), cx)
                        }),
                ),
            )
    }

    /// Service editor drafts are deliberately excluded: an existing published service
    /// continues to be usable. An unapplied failed ordinary commit must never be silently
    /// replaced by the older effective defaults when submitting a task.
    pub fn ordinary_preferences_submit_issue(&self) -> Option<OrdinaryPreferenceIssue> {
        let group = PreferenceGroup::Generation;
        if self.preferences.is_blocked(PreferenceGroup::Generation) {
            return Some(OrdinaryPreferenceIssue {
                group,
                message: course2md::tr!("生成笔记设置暂时无法读取，原文件与当前输入已保留").into(),
                can_retry: false,
            });
        }
        if self.settings_ui.pending_generation.is_some() {
            return Some(OrdinaryPreferenceIssue {
                group,
                message: self
                    .settings_group_notice(group)
                    .filter(|(_, error)| *error)
                    .map(|(message, _)| message)
                    .unwrap_or_else(|| {
                        course2md::tr!("生成笔记设置的修改尚未保存，当前输入已保留").into()
                    }),
                can_retry: true,
            });
        }
        None
    }
    pub fn retry_ordinary_preferences(
        &mut self,
        group: PreferenceGroup,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.preferences.is_blocked(group) {
            return false;
        }
        match group {
            PreferenceGroup::Generation => {
                if let Some(next) = self.settings_ui.pending_generation.clone() {
                    self.commit_generation(next, cx)
                } else {
                    true
                }
            }
            PreferenceGroup::Application => {
                if let Some(next) = self.settings_ui.pending_application.clone() {
                    self.commit_application(next, cx)
                } else {
                    true
                }
            }
            PreferenceGroup::Services => false,
        }
    }
    /// Only the explicitly named group is reset; the form and its source stay in place.
    pub fn restore_ordinary_preferences(
        &mut self,
        group: PreferenceGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = self
            .ordinary_preferences_submit_issue()
            .map(|issue| issue.message);
        match self.preferences.reset_group(group) {
            Ok(()) => {
                match group {
                    PreferenceGroup::Generation => {
                        self.discard_staged_generation_text();
                        self.settings_ui.pending_generation = None;
                    }
                    PreferenceGroup::Application => self.settings_ui.pending_application = None,
                    PreferenceGroup::Services => {}
                }
                self.settings_ui.initialized = false;
                // Rehydrate on the event path now rather than on the next visit; rendering never does this.
                self.hydrate_settings_inputs(window, cx);
                self.clear_settings_failure(group);
                if group == PreferenceGroup::Application {
                    self.desktop_settings = self.preferences.application().desktop.clone();
                    cx.set_reduce_motion(self.desktop_settings.reduce_motion);
                } else {
                    self.refresh_preference_defaults(cx);
                }
                if group == PreferenceGroup::Generation {
                    self.clear_resolved_generation_errors(previous);
                }
                cx.notify();
                true
            }
            Err(error) => {
                self.set_settings_save_failure(group, &error);
                cx.notify();
                false
            }
        }
    }
    fn clear_resolved_generation_errors(&mut self, previous: Option<String>) {
        if self.ordinary_preferences_submit_issue().is_some() {
            return;
        }
        if let Some(issue) = &self.import.issue
            && (issue.kind == desktop_tasks::import::WorkbenchIssueKind::Plan
                || previous.as_deref() == Some(issue.message.as_str()))
        {
            self.import.issue = None;
        }
    }
    pub fn relocate_settings_paths(
        &mut self,
        old: &std::path::Path,
        new: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.flush_generation_text(cx);
        let previous = self
            .ordinary_preferences_submit_issue()
            .map(|issue| issue.message);
        let result = self.preferences.relocate_generation_paths(old, new);
        if let Err(error) = &result {
            self.set_settings_failure(
                PreferenceGroup::Generation,
                course2md::tr!(
                    "模型位置尚未更新，修改已保留，可重试保存：{}",
                    format!("{error:#}")
                ),
            );
        } else {
            self.refresh_preference_defaults(cx);
            self.clear_resolved_generation_errors(previous);
        }
        cx.notify();
        result
    }
    /// Ordinary preferences save immediately. Service form edits become active
    /// only through Save and do not create a separate quit-time save workflow.
    pub fn flush_settings_for_exit(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_font_scale(cx);
        if let Some(cancel) = self
            .settings_ui
            .editor
            .as_ref()
            .and_then(|editor| editor.test_running.as_ref())
        {
            cancel.store(true, Ordering::Release);
        }
        self.flush_generation_text(cx);
        if let Some(next) = self.settings_ui.pending_generation.clone() {
            self.commit_generation(next, cx);
        }
        if let Some(next) = self.settings_ui.pending_application.clone() {
            self.commit_application(next, cx);
        }
        if self.settings_ui.pending_generation.is_some()
            || self.settings_ui.pending_application.is_some()
        {
            self.settings_tab = if self.settings_ui.pending_generation.is_some() {
                SettingsTab::Generation
            } else {
                SettingsTab::Appearance
            };
            self.navigate(Page::Settings, cx);
            return false;
        }
        true
    }
}

/// The staged edit after a save attempt: cleared once the store accepted it,
/// kept for retry and exit when the save failed.
fn pending_after_save<T, E>(result: &std::result::Result<(), E>, next: T) -> Option<T> {
    result.is_err().then_some(next)
}

fn search_placeholder() -> &'static str {
    course2md::tr!("搜索设置")
}

pub(crate) fn parse_subtitle_languages(raw: &str) -> Vec<String> {
    raw.split([',', '，', '\n'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn valid_subtitle_languages(raw: &str) -> bool {
    parse_subtitle_languages(raw)
        .iter()
        .all(|v| v.len() <= 35 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// The command that installs the media programs on this system.
fn media_install_command() -> &'static str {
    if cfg!(target_os = "macos") {
        "brew install ffmpeg yt-dlp"
    } else if cfg!(target_os = "windows") {
        "winget install Gyan.FFmpeg; winget install yt-dlp.yt-dlp"
    } else {
        "pipx install yt-dlp"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_leave_the_rail_when_text_leaves_the_content_no_room() {
        use super::SettingsLayout;
        // 720 points wide less the narrow gutters, at 100% and at 150% text.
        // A rail wide enough for English names still leaves the content its room.
        assert_eq!(
            SettingsLayout::for_width(720. - 32., super::SETTINGS_RAIL_MAX),
            SettingsLayout::Rail
        );
        assert_eq!(
            SettingsLayout::for_width((720. - 32.) / 1.5, super::SETTINGS_RAIL_MIN),
            SettingsLayout::Single
        );
    }
}
