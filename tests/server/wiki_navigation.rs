use super::{
    Api, GitAccount, Postgres, checked, header_value, request, request_with_headers, serve,
};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, tail) = text
        .split_once(start)
        .unwrap_or_else(|| panic!("missing {start}"));
    tail.split_once(end).unwrap().0
}

/// The slug and the link of every row in a wiki page list.
fn rows(list: &str) -> Vec<(String, String)> {
    list.split(r#"<a data-testid="wiki-page-link""#)
        .skip(1)
        .map(|row| {
            let slug = between(row, r#"data-qa-page-name=""#, "\"");
            let slug = slug.replace("&lt;", "<").replace("&gt;", ">");
            (slug, between(row, r#"href=""#, "\"").to_owned())
        })
        .collect()
}

fn slugs(list: &str) -> Vec<String> {
    rows(list).into_iter().map(|(slug, _)| slug).collect()
}

fn sort_link(list: &str) -> &str {
    let button = between(list, "reverse-sort-btn", ">");
    between(button, r#"href=""#, "\"")
}

/// The page description that the wiki application receives, or None for any other page.
fn article(html: &str) -> Option<Value> {
    let (_, tail) = html.split_once(r#" data-page-info=""#)?;
    let info = tail.split_once('"')?.0;
    let info = info
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    Some(serde_json::from_str(&info).unwrap())
}

struct Browser<'a> {
    api: Api<'a>,
    root: &'a Path,
}

impl Browser<'_> {
    fn open(&self, path: &str) -> String {
        self.api.expect("GET", path, None, 200)
    }

    fn location(&self, path: &str, options: &[&str], expected: u16) -> String {
        let mut all = vec!["--header", &self.api.user.basic];
        all.extend(options);
        let file = self.root.join("response-headers");
        let (status, headers, body) = request_with_headers(self.api.base, path, &all, &file);
        assert_eq!(status, expected, "{path}: {body}");
        header_value(&headers, "location").unwrap().to_owned()
    }

    fn shows(&self, slug: &str, path: &str) -> bool {
        let (status, html) = self.api.send("GET", path, None);
        status == 200
            && article(&html).is_some_and(|info| {
                info["slug"] == slug && info["content"] == format!("Text of {slug}")
            })
    }
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn sorting_keeps_the_scope_of_a_wiki_page_list() {
    let temp = tempfile::Builder::new()
        .prefix("forge-wiki-sort-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let postgres = Postgres::start(root);
    let (_app, base) = serve(postgres.forge(), root);
    let owner = GitAccount::create(&postgres, root, &base, "owner");
    let api = Api::new(&base, &owner);
    let project = api.post("/api/v4/projects", json!({"name": "manual"}));
    let pages = format!("/api/v4/projects/{}/wikis", project["id"]);
    for title in ["home", "templates/Outline", "templates/Report"] {
        api.post(&pages, json!({"title": title, "content": "Text"}));
    }
    let browser = Browser { api, root };
    let templates = ["templates/Outline", "templates/Report"].as_slice();
    let all = ["home", "templates/Outline", "templates/Report"].as_slice();
    for (scope, ascending) in [("templates", templates), ("pages", all)] {
        let address = format!("/owner/manual/-/wikis/{scope}");
        let descending = ascending.iter().rev().copied().collect::<Vec<_>>();
        let list = browser.open(&address);
        assert_eq!(slugs(&list), ascending);
        let reverse = sort_link(&list);
        assert_eq!(reverse, format!("{address}?direction=desc"));
        let list = browser.open(reverse);
        assert_eq!(slugs(&list), descending);
        let restore = sort_link(&list);
        assert_eq!(restore, format!("{address}?direction=asc"));
        let list = browser.open(restore);
        assert_eq!(slugs(&list), ascending);
        assert_eq!(sort_link(&list), reverse);
    }
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn every_listed_wiki_page_opens_when_its_slug_matches_a_route() {
    let temp = tempfile::Builder::new()
        .prefix("forge-wiki-routes-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let postgres = Postgres::start(root);
    let (_app, base) = serve(postgres.forge(), root);
    let owner = GitAccount::create(&postgres, root, &base, "owner");
    let reader = GitAccount::create(&postgres, root, &base, "reader");
    let api = Api::new(&base, &owner);
    let project = api.post(
        "/api/v4/projects",
        json!({"name": "manual", "visibility": "private"}),
    );
    let project = format!("/api/v4/projects/{}", project["id"]);
    let pages = format!("{project}/wikis");
    let wiki = "/owner/manual/-/wikis";
    let browser = Browser { api, root };
    let upload = format!("uploads/{}/notes", "a".repeat(32));
    for slug in [
        "home",
        "Manual",
        "pages",
        "templates",
        "new",
        "git_access",
        "-/confluence",
        "Manual/history",
        "Manual/diff",
        "Manual/edit",
        "Manual/raw",
        "Orphan/history",
        "templates/history",
        "uploads/notes",
        "<b>/history",
        &upload,
    ] {
        let saved = api.post(
            &pages,
            json!({"title": slug, "content": format!("Text of {slug}")}),
        );
        assert_eq!(saved["slug"], slug);
    }

    // Pages that arrive in a Git push follow the same rule.
    let clone = root.join("clone");
    checked(
        owner
            .git(root)
            .arg("clone")
            .arg(format!("{base}/owner/manual.wiki.git"))
            .arg(&clone),
    );
    fs::create_dir(clone.join("Guide")).unwrap();
    fs::write(clone.join("Guide/edit.md"), "Text of Guide/edit").unwrap();
    checked(owner.git(&clone).args(["add", "."]));
    checked(owner.git(&clone).args(["commit", "-m", "Add a guide"]));
    checked(owner.git(&clone).args(["push", "origin", "HEAD:main"]));

    let list = browser.open(&format!("{wiki}/pages"));
    let listed = rows(&list);
    assert_eq!(listed.len(), 17);
    let broken = listed
        .iter()
        .filter(|(slug, link)| !browser.shows(slug, link))
        .collect::<Vec<_>>();
    assert!(broken.is_empty(), "links without their article: {broken:?}");
    let link = |slug: &str| {
        let found = listed.iter().find(|(listed, _)| listed == slug);
        found
            .unwrap_or_else(|| panic!("{slug} is not listed"))
            .1
            .as_str()
    };
    let sidebar = api.get("/owner/manual/-/autocomplete_sources/wikis");
    for page in sidebar.as_array().unwrap() {
        assert_eq!(page["path"], link(page["slug"].as_str().unwrap()));
    }
    let recent = api.get("/api/dashboard/recent");
    let recent = recent.as_array().unwrap();
    assert!(!recent.is_empty());
    for item in recent {
        let (path, suffix) = (item["project_path"].as_str(), item["suffix"].as_str());
        let visited = format!("/{}{}", path.unwrap(), suffix.unwrap());
        if !visited.contains('<') {
            assert!(listed.iter().any(|(_, link)| *link == visited), "{visited}");
        }
    }

    // Ordinary pages and the routes themselves keep their addresses.
    for slug in ["home", "Manual", "git_access", "uploads/notes"] {
        assert_eq!(link(slug), format!("{wiki}/{slug}"));
    }
    let history = browser.open(&format!("{wiki}/Manual/history"));
    assert!(history.contains(r#"data-testid="wiki-history-table""#));
    assert!(history.contains(&format!(r#"href="{wiki}/Manual?version_id="#)));
    let raw = browser.open(&format!("{wiki}/Manual/raw"));
    assert_eq!(raw, "Text of Manual");
    let editor = browser.location(&format!("{wiki}/new"), &[], 307);
    assert!(editor.ends_with("?random_title=true&view=create"));

    // History, comparison and editing of such a page return to the article.
    let orphan = link("Orphan/history");
    let history = browser.open(&format!("{wiki}/Orphan/history/history"));
    let version =
        between(&history, r#"data-label="Version"><a href=""#, "\"").replace("&amp;", "&");
    assert!(version.starts_with(&format!("{orphan}?version_id=")));
    assert!(browser.shows("Orphan/history", &version));
    let diff = between(&history, r#"class="commit-content"><a title=""#, "</a>");
    let diff = browser.open(between(diff, r#"href=""#, "\""));
    assert!(diff.contains(&format!(r#"href="{orphan}?version_id="#)));
    assert_eq!(
        browser.location(&format!("{wiki}/Orphan/history/edit"), &[], 307),
        format!("{orphan}?edit=true")
    );

    // The form posts to the article address and its redirect leads back there.
    let info = article(&browser.open(orphan)).unwrap();
    assert_eq!(info["path"], orphan);
    let version = format!(
        "wiki[last_commit_sha]={}",
        info["last_commit_sha"].as_str().unwrap()
    );
    let update = [
        "--data-urlencode",
        "_method=put",
        "--data-urlencode",
        &version,
        "--data-urlencode",
        "wiki[title]=Orphan/diff",
        "--data-urlencode",
        "wiki[content]=Text of Orphan/diff",
    ];
    let renamed = browser.location(orphan, &update, 303);
    assert!(browser.shows("Orphan/diff", &renamed));
    let create = [
        "--data-urlencode",
        "wiki[title]=Fresh/raw",
        "--data-urlencode",
        "wiki[content]=Text of Fresh/raw",
    ];
    let created = browser.location(wiki, &create, 303);
    assert!(browser.shows("Fresh/raw", &created));

    // The article address applies the same access checks as an ordinary one.
    let reader = Api::new(&base, &reader);
    let directory = link("pages");
    reader.expect("GET", directory, None, 404);
    api.put(&project, json!({"visibility": "public"}));
    reader.expect("GET", directory, None, 200);
    reader.expect("GET", &format!("{directory}?edit=true"), None, 403);
    let mut denied = vec!["--header", reader.user.basic.as_str()];
    denied.extend(["--data-urlencode", "_method=delete"]);
    for address in [link("Manual"), directory] {
        assert_eq!(request(&base, address, &denied).0, 404, "{address}");
    }
    assert!(browser.shows("pages", directory));
    let deleted = browser.location(directory, &["--data-urlencode", "_method=delete"], 303);
    assert_eq!(deleted, wiki);
    api.expect("GET", &format!("{pages}/pages"), None, 404);
}
