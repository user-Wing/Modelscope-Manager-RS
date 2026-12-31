use super::*;
use std::collections::{HashMap, HashSet};

fn load_index(
    data: &Path,
    mounts: Vec<Mount>,
    tags: std::collections::HashMap<String, String>,
    accounts: HashMap<String, String>,
) -> Result<Vec<Hit>> {
    let mut index = Vec::new();
    for m in mounts {
        let mut files = cache(data, &m, None)?;
        tree(&mut files, &m.root);
        let key = m.key();
        let account = accounts.get(&m.account).cloned().unwrap_or_else(|| {
            if m.public() {
                "公共池".into()
            } else {
                m.account.clone()
            }
        });
        let mount = Arc::new(m);
        for file in files {
            let tag = if tags.is_empty() {
                String::new()
            } else {
                tags.get(&format!("{key}:{}", file.path))
                    .cloned()
                    .unwrap_or_default()
            };
            index.push(Hit {
                mount: mount.clone(),
                account: account.clone(),
                file,
                tag,
            });
        }
    }
    Ok(index)
}

// ---------------------------------------------------------------------------
// Query language
// ---------------------------------------------------------------------------

const BASIC_KEYS: [&str; 9] = [
    "path",
    "name",
    "ext",
    "type",
    "repo",
    "tag",
    "status",
    "direction",
    "folder",
];
#[derive(Default, Debug)]
struct Query {
    invalid: bool,
    basic: Vec<(String, regex::Regex)>,
    size_min: Option<u64>,
    size_max: Option<u64>,
    modified: Vec<(i64, i64)>,
    storage: Option<bool>,
    hash_prefix: Option<String>,
    depth: Option<(u8, u32)>,
    parent: Option<regex::Regex>,
    child: Option<regex::Regex>,
    empty: bool,
    missing_hash: bool,
    dup: bool,
    folders_only: bool,
    account: Option<regex::Regex>,
    regex: Option<regex::Regex>,
}

fn bytes_value(raw: &str) -> Option<u64> {
    let s = raw.trim().to_ascii_lowercase().replace(' ', "");
    if s.is_empty() {
        return None;
    }
    let split = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let value: f64 = num.parse().ok()?;
    if !value.is_finite() || value < 0. {
        return None;
    }
    let mult: f64 = match unit.trim_end_matches('b') {
        "" => 1.,
        "k" | "ki" => 1024.,
        "m" | "mi" => 1024. * 1024.,
        "g" | "gi" => 1024. * 1024. * 1024.,
        "t" | "ti" => 1024. * 1024. * 1024. * 1024.,
        _ => return None,
    };
    Some((value * mult).round() as u64)
}

fn parse_size(spec: &str) -> Option<(Option<u64>, Option<u64>)> {
    let spec = spec.trim();
    if spec.contains("..") {
        let (a, b) = spec.split_once("..")?;
        let min = if a.is_empty() {
            None
        } else {
            Some(bytes_value(a)?)
        };
        let max = if b.is_empty() {
            None
        } else {
            Some(bytes_value(b)?)
        };
        return Some((min, max));
    }
    for (op, kind) in [(">=", 0u8), ("<=", 1), (">", 2), ("<", 3), ("=", 4)] {
        if let Some(rest) = spec.strip_prefix(op) {
            let v = bytes_value(rest)?;
            return Some(match kind {
                0 => (Some(v), None),
                1 => (None, Some(v)),
                2 => (Some(v.checked_add(1)?), None),
                3 => (None, Some(v.checked_sub(1)?)),
                _ => (Some(v), Some(v)),
            });
        }
    }
    let v = bytes_value(spec)?;
    Some((Some(v), Some(v)))
}

fn parse_depth(spec: &str) -> Option<(u8, u32)> {
    let spec = spec.trim();
    for (op, kind) in [(">=", 0u8), ("<=", 1), (">", 2), ("<", 3), ("=", 4)] {
        if let Some(rest) = spec.strip_prefix(op) {
            return Some((kind, rest.trim().parse().ok()?));
        }
    }
    Some((4, spec.parse().ok()?))
}

fn local_midnight(days_ago: i64) -> i64 {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let offset = now.offset();
    let date = now.date() - time::Duration::days(days_ago);
    date.with_hms(0, 0, 0)
        .ok()
        .map(|dt| dt.assume_offset(offset).unix_timestamp())
        .unwrap_or(now.unix_timestamp())
}

