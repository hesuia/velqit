use super::widgets::{app_label, confirm_button, danger_button, empty_state, entry_meta, list_heading, list_keys, list_row, preview, primary_button};
use super::{ClipEdit, Tab, VelqitApp};
use crate::model::{self, ClipFilter, ClipKind, Period, Snippet};
use eframe::egui::{self, Key, RichText};

enum DetailAction {
    Choose,
    TogglePin,
    Delete,
    Edit,
    SaveEdit,
    CancelEdit,
    Revert,
    ToSnippet,
    ToNote,
    FilterApp,
}

impl VelqitApp {
    /// History list on the left; the selected entry's content and actions on the right.
    pub(super) fn clipboard_tab(&mut self, ui: &mut egui::Ui) {
        if !self.show_detail {
            self.clip_list(ui);
            return;
        }
        let mut current = None;
        let width = ui.available_width();
        egui::Panel::left("clip_list").resizable(true).default_size(width * 0.55).min_size(220.0).show(ui, |ui| {
            current = self.clip_list(ui);
        });
        egui::CentralPanel::default_margins().show(ui, |ui| self.clip_detail(ui, current));
    }

    /// Search, filters and the history list. Returns the selected history index.
    fn clip_list(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("本文・ウィンドウ名で検索…")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        let before = self.clip_filter.clone();
        self.clip_filter.query.clone_from(&self.search);
        self.filter_bar(ui);
        if self.clip_filter != before {
            self.selected = 0;
        }

        let now = model::now();
        let history = &self.data.history;
        let mut items: Vec<usize> = (0..history.len()).filter(|&i| self.clip_filter.matches(&history[i], now)).collect();
        items.sort_by_key(|&i| !history[i].pinned);
        self.selected = self.selected.min(items.len().saturating_sub(1));

        if self.clip_edit.is_none() && (search.has_focus() || !ctx.egui_wants_keyboard_input()) {
            let enter = list_keys(ui, &mut self.selected, items.len());
            if enter && let Some(&i) = items.get(self.selected) {
                let entry = self.data.history[i].clone();
                self.choose_entry(&ctx, entry);
                return None;
            }
        }
        ui.separator();

        let choose = self.choose_label();
        let mut chosen = None;
        let mut remove = None;
        let mut toggle_pin = None;
        egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 28.0).show(ui, |ui| {
            if items.is_empty() {
                if self.data.history.is_empty() {
                    empty_state(ui, "履歴はまだありません", "何かをコピーするとここに並びます。");
                } else {
                    empty_state(ui, "条件に合う履歴はありません", "検索語や絞り込みを変えてみてください。");
                }
            }
            let history = &self.data.history;
            let any_pinned = items.first().is_some_and(|&i| history[i].pinned);
            for (row, &i) in items.iter().enumerate() {
                let e = &history[i];
                if any_pinned && row == 0 {
                    list_heading(ui, "ピン留め");
                } else if any_pinned && !e.pinned && history[items[row - 1]].pinned {
                    list_heading(ui, "履歴");
                }
                ui.horizontal(|ui| {
                    let (star, tip) = if e.pinned { ("★", "ピン留めを外す") } else { ("☆", "ピン留めする（上に固定され、件数上限でも消えない）") };
                    let color = if e.pinned { ui.visuals().warn_fg_color } else { ui.visuals().weak_text_color() };
                    if ui.add(egui::Button::new(RichText::new(star).color(color)).frame(false)).on_hover_text(tip).clicked() {
                        toggle_pin = Some(i);
                    }
                    let label = match e.kind {
                        ClipKind::Files => format!("[ファイル] {}", preview(&e.text, 300)),
                        _ => preview(&e.text, 300),
                    };
                    let mut meta = model::ago(e.time);
                    if !e.source.app.is_empty() {
                        meta.push_str(&format!(" · {}", app_label(&e.source.app)));
                    }
                    if e.edited.is_some() {
                        meta.push_str(" · 編集済み");
                    }
                    let r = list_row(ui, row == self.selected, label, &meta);
                    if row == self.selected {
                        r.scroll_to_me(None);
                    }
                    let r = r.on_hover_text(format!("{}\n\n{}", preview(&e.text, 2000), entry_meta(e)));
                    r.context_menu(|ui| {
                        if ui.button(choose).clicked() {
                            chosen = Some(e.clone());
                        }
                        if ui.button(if e.pinned { "ピン留めを外す" } else { "ピン留めする" }).clicked() {
                            toggle_pin = Some(i);
                        }
                        if danger_button(ui, "削除").clicked() {
                            remove = Some(i);
                        }
                    });
                    if r.double_clicked() || (r.clicked() && !self.show_detail) {
                        chosen = Some(e.clone());
                    } else if r.clicked() {
                        self.selected = row;
                    }
                });
            }
        });
        if let Some(i) = toggle_pin {
            let e = &mut self.data.history[i];
            e.pinned = !e.pinned;
            self.dirty = true;
        }
        if let Some(i) = remove {
            self.data.history.remove(i);
            self.dirty = true;
        }
        if let Some(entry) = chosen {
            self.choose_entry(&ctx, entry);
        }

