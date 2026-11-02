use super::VelqitApp;
use super::widgets::{confirm_button, empty_state, list_keys, list_row, preview, primary_button, snippet_meta};
use crate::model::{self, Snippet, Source};
use eframe::egui::{self, RichText};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SnippetSort {
    Name,
    Updated,
    MostUsed,
    RecentlyUsed,
}

impl SnippetSort {
    const ALL: [SnippetSort; 4] = [SnippetSort::Name, SnippetSort::Updated, SnippetSort::MostUsed, SnippetSort::RecentlyUsed];

    fn label(self) -> &'static str {
        match self {
            SnippetSort::Name => "名前順",
            SnippetSort::Updated => "更新順",
            SnippetSort::MostUsed => "よく使う順",
            SnippetSort::RecentlyUsed => "最近使った順",
        }
    }

    /// The value the list is sorted by, shown at the right of each row.
    fn row_detail(self, s: &Snippet) -> String {
        match self {
            SnippetSort::Name => String::new(),
            SnippetSort::Updated => model::ago(s.updated),
            SnippetSort::MostUsed => format!("{} 回", s.uses),
            SnippetSort::RecentlyUsed if s.uses == 0 => "未使用".into(),
            SnippetSort::RecentlyUsed => model::ago(s.last_used),
        }
    }
}

impl VelqitApp {
    /// Snippet list on the left; the selected snippet, editable, on the right.
    pub(super) fn snippets_tab(&mut self, ui: &mut egui::Ui) {
        if self.data.snippets.is_empty() {
            let key = self.hotkey_for(super::Tab::Snippets).unwrap_or("ホットキー");
            let body = format!("よく使う定型文を登録しておくと、{key} で開いて選び、Enter で貼り付けられます。\nクリップボード履歴の「スニペットにする」からも作れます。");
            empty_state(ui, "スニペットはまだありません", &body);
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if primary_button(ui, "＋ 新規スニペット").clicked() {
                    self.add_snippet();
                }
            });
            return;
        }
        let ctx = ui.ctx().clone();
        let mut chosen = None;
        let width = ui.available_width();
        egui::Panel::left("snippet_list").resizable(true).default_size((width * 0.35).max(220.0)).show(ui, |ui| {
            let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("名前・本文で検索…").desired_width(f32::INFINITY));
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            ui.horizontal(|ui| {
                if ui.button("＋ 新規").clicked() {
                    self.add_snippet();
                }
                let sort = &mut self.snippet_sort;
                egui::ComboBox::from_id_salt("snippet_sort").selected_text(sort.label()).show_ui(ui, |ui| {
                    for o in SnippetSort::ALL {
                        ui.selectable_value(sort, o, o.label());
                    }
                });
            });
            ui.separator();

            let items = self.snippet_items();
            // The keyboard cursor and the opened snippet are the same thing.
            match self.snippet_sel.and_then(|s| items.iter().position(|&i| i == s)) {
                Some(row) => self.selected = row,
                None => {
                    self.selected = self.selected.min(items.len().saturating_sub(1));
                    self.snippet_sel = items.get(self.selected).copied();
                }
            }
            if search.has_focus() || !ctx.egui_wants_keyboard_input() {
                let enter = list_keys(ui, &mut self.selected, items.len());
                self.snippet_sel = items.get(self.selected).copied().or(self.snippet_sel);
                if enter {
                    chosen = self.snippet_sel;
                }
            }

            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if items.is_empty() {
                    ui.weak("一致するスニペットはありません。");
                }
                for (row, &i) in items.iter().enumerate() {
                    let s = &self.data.snippets[i];
                    let r = list_row(ui, self.snippet_sel == Some(i), s.name.as_str(), &self.snippet_sort.row_detail(s));
                    if row == self.selected {
                        r.scroll_to_me(None);
                    }
                    let r = r.on_hover_text(format!("{}\n\n{}", preview(&s.body, 2000), snippet_meta(s)));
                    if r.double_clicked() {
                        chosen = Some(i);
                    } else if r.clicked() {
                        self.snippet_sel = Some(i);
                        self.confirm_delete = false;
                    }
                }
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| self.snippet_detail(ui, &mut chosen));
        if let Some(i) = chosen.filter(|&i| i < self.data.snippets.len()) {
            self.choose_snippet(&ctx, i);
        }
    }

    fn snippet_items(&self) -> Vec<usize> {
        let q = self.search.trim().to_lowercase();
        let sn = &self.data.snippets;
        let mut items: Vec<usize> =
            (0..sn.len()).filter(|&i| q.is_empty() || sn[i].name.to_lowercase().contains(&q) || sn[i].body.to_lowercase().contains(&q)).collect();
        match self.snippet_sort {
            SnippetSort::Name => items.sort_by_key(|&i| sn[i].name.to_lowercase()),
            SnippetSort::Updated => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].updated)),
            SnippetSort::MostUsed => items.sort_by_key(|&i| (std::cmp::Reverse(sn[i].uses), std::cmp::Reverse(sn[i].last_used))),
            SnippetSort::RecentlyUsed => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].last_used)),
        }
        items
    }

    fn add_snippet(&mut self) {
        self.data.snippets.push(Snippet::new("新しいスニペット".into(), String::new(), Source::default()));
        self.snippet_sel = Some(self.data.snippets.len() - 1);
        self.search.clear();
        self.dirty = true;
    }

    fn snippet_detail(&mut self, ui: &mut egui::Ui, chosen: &mut Option<usize>) {
        let Some(i) = self.snippet_sel.filter(|&i| i < self.data.snippets.len()) else {
            empty_state(ui, "スニペットが選ばれていません", "左の一覧から選ぶと、ここで中身を編集できます。");
            return;
        };
        let choose = self.choose_label();
        let mut delete = false;
        let mut changed = false;
        let s = &mut self.data.snippets[i];

        ui.horizontal(|ui| {
            ui.weak("名前");
            let name = egui::TextEdit::singleline(&mut s.name).font(egui::TextStyle::Heading).desired_width(f32::INFINITY);
            changed |= ui.add(name).changed();
        });
        ui.horizontal(|ui| {
            if primary_button(ui, choose).clicked() {
                *chosen = Some(i);
            }
            ui.separator();
            delete = confirm_button(ui, &mut self.confirm_delete, "削除", "本当に削除する");
        });
        ui.weak(snippet_meta(s).replace('\n', " ・ "));
        ui.separator();
        ui.label(RichText::new("本文").weak());
        egui::ScrollArea::vertical().show(ui, |ui| {
            let edit = egui::TextEdit::multiline(&mut s.body)
                .hint_text("貼り付ける内容")
                .desired_width(f32::INFINITY)
                .desired_rows(16)
                .code_editor();
            changed |= ui.add(edit).changed();
        });
        if changed {
            s.updated = model::now();
            self.dirty = true;
        }
        if delete {
            self.data.snippets.remove(i);
            self.snippet_sel = None;
            self.dirty = true;
        }
    }
}
