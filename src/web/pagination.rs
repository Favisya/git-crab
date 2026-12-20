//! GitLab FOSS CE 19.6.2 app/views/kaminari/gitlab/{_paginator,_page,_gap,
//! _prev_page,_next_page,_page_cursor_nav,_disabled_page_cursor_nav}.
use super::{escape, stock_settings::SPRITE};
use std::fmt::Write as _;

/// Pass the unescaped URL for each page, including its current search and sort.
pub(crate) fn render(current: u32, total_pages: u32, url: impl Fn(u32) -> String) -> String {
    if total_pages < 2 {
        return String::new();
    }
    let current = current.clamp(1, total_pages);
    let previous = current.checked_sub(1).filter(|page| *page > 0);
    let next = current.checked_add(1).filter(|page| *page <= total_pages);
    let mut html =
        String::from(r#"<div class="gl-pagination gl-mt-3"><ul class="gl-justify-center">"#);
    let cursor = |rel, label, icon, page: Option<u32>| {
        let arrow = format!(
            r#"<svg class="s16" data-testid="chevron-lg-{icon}-icon"><use href="{SPRITE}#chevron-lg-{icon}"></use></svg>"#
        );
        if let Some(page) = page {
            let href = escape(&url(page));
            format!(
                r#"<li><a href="{href}" rel="{rel}" class="gl-pagination-item" data-testid="kaminari-pagination-{rel}" aria-label="Go to {label} page">{arrow}</a></li>"#
            )
        } else {
            format!(
                r#"<li class="disabled" aria-disabled="true" aria-hidden="true"><span class="gl-pagination-item" data-testid="kaminari-pagination-{rel}">{arrow}</span></li>"#
            )
        }
    };
    html.push_str(&cursor("prev", "previous", "left", previous));
    // Kaminari's default window is four pages on either side. Only iterate
    // visible pages, even if a large collection has millions of results.
    let first = current.saturating_sub(4).max(2);
    let last = current.saturating_add(4).min(total_pages - 1);
    let mut prior = 0;
    for page in std::iter::once(1).chain(first..=last).chain([total_pages]) {
        if page > prior + 1 {
            html.push_str(r##"<li class="disabled gl-hidden @md/panel:gl-block"><a href="#" class="gl-pagination-item">…</a></li>"##);
        }
        prior = page;
        let mut classes = String::from("js-pagination-page");
        let (active, attributes) = if page == current {
            classes.push_str(" active");
            (" active", r#" aria-current="page""#)
        } else if Some(page) == previous {
            classes.push_str(" sibling");
            ("", r#" rel="prev""#)
        } else if Some(page) == next {
            classes.push_str(" sibling");
            ("", r#" rel="next""#)
        } else {
            ("", "")
        };
        if page == 1 {
            classes.push_str(" js-first-button");
        } else if page == total_pages {
            classes.push_str(" js-last-button");
        }
        if page != current {
            classes.push_str(" !gl-hidden @md/panel:!gl-block");
        }
        let href = escape(&url(page));
        write!(html, r#"<li class="{classes}"><a href="{href}"{attributes} class="gl-pagination-item{active}" data-testid="kaminari-pagination-item">{page}</a></li>"#).unwrap();
    }
    html.push_str(&cursor("next", "next", "right", next));
    html.push_str("</ul></div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaminari_limits_the_window_and_preserves_filters() {
        let url = |n| format!("/-/profile/notifications?page={n}&search=test");
        assert!(render(1, 1, url).is_empty());
        let first = render(1, 2, url);
        assert!(first.contains(r#"aria-current="page""#));
        assert!(first.contains(r#"?page=2&amp;search=test" rel="next""#));
        assert_eq!(first.matches("kaminari-pagination-item").count(), 2);
        let middle = render(9, u32::MAX, url);
        assert_eq!(middle.matches("kaminari-pagination-item").count(), 11);
        assert_eq!(middle.matches('…').count(), 2);
        let last = render(u32::MAX, u32::MAX, url);
        assert!(!last.contains(r#"rel="next""#));
        assert!(last.contains("js-last-button"));
    }
}