        ui.horizontal(|ui| {
            ui.weak(format!("{} / {} 件", items.len(), self.data.history.len()));
            if ui.checkbox(&mut self.show_detail, "詳細パネル").on_hover_text("オフにすると一覧だけになり、クリック1回で選べます").changed() {
                self.clip_edit = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if confirm_button(ui, &mut self.confirm_delete, "ピン以外を削除", "本当に削除する") {
                    self.data.history.retain(|e| e.pinned);
                    self.dirty = true;
                }
            });
        });
        if remove.is_some() || toggle_pin.is_some() {
            return None;
        }
        items.get(self.selected).copied()
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui) {
        let apps = self.data.history_apps();
        let f = &mut self.clip_filter;
        ui.horizontal_wrapped(|ui| {
            ui.weak("絞り込み");
            let kind_label = |k: Option<ClipKind>| match k {
                None => "すべての種類",
                Some(ClipKind::Text) => "テキスト",
                Some(ClipKind::Files) => "ファイル",
            };
            egui::ComboBox::from_id_salt("filter_kind").selected_text(kind_label(f.kind)).show_ui(ui, |ui| {
                for k in [None, Some(ClipKind::Text), Some(ClipKind::Files)] {
                    ui.selectable_value(&mut f.kind, k, kind_label(k));
                }
            });
            let app_text = match &f.app {
                None => "すべてのコピー元".to_string(),
                Some(a) => app_label(a),
            };
            egui::ComboBox::from_id_salt("filter_app").selected_text(app_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.app, None, "すべてのコピー元");
                for (a, n) in &apps {
                    ui.selectable_value(&mut f.app, Some(a.clone()), format!("{}（{n}）", app_label(a)));
                }
            });
            egui::ComboBox::from_id_salt("filter_period").selected_text(f.period.label()).show_ui(ui, |ui| {
                for p in Period::ALL {
                    ui.selectable_value(&mut f.period, p, p.label());
                }
            });
            ui.checkbox(&mut f.pinned_only, "ピンのみ");
            ui.checkbox(&mut f.edited_only, "編集済みのみ");
            if f.is_active() && ui.small_button("× 解除").clicked() {
                *f = ClipFilter { query: f.query.clone(), ..Default::default() };
            }
        });
    }

    /// Content, metadata and actions for the selected history entry.
    fn clip_detail(&mut self, ui: &mut egui::Ui, current: Option<usize>) {
        let ctx = ui.ctx().clone();
        // An edit belongs to the entry it started on; drop it if the selection moved away.
        let key = current.map(|i| (self.data.history[i].kind, self.data.history[i].text.clone()));
        if self.clip_edit.as_ref().is_some_and(|ed| Some((ed.kind, ed.before.clone())) != key) {
            self.clip_edit = None;
        }
        let Some(i) = current else {
            empty_state(ui, "項目が選ばれていません", "左の一覧から選ぶと、内容と操作がここに出ます。");
            return;
        };
        let choose = self.choose_label();
        let e = &self.data.history[i];
        let is_text = e.kind == ClipKind::Text;
        let mut action = None;

        let title = match e.kind {
            ClipKind::Text => format!("テキスト（{} 文字）", e.text.chars().count()),
            ClipKind::Files => format!("ファイル（{} 件）", e.text.lines().count()),
        };
        ui.label(RichText::new(title).strong().size(15.0));
        ui.horizontal_wrapped(|ui| {
            if self.clip_edit.is_some() {
                ui.colored_label(ui.visuals().warn_fg_color, "編集中");
                if primary_button(ui, "保存").clicked() {
                    action = Some(DetailAction::SaveEdit);
                }
                if ui.button("キャンセル").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    action = Some(DetailAction::CancelEdit);
                }
                return;
            }
            if primary_button(ui, choose).clicked() {
                action = Some(DetailAction::Choose);
            }
            if ui.selectable_label(e.pinned, if e.pinned { "★ ピン留め中" } else { "☆ ピン留め" }).clicked() {
                action = Some(DetailAction::TogglePin);
            }
            if is_text && ui.button("編集").clicked() {
                action = Some(DetailAction::Edit);
            }
            if is_text && ui.button("スニペットにする").on_hover_text("名前を付けて保存し、いつでも呼び出せるようにする").clicked() {
                action = Some(DetailAction::ToSnippet);
            }
            if is_text && ui.button("メモにする").clicked() {
                action = Some(DetailAction::ToNote);
            }
            ui.separator();
            if danger_button(ui, "削除").clicked() {
                action = Some(DetailAction::Delete);
            }
        });
        ui.separator();

        egui::Grid::new("clip_meta").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
            ui.weak("コピー元");
            ui.horizontal_wrapped(|ui| {
                ui.label(if e.source.app.is_empty() { "不明".into() } else { e.source.app.clone() });
                if self.clip_filter.app.as_ref() != Some(&e.source.app) && ui.small_button("この元だけ表示").clicked() {
                    action = Some(DetailAction::FilterApp);
                }
            });
            ui.end_row();
            let mut row = |k: &str, v: String| {
                ui.weak(k);
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            if !e.source.title.is_empty() {
                row("ウィンドウ", e.source.title.clone());
            }
            row("最終コピー", format!("{}（{}）", model::datetime(e.time), model::ago(e.time)));
            row("初回コピー", format!("{}（計 {} 回）", model::datetime(e.created), e.count));
            if let Some(t) = e.edited {
                row("編集", model::datetime(t));
            }
        });
        ui.separator();

        if let Some(ed) = &mut self.clip_edit {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_sized(ui.available_size(), egui::TextEdit::multiline(&mut ed.buf).desired_width(f32::INFINITY));
            });
        } else {
            egui::ScrollArea::vertical().id_salt("clip_text").auto_shrink(false).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(preview(&e.text, 5000)).monospace()).wrap());
                if let Some(o) = &e.original {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.weak("編集前のテキスト");
                        if ui.small_button("これに戻す").clicked() {
                            action = Some(DetailAction::Revert);
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(preview(o, 5000)).monospace().weak()).wrap());
                }
            });
        }

        let e = &mut self.data.history[i];
        match action {
            None => {}
            Some(DetailAction::Choose) => {
                let entry = e.clone();
                self.choose_entry(&ctx, entry);
            }
            Some(DetailAction::TogglePin) => {
                e.pinned = !e.pinned;
                self.dirty = true;
            }
            Some(DetailAction::Delete) => {
                self.data.history.remove(i);
                self.dirty = true;
            }
            Some(DetailAction::Edit) => {
                self.clip_edit = Some(ClipEdit { kind: e.kind, before: e.text.clone(), buf: e.text.clone() });
            }
            Some(DetailAction::SaveEdit) => {
                if let Some(ed) = self.clip_edit.take() {
                    e.edit(ed.buf);
                    self.dirty = true;
                }
            }
            Some(DetailAction::CancelEdit) => self.clip_edit = None,
            Some(DetailAction::Revert) => {
                e.revert();
                self.dirty = true;
            }
            Some(DetailAction::ToSnippet) => {
                let name = preview(e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("新しいスニペット"), 30);
                let s = Snippet::new(name, e.text.clone(), e.source.clone());
                self.data.snippets.push(s);
                self.go(Tab::Snippets);
                self.snippet_sel = Some(self.data.snippets.len() - 1);
                self.dirty = true;
            }
            Some(DetailAction::ToNote) => {
                let (body, source) = (e.text.clone(), e.source.clone());
                self.new_note();
                if let Some(n) = self.data.notes.last_mut() {
                    n.body = body;
                    n.source = source;
                }
                self.go(Tab::Notes);
            }
            Some(DetailAction::FilterApp) => self.clip_filter.app = Some(e.source.app.clone()),
        }
    }
}
