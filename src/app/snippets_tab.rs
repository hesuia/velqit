use super::text::{model_of, snippet_meta, step, strings};
use super::{State, with_state};
use crate::model::{Snippet, Source};
use crate::time;
use crate::{ListItem, MainWindow, Snip};
use slint::ComponentHandle;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum SnippetSort {
    #[default]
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
            SnippetSort::Updated => time::ago(s.updated),
            SnippetSort::MostUsed => format!("{} 回", s.uses),
            SnippetSort::RecentlyUsed if s.uses == 0 => "未使用".into(),
            SnippetSort::RecentlyUsed => time::ago(s.last_used),
        }
    }
}

/// State of the snippets tab.
#[derive(Default)]
pub struct SnipView {
    pub sort: SnippetSort,
    /// Indexes into `Data::snippets` of the rows shown, in order.
    pub items: Vec<usize>,
    /// The opened snippet (also the keyboard cursor).
    pub sel: Option<usize>,
}

pub fn setup(w: &MainWindow) {
    let c = w.global::<Snip>();
    c.set_sort_options(strings(SnippetSort::ALL.iter().map(|s| s.label().to_string()).collect::<Vec<_>>()));
    c.on_nav(|d| {
        with_state(|s| {
            let Some(row) = s.snip.sel.and_then(|sel| s.snip.items.iter().position(|&i| i == sel)) else { return };
            let row = step(row, d, s.snip.items.len());
            s.snip_select(s.snip.items.get(row).copied());
        });
    });
    c.on_enter(|| {
        with_state(|s| {
            if let Some(i) = s.snip_shown_sel() {
                s.choose_snippet(i, s.data.settings.snippet_paste);
            }
        });
    });
    c.on_row_clicked(|row| {
        with_state(|s| {
            let sel = s.snip.items.get(row as usize).copied();
            s.snip_select(sel);
        });
    });
    c.on_row_double_clicked(|row| {
        with_state(|s| {
            if let Some(&i) = s.snip.items.get(row as usize) {
                s.choose_snippet(i, s.data.settings.snippet_paste);
            }
        });
    });
    c.on_search_edited(|| {
        with_state(|s| s.snip_refresh(false));
    });
    c.on_sort_changed(|i| {
        with_state(|s| {
            s.snip.sort = SnippetSort::ALL.get(i as usize).copied().unwrap_or(SnippetSort::Name);
            s.snip_refresh(false);
        });
    });
    c.on_add(|| {
        with_state(|s| {
            s.data.snippets.push(Snippet::new("新しいスニペット".into(), String::new(), Source::default()));
            s.snip.sel = Some(s.data.snippets.len() - 1);
            s.win().global::<Snip>().set_search("".into());
            s.dirty = true;
            s.snip_refresh(true);
            let c = s.win().global::<Snip>();
            c.set_name_focus_token(c.get_name_focus_token() + 1);
        });
    });
    c.on_choose(|paste| {
        with_state(|s| {
            if let Some(i) = s.snip_shown_sel() {
                s.choose_snippet(i, paste);
            }
        });
    });
    c.on_delete_snippet(|| {
        with_state(|s| {
            if let Some(i) = s.snip.sel.filter(|&i| i < s.data.snippets.len()) {
                s.data.snippets.remove(i);
                s.snip.sel = None;
                s.dirty = true;
                s.snip_refresh(true);
            }
        });
    });
    c.on_duplicate(|| {
        with_state(|s| {
            let Some(i) = s.snip.sel.filter(|&i| i < s.data.snippets.len()) else { return };
            let src = &s.data.snippets[i];
            let copy = Snippet::new(format!("{} のコピー", src.name), src.body.clone(), src.source.clone());
            s.data.snippets.push(copy);
            s.snip.sel = Some(s.data.snippets.len() - 1);
            s.win().global::<Snip>().set_search("".into());
            s.dirty = true;
            s.snip_refresh(true);
            let c = s.win().global::<Snip>();
            c.set_name_focus_token(c.get_name_focus_token() + 1);
        });
    });
    c.on_rename(|| {
        with_state(|s| {
            let c = s.win().global::<Snip>();
            c.set_name_focus_token(c.get_name_focus_token() + 1);
        });
    });
    c.on_name_edited(|| {
        with_state(|s| s.snip_edited());
    });
    c.on_body_edited(|| {
        with_state(|s| s.snip_edited());
    });
}

