use crate::{commit, wire};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

const CURSOR_SCAN_LIMIT: usize = 10_101;

pub enum Selection {
    Offset(usize),
    After { id: String, count: usize },
}

pub async fn read_after(
    mut ids: impl AsyncBufRead + Unpin,
    cursor: &str,
    count: usize,
) -> Result<Vec<String>> {
    let mut found = false;
    let mut page = Vec::with_capacity(count);
    let mut line = String::new();
    for _ in 0..CURSOR_SCAN_LIMIT {
        line.clear();
        if ids.read_line(&mut line).await? == 0 {
            return Ok(page);
        }
        let oid = line.trim_end();
        ensure!(
            commit::object_id(oid.as_bytes()),
            "invalid history object ID"
        );
        if found {
            page.push(oid.to_owned());
            if page.len() == count {
                return Ok(page);
            }
        } else {
            found = oid == cursor;
        }
    }
    anyhow::bail!("history cursor exceeds the native scan limit")
}

struct Filters<'a> {
    revision: &'a [u8],
    paths: &'a [Vec<u8>],
    author: &'a [u8],
    message_patterns: &'a [Vec<u8>],
    after: Option<wire::Timestamp>,
    before: Option<wire::Timestamp>,
    order: i32,
    global_options: Option<wire::GlobalOptions>,
    follow: bool,
    first_parent: bool,
    skip_merges: bool,
    ignore_case: bool,
}

impl Filters<'_> {
    fn arguments(self, scan_limit: usize, git_skip: usize) -> Option<Vec<String>> {
        if !matches!(self.order, 0..=2)
            || self.paths.len() > 16
            || self.message_patterns.len() > 16
            || (self.follow && self.paths.len() != 1)
        {
            return None;
        }
        let revision = commit::supported_revision(self.revision)?;
        let mut args = Vec::new();
        if self
            .global_options
            .is_some_and(|opts| opts.literal_pathspecs)
        {
            args.push("--literal-pathspecs".into());
        }
        args.extend(["log".into(), "--format=%H".into(), "--no-notes".into()]);
        args.push(format!("--max-count={scan_limit}"));
        if self.follow {
            args.push("--follow".into());
        }
        if git_skip != 0 {
            args.push(format!("--skip={git_skip}"));
        }
        if !self.author.is_empty() {
            let author = std::str::from_utf8(self.author).ok()?;
            if author.len() > 1024
                || author.contains('\0')
                || (self.ignore_case && !author.is_ascii())
            {
                return None;
            }
            args.push(format!("--author={author}"));
        }
        for pattern in self.message_patterns {
            let pattern = std::str::from_utf8(pattern).ok()?;
            if pattern.len() > 1024
                || pattern.contains('\0')
                || (self.ignore_case && !pattern.is_ascii())
            {
                return None;
            }
            args.push(format!("--grep={pattern}"));
        }
        for (flag, timestamp) in [("--after", self.after), ("--before", self.before)] {
            if let Some(timestamp) = timestamp {
                if timestamp.nanos != 0 || timestamp.seconds < 0 {
                    return None;
                }
                args.push(format!("{flag}=@{}", timestamp.seconds));
            }
        }
        if self.first_parent {
            args.push("--first-parent".into());
        }
        if self.skip_merges {
            args.push("--no-merges".into());
        }
        if self.ignore_case {
            args.push("--regexp-ignore-case".into());
        }
        match self.order {
            1 => args.push("--topo-order".into()),
            2 => args.push("--date-order".into()),
            _ => {}
        }
        args.extend(["--end-of-options".into(), revision.into(), "--".into()]);
        for path in self.paths {
            let path = std::str::from_utf8(path).ok()?;
            if path.is_empty() || path.contains('\0') || path.len() > 4096 {
                return None;
            }
            args.push(path.into());
        }
        Some(args)
    }
}