fn utc_date_range(year: i32, month: Option<u8>, day: Option<u8>) -> Option<(i64, i64)> {
    let (start, end) = match (month, day) {
        (None, None) => (
            time::Date::from_calendar_date(year, time::Month::January, 1).ok()?,
            time::Date::from_calendar_date(year + 1, time::Month::January, 1).ok()?,
        ),
        (Some(m), None) => {
            let start =
                time::Date::from_calendar_date(year, time::Month::try_from(m).ok()?, 1).ok()?;
            let end = if m == 12 {
                time::Date::from_calendar_date(year + 1, time::Month::January, 1).ok()?
            } else {
                time::Date::from_calendar_date(year, time::Month::try_from(m + 1).ok()?, 1).ok()?
            };
            (start, end)
        }
        (Some(m), Some(d)) => {
            let start =
                time::Date::from_calendar_date(year, time::Month::try_from(m).ok()?, d).ok()?;
            (start, start.next_day()?)
        }
        (None, Some(_)) => return None,
    };
    Some((
        start.midnight().assume_utc().unix_timestamp(),
        end.midnight().assume_utc().unix_timestamp(),
    ))
}

fn parse_modified(spec: &str) -> Option<(i64, i64)> {
    let spec = spec.trim();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    match spec.to_ascii_lowercase().as_str() {
        "today" => Some((local_midnight(0), local_midnight(-1))),
        "yesterday" => Some((local_midnight(1), local_midnight(0))),
        "lastweek" => {
            let local = time::OffsetDateTime::now_local()
                .unwrap_or_else(|_| time::OffsetDateTime::now_utc());
            let days = i64::from(local.weekday().number_days_from_monday());
            Some((local_midnight(days + 7), local_midnight(days)))
        }
        "last7d" => Some((now - 7 * 86_400, now + 1)),
        "last30d" | "lastmonth" => Some((now - 30 * 86_400, now + 1)),
        "year" | "thisyear" => {
            let year = time::OffsetDateTime::now_utc().year();
            utc_date_range(year, None, None)
        }
        _ => {
            // YYYY, YYYY-MM, YYYY-MM-DD
            let parts: Vec<&str> = spec.split('-').collect();
            if parts.is_empty() || parts.len() > 3 {
                return None;
            }
            let year: i32 = parts[0].parse().ok()?;
            let month = match parts.get(1) {
                Some(s) => Some(s.parse::<u8>().ok()?),
                None => None,
            };
            let day = match parts.get(2) {
                Some(s) => Some(s.parse::<u8>().ok()?),
                None => None,
            };
            utc_date_range(year, month, day)
        }
    }
}

fn regex_ci(pattern: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .ok()
}