impl State {
    /// The selected snippet, if the search has not hidden it (Enter must not paste what is not shown).
    fn snip_shown_sel(&self) -> Option<usize> {
        self.snip.sel.filter(|i| self.snip.items.contains(i))
    }

    fn snip_select(&mut self, sel: Option<usize>) {
        self.snip.sel = sel;
        self.confirm_key += 1;
        self.snip_refresh(true);
    }

    fn snip_edited(&mut self) {
        let Some(i) = self.snip.sel.filter(|&i| i < self.data.snippets.len()) else { return };
        let c = self.win().global::<Snip>();
        let (name, body) = (c.get_name().to_string(), c.get_body().to_string());
        self.dirty |= self.data.snippets[i].set_text(name, body);
        self.snip_refresh(false);
    }

    /// Rebuilds the list; with `load` also copies the selected snippet into the editor fields
    /// (not while typing, or the cursor would jump).
    pub fn snip_refresh(&mut self, load: bool) {
        let q = self.win().global::<Snip>().get_search().trim().to_lowercase();
        let sn = &self.data.snippets;
        let mut items: Vec<usize> =
            (0..sn.len()).filter(|&i| q.is_empty() || sn[i].name.to_lowercase().contains(&q) || sn[i].body.to_lowercase().contains(&q)).collect();
        match self.snip.sort {
            SnippetSort::Name => items.sort_by_key(|&i| sn[i].name.to_lowercase()),
            SnippetSort::Updated => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].updated)),
            SnippetSort::MostUsed => items.sort_by_key(|&i| (std::cmp::Reverse(sn[i].uses), std::cmp::Reverse(sn[i].last_used))),
            SnippetSort::RecentlyUsed => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].last_used)),
        }
        // The opened snippet and the keyboard cursor are the same thing; default to the first row.
        if self.snip.sel.is_none_or(|i| i >= sn.len() || (!items.contains(&i) && !items.is_empty() && load)) {
            self.snip.sel = items.first().copied();
        }
        let rows: Vec<ListItem> = items
            .iter()
            .map(|&i| ListItem { text: sn[i].name.as_str().into(), meta: self.snip.sort.row_detail(&sn[i]).into(), star: -1, pinned: false, header: false })
            .collect();
        let sel_row = self.snip.sel.and_then(|s| items.iter().position(|&i| i == s)).map_or(-1, |r| r as i32);
        let key = self.hotkey_for(super::Tab::Snippets).unwrap_or("ホットキー").to_string();
        let sort_index = SnippetSort::ALL.iter().position(|&s| s == self.snip.sort).unwrap_or(0) as i32;
        let paste = self.data.settings.snippet_paste;
        let c = self.win().global::<Snip>();
        c.set_rows(model_of(rows));
        c.set_selected(sel_row);
        c.set_sort_index(sort_index);
        c.set_paste_default(paste);
        c.set_has_snippets(!sn.is_empty());
        c.set_empty_body(
            format!("よく使う定型文を登録しておくと、{key} で開いて選び、Enter で貼り付けられます。\nクリップボード履歴の「スニペットにする」からも作れます。")
                .into(),
        );
        c.set_select_key(self.confirm_key);
        match self.snip.sel.filter(|&i| i < sn.len()) {
            Some(i) => {
                c.set_has_detail(true);
                c.set_meta(snippet_meta(&sn[i]).into());
                if load {
                    c.set_name(sn[i].name.as_str().into());
                    c.set_body(sn[i].body.as_str().into());
                }
            }
            None => c.set_has_detail(false),
        }
        self.snip.items = items;
    }
}