pub fn find_arguments(input: wire::FindCommitsRequest) -> Option<(Vec<String>, Selection)> {
    if input.all
        || input.trailers
        || input.include_shortstat
        || !input.include_referenced_by.is_empty()
        || !input.message_regex.is_empty()
        || !(1..=100).contains(&input.limit)
        || !(0..=10_000).contains(&input.offset)
        || !matches!(input.order, 0 | 1)
    {
        return None;
    }
    let filters = Filters {
        revision: &input.revision,
        paths: &input.paths,
        author: &input.author,
        message_patterns: &[],
        after: input.after,
        before: input.before,
        order: input.order,
        global_options: input.global_options,
        follow: input.follow,
        first_parent: input.first_parent,
        skip_merges: input.skip_merges,
        ignore_case: false,
    };
    let limit = input.limit as usize;
    let offset = input.offset as usize;
    let (args, remaining_skip) = if input.follow {
        (filters.arguments(limit + offset, 0)?, offset)
    } else {
        (filters.arguments(limit, offset)?, 0)
    };
    Some((args, Selection::Offset(remaining_skip)))
}

pub fn list_arguments(input: wire::ListCommitsRequest) -> Option<(Vec<String>, Selection, usize)> {
    let [revision] = input.revisions.as_slice() else {
        return None;
    };
    let page = input.pagination_params?;
    if !(1..=100).contains(&page.limit)
        || input.skip > 10_000
        || input.disable_walk
        || input.max_parents != 0
        || input.reverse
        || input.trailers
        || (input.follow && input.skip > 0)
    {
        return None;
    }
    let filters = Filters {
        revision: revision.as_bytes(),
        paths: &input.paths,
        author: &input.author,
        message_patterns: &input.commit_message_patterns,
        after: input.after,
        before: input.before,
        order: input.order,
        global_options: input.global_options,
        follow: input.follow,
        first_parent: input.first_parent,
        skip_merges: false,
        ignore_case: input.ignore_case,
    };
    let limit = page.limit as usize;
    let (scan_limit, selection) = if page.page_token.is_empty() {
        (limit + 1, Selection::Offset(0))
    } else {
        let id = decode_cursor(page.page_token)?;
        (
            CURSOR_SCAN_LIMIT,
            Selection::After {
                id,
                count: limit + 1,
            },
        )
    };
    Some((
        filters.arguments(scan_limit, input.skip as usize)?,
        selection,
        limit,
    ))
}

fn decode_cursor(token: String) -> Option<String> {
    if commit::object_id(token.as_bytes()) {
        return Some(token);
    }
    if token.len() > 256 {
        return None;
    }
    let bytes = STANDARD.decode(token).ok()?;
    let decoded: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let id = decoded.get("commit_id")?.as_str()?;
    commit::object_id(id.as_bytes()).then(|| id.to_owned())
}

pub fn encode_cursor(id: &str) -> String {
    STANDARD.encode(format!(r#"{{"commit_id":"{id}"}}"#))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_matches_gitaly_json_and_accepts_legacy_oid() {
        let id = "a".repeat(40);
        let encoded = encode_cursor(&id);
        assert_eq!(
            STANDARD.decode(&encoded).unwrap(),
            format!(r#"{{"commit_id":"{id}"}}"#).as_bytes()
        );
        assert_eq!(decode_cursor(encoded), Some(id.clone()));
        assert_eq!(decode_cursor(id.clone()), Some(id));
        assert_eq!(decode_cursor("not-an-object".into()), None);
    }

    #[tokio::test]
    async fn cursor_is_exclusive_and_deep_pages_fall_back() {
        let before = "1".repeat(40);
        let anchor = "2".repeat(40);
        let first = "3".repeat(40);
        let second = "4".repeat(40);
        let input = format!("{before}\n{anchor}\n{first}\n{second}\nunread tail\n");
        assert_eq!(
            read_after(input.as_bytes(), &anchor, 2).await.unwrap(),
            [first, second]
        );
        let short = format!("{before}\n");
        assert!(
            read_after(short.as_bytes(), &anchor, 2)
                .await
                .unwrap()
                .is_empty()
        );
        let capped = format!(
            "{}{anchor}\n{before}\n",
            short.repeat(CURSOR_SCAN_LIMIT - 2)
        );
        assert!(read_after(capped.as_bytes(), &anchor, 2).await.is_err());
    }
}