fn parse_query(query: &str) -> Query {
    let mut q = Query::default();
    static TERMS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let terms = TERMS.get_or_init(|| regex::Regex::new(r#"([^\s"]|"[^"]*")+"#).unwrap());
    for m in terms.find_iter(query) {
        let raw = m.as_str().replace('"', "");
        let Some((key, value)) = raw.split_once(':') else {
            // Plain text matches the name.
            match regex_ci(&regex::escape(&raw).replace(r"\*", ".*").replace(r"\?", ".")) {
                Some(re) => q.basic.push((String::new(), re)),
                None => q.invalid = true,
            }
            continue;
        };
        let key = key.to_ascii_lowercase();
        if key == "regex" {
            match regex::RegexBuilder::new(value)
                .case_insensitive(true)
                .build()
            {
                Ok(re) => q.regex = Some(re),
                Err(_) => q.invalid = true,
            }
            continue;
        }
        if key == "size" {
            match parse_size(value) {
                Some((min, max)) => {
                    q.size_min = q.size_min.max(min);
                    if let Some(max) = max {
                        q.size_max = Some(q.size_max.map_or(max, |old| old.min(max)));
                    }
                }
                None => q.invalid = true,
            }
            continue;
        }
        if key == "dm" {
            match parse_modified(value) {
                Some(range) => q.modified.push(range),
                None => q.invalid = true,
            }
            continue;
        }
        if key == "after" || key == "before" {
            let Some((start, end)) = parse_modified(value) else {
                q.invalid = true;
                continue;
            };
            if key == "after" {
                q.modified.push((start, i64::MAX));
            } else {
                q.modified.push((i64::MIN, end));
            }
            continue;
        }
        if key == "storage" {
            match value.to_ascii_lowercase().as_str() {
                "lfs" => q.storage = Some(true),
                "git" => q.storage = Some(false),
                _ => q.invalid = true,
            }
            continue;
        }
        if key == "hash" {
            q.hash_prefix = Some(value.trim().trim_end_matches('*').to_ascii_lowercase());
            continue;
        }
        if key == "depth" {
            match parse_depth(value) {
                Some(d) => q.depth = Some(d),
                None => q.invalid = true,
            }
            continue;
        }
        if key == "parent" {
            match regex_ci(value) {
                Some(re) => q.parent = Some(re),
                None => q.invalid = true,
            }
            continue;
        }
        if key == "child" {
            match regex_ci(value) {
                Some(re) => q.child = Some(re),
                None => q.invalid = true,
            }
            continue;
        }
        if key == "account" {
            match regex_ci(value) {
                Some(re) => q.account = Some(re),
                None => q.invalid = true,
            }
            continue;
        }
        let truthy = matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "是"
        );
        match key.as_str() {
            "empty" => {
                q.empty = truthy;
                continue;
            }
            "missinghash" => {
                q.missing_hash = truthy;
                continue;
            }
            "dup" => {
                q.dup = truthy;
                continue;
            }
            "folders" => {
                q.folders_only = truthy;
                continue;
            }
            _ => {}
        }
        if BASIC_KEYS.contains(&key.as_str()) {
            let pattern = regex::escape(value)
                .replace(r"\*", ".*")
                .replace(r"\?", ".");
            match regex_ci(&pattern) {
                Some(re) => q.basic.push((key, re)),
                None => q.invalid = true,
            }
        } else {
            // Unknown `foo:` prefix is treated as literal name text, matching the
            // previous behavior for filenames that contain a colon.
            let pattern = regex::escape(&raw).replace(r"\*", ".*").replace(r"\?", ".");
            match regex_ci(&pattern) {
                Some(re) => q.basic.push((String::new(), re)),
                None => q.invalid = true,
            }
        }
    }
    q
}

fn matching(rows: &[Hit], query: &str, column: usize, desc: bool) -> Vec<usize> {
    if query.trim().is_empty() {
        return vec![];
    }
    let q = parse_query(query);
    if q.invalid || (q.basic.is_empty() && !q.has_advanced()) {
        return vec![];
    }
    let dup_counts: HashMap<(String, u64), usize> = if q.dup {
        let mut m = HashMap::new();
        for h in rows
            .iter()
            .filter(|h| !h.file.is_dir && !h.file.sha256.is_empty() && h.file.size > 0)
        {
            *m.entry((h.file.sha256.to_ascii_lowercase(), h.file.size))
                .or_insert(0usize) += 1;
        }
        m
    } else {
        HashMap::new()
    };
    fn child_key<'a>(h: &'a Hit, path: &'a str) -> (&'a str, &'a str, &'a str, &'a str, &'a str) {
        (
            &h.mount.account,
            &h.mount.repo.kind,
            &h.mount.repo.id,
            &h.mount.root,
            path,
        )
    }
    let child_dirs: HashSet<_> = if let Some(re) = &q.child {
        let mut set = HashSet::new();
        for h in rows.iter().filter(|h| !h.file.is_dir) {
            if re.is_match(basename(&h.file.path)) {
                let mut p = parent(&h.file.path);
                while !p.is_empty() {
                    set.insert(child_key(h, p));
                    p = parent(p);
                }
            }
        }
        set
    } else {
        HashSet::new()
    };
    let mut hits: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            let f = &h.file;
            let name = basename(&f.path);
            if q.folders_only && !f.is_dir {
                return false;
            }
            for (key, re) in &q.basic {
                let field = match key.as_str() {
                    "path" => &f.path,
                    "repo" => &h.mount.repo.id,
                    "type" => file_type(f),
                    "tag" => &h.tag,
                    "ext" => name.rsplit_once('.').map(|x| x.1).unwrap_or(""),
                    _ => name,
                };
                if !re.is_match(field) {
                    return false;
                }
            }
            if let Some(re) = &q.regex
                && !(re.is_match(&f.path) || re.is_match(name))
            {
                return false;
            }
            if let Some(min) = q.size_min
                && f.size < min
            {
                return false;
            }
            if let Some(max) = q.size_max
                && f.size > max
            {
                return false;
            }
            if (q.storage.is_some()
                || q.hash_prefix.is_some()
                || q.missing_hash
                || q.dup
                || q.empty)
                && f.is_dir
            {
                return false;
            }
            if let Some(lfs) = q.storage
                && f.lfs != lfs
            {
                return false;
            }
            if let Some(prefix) = &q.hash_prefix
                && !f.sha256.to_ascii_lowercase().starts_with(prefix)
            {
                return false;
            }
            if q.missing_hash && !f.sha256.is_empty() {
                return false;
            }
            if q.empty && f.size != 0 {
                return false;
            }
            if q.dup {
                let key = (f.sha256.to_ascii_lowercase(), f.size);
                if dup_counts.get(&key).copied().unwrap_or(0) < 2 {
                    return false;
                }
            }
            if let Some((op, want)) = q.depth {
                let depth = f.path.matches('/').count() as u32;
                let ok = match op {
                    0 => depth >= want,
                    1 => depth <= want,
                    2 => depth > want,
                    3 => depth < want,
                    _ => depth == want,
                };
                if !ok {
                    return false;
                }
            }
            if let Some(re) = &q.parent
                && !re.is_match(parent(&f.path))
            {
                return false;
            }
            if q.child.is_some() && (!f.is_dir || !child_dirs.contains(&child_key(h, &f.path))) {
                return false;
            }
            if let Some(re) = &q.account
                && !re.is_match(&h.account)
            {
                return false;
            }
            if !q.modified.is_empty() {
                let Some(date) = commit_time(&f.last_modified) else {
                    return false;
                };
                let ts = date.unix_timestamp();
                if !q
                    .modified
                    .iter()
                    .all(|(start, end)| ts >= *start && ts < *end)
                {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect();
    match column {
        0 => hits.sort_by_cached_key(|&i| basename(&rows[i].file.path).to_lowercase()),
        1 => hits.sort_by_key(|&i| rows[i].file.size),
        2 => hits.sort_by_key(|&i| file_type(&rows[i].file)),
        3 => hits.sort_by_key(|&i| &rows[i].mount.repo.id),
        _ => hits.sort_by_key(|&i| &rows[i].file.path),
    }
    if desc {
        hits.reverse();
    }
    hits
}

impl Query {
    fn has_advanced(&self) -> bool {
        self.size_min.is_some()
            || self.size_max.is_some()
            || !self.modified.is_empty()
            || self.storage.is_some()
            || self.hash_prefix.is_some()
            || self.depth.is_some()
            || self.parent.is_some()
            || self.child.is_some()
            || self.empty
            || self.missing_hash
            || self.dup
            || self.folders_only
            || self.account.is_some()
            || self.regex.is_some()
    }
}

impl Manager {
    pub(super) fn search_hit(&self, pos: usize) -> Option<Hit> {
        self.search_index.get(*self.hits.get(pos)?).cloned()
    }

    pub(super) fn load_search(&mut self, cx: &mut Cx) {
        self.search_task = None;
        let data = self.data.clone();
        let mounts = self.c.mounts.clone();
        let tags = self.c.tags.clone();
        let accounts = self
            .c
            .accounts
            .iter()
            .map(|a| (a.id.clone(), a.label.clone()))
            .collect::<HashMap<_, _>>();
        let task = cx.background_spawn(async move { load_index(&data, mounts, tags, accounts) });
        self.search_load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.search_load = None;
                match result {
                    Ok(rows) => {
                        s.search_index = Arc::new(rows);
                        s.hits.clear();
                        s.search_now(cx);
                    }
                    Err(e) => s.error(e),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn search_now(&mut self, cx: &mut Cx) {
        // Dropping the previous task also discards any late results from older queries.
        self.search_task = None;
        let query = self.query.read(cx).value();
        if query.trim().is_empty() || self.search_load.is_some() {
            self.hits.clear();
            cx.notify();
            return;
        }
        let rows = self.search_index.clone();
        let (col, desc) = (self.hit_sort, self.hit_desc);
        let task = cx.background_spawn(async move { matching(&rows, &query, col, desc) });
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |s, cx| {
                s.hits = hits;
                s.search_task = None;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, FileEntry, Hit, Mount, matching, parse_query, parse_size};

    fn row(path: &str, size: u64, sha: &str, modified: &str, lfs: bool) -> Hit {
        Hit {
            mount: Arc::new(Mount::default()),
            account: "ARXChem".into(),
            file: FileEntry {
                path: path.into(),
                size,
                sha256: sha.into(),
                is_dir: false,
                lfs,
                last_modified: modified.into(),
                ..Default::default()
            },
            tag: "assets".into(),
        }
    }

    #[test]
    fn regression_search_literal_and_mount_isolation() {
        let mut first = row("lib", 0, "", "", false);
        first.file.is_dir = true;
        let mut other = first.clone();
        Arc::make_mut(&mut other.mount).repo.id = "u/other".into();
        let rows = [
            first,
            other,
            row("lib/[1].txt", 1, "", "", false),
            row("lib/1xtxt", 1, "", "", false),
        ];
        assert_eq!(matching(&rows, "child:txt", 0, false), [0]);
        assert_eq!(matching(&rows, "[1].txt", 0, false), [2]);
        assert!(matching(&rows, "size:<1 ext:txt", 0, false).is_empty());
    }

    #[test]
    fn plain_terms_ignore_ancestor_names_but_path_is_explicit() {
        let rows = ["Model/other.bin", "src/MODEL.bin", "Model"].map(|path| Hit {
            mount: Arc::new(Mount::default()),
            account: "ARXChem".into(),
            file: FileEntry {
                path: path.into(),
                is_dir: path == "Model",
                ..Default::default()
            },
            tag: "assets".into(),
        });
        assert_eq!(matching(&rows, "model", 0, false), [2, 1]);
        assert_eq!(matching(&rows, "path:Model/ ext:bin", 0, false), [0]);
        assert_eq!(matching(&rows, "name:mod*.bin tag:assets", 0, false), [1]);
        assert!(matching(&rows, "  ", 0, false).is_empty());
    }

    #[test]
    fn advanced_filters_combine() {
        let dir = |path: &str| Hit {
            mount: Arc::new(Mount::default()),
            account: "ARXChem".into(),
            file: FileEntry {
                path: path.into(),
                is_dir: true,
                ..Default::default()
            },
            tag: String::new(),
        };
        let rows = vec![
            dir("a"),
            dir("b"),
            row(
                "a/big.mkv",
                12 * 1024 * 1024 * 1024,
                &"a".repeat(64),
                "2026-12-20T00:00:00Z",
                true,
            ),
            row(
                "a/small.mp4",
                1024,
                &"b".repeat(64),
                "2025-01-02T00:00:00Z",
                true,
            ),
            row(
                "b/big.mkv",
                12 * 1024 * 1024 * 1024,
                &"a".repeat(64),
                "2026-12-21T00:00:00Z",
                true,
            ),
            row("c.txt", 0, "", "2026-12-21T00:00:00Z", false),
        ];
        assert_eq!(matching(&rows, "size:>10GB ext:mkv", 0, false).len(), 2);
        assert_eq!(matching(&rows, "size:1GB..20GB", 1, false), [2, 4]);
        assert_eq!(matching(&rows, "dm:2026-12", 0, false).len(), 3);
        assert_eq!(matching(&rows, "dup:true", 0, false), [2, 4]);
        assert_eq!(matching(&rows, "missinghash:true", 0, false), [5]);
        assert_eq!(matching(&rows, "empty:true", 0, false), [5]);
        assert_eq!(matching(&rows, "storage:lfs size:<1GB", 0, false), [3]);
        assert_eq!(matching(&rows, "hash:aaaa", 0, false).len(), 2);
        assert_eq!(matching(&rows, "child:big", 0, false), [0, 1]);
        assert_eq!(matching(&rows, "parent:a", 0, false), [2, 3]);
        assert_eq!(matching(&rows, "child:big name:a", 0, false), [0]);
        assert_eq!(matching(&rows, "regex:\\.mkv$", 0, false).len(), 2);
        assert_eq!(matching(&rows, "account:arx", 0, false).len(), 6);
        assert_eq!(matching(&rows, "depth:0", 0, false).len(), 3);
    }

    #[test]
    fn invalid_advanced_values_yield_no_hits() {
        let rows = vec![row("a.txt", 1, "", "", false)];
        assert!(matching(&rows, "size:>wat", 0, false).is_empty());
        assert!(parse_query("size:>wat").invalid);
        assert!(matching(&rows, "dm:notadate", 0, false).is_empty());
        assert_eq!(
            parse_size("10GB"),
            Some((Some(10 * 1024 * 1024 * 1024), Some(10 * 1024 * 1024 * 1024)))
        );
    }
}
