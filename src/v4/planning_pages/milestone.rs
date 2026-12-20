use super::*;
use crate::v4::{input::WriteResult, milestones};
use chrono::NaiveDate;

mod details;
mod personal;
pub(in crate::v4) use personal::dashboard;

fn state(filters: &Filters) -> &'static str {
    match filters.state.as_deref() {
        Some("closed") => "closed",
        Some("all") => "all",
        _ => "opened",
    }
}

fn tabs(url: &str, state: &str, opened: i64, closed: i64) -> String {
    format!(
        include_str!("../../../web/planning/milestone_tabs.html"),
        url = url,
        active = tab_class(state == "opened"),
        closed_class = tab_class(state == "closed"),
        all_class = tab_class(state == "all"),
        opened = opened,
        closed = closed,
        total = opened + closed
    )
}

fn search(url: &str, state: &str, sort: &str, filters: &Filters) -> String {
    format!(
        include_str!("../../../web/planning/milestone_search.html"),
        url = url,
        state = state,
        sort = sort,
        search = escape(&filters.search)
    )
}

const SORTS: &[(&str, &str, &str)] = &[
    ("due_date_asc", "Due soon", "m.due_date ASC NULLS LAST"),
    ("due_date_desc", "Due later", "m.due_date DESC NULLS LAST"),
    (
        "start_date_asc",
        "Start soon",
        "m.start_date ASC NULLS LAST",
    ),
    (
        "start_date_desc",
        "Start later",
        "m.start_date DESC NULLS LAST",
    ),
    ("name_asc", "Name, ascending", "lower(m.title)"),
    ("name_desc", "Name, descending", "lower(m.title) DESC"),
];

fn can_edit(ctx: &Context) -> bool {
    ctx.permits(Permission::Plan)
}

#[derive(sqlx::FromRow)]
struct Milestone {
    id: i64,
    iid: i64,
    title: String,
    description: String,
    state: String,
    start_date: Option<NaiveDate>,
    due_date: Option<NaiveDate>,
    issues: i64,
    done: i64,
    reviews: i64,
}

// All counts must use the same actor visibility as the tab contents.
const COUNTS: &str = "    LEFT JOIN (SELECT milestone_id,count(*) AS issues,
        count(*) FILTER(WHERE is_closed) AS done FROM visible v
        CROSS JOIN LATERAL forge_readable_issues($2,v.id)
        WHERE milestone_id IS NOT NULL GROUP BY milestone_id) i ON i.milestone_id=m.id
    LEFT JOIN (SELECT milestone_id,count(*) AS reviews FROM reviews JOIN visible v ON reviews.project_id=v.id
        WHERE milestone_id IS NOT NULL AND forge_repository_code_readable(v.id,$2)
        AND forge_merge_requests_available(v.id,$2)
        GROUP BY milestone_id) r ON r.milestone_id=m.id
";

fn select() -> String {
    format!(
        "WITH visible AS (
    SELECT p.id FROM forge_visible_projects($2) p
    WHERE forge_planning_scope(p.id,$1,$3))
    SELECT m.id,m.iid,m.title,m.description,m.state,m.start_date,m.due_date,
    coalesce(i.issues,0) AS issues,coalesce(i.done,0) AS done,coalesce(r.reviews,0) AS reviews
    FROM project_milestones m
    {COUNTS}    WHERE (m.project_id=$1 OR m.group_id=$3)"
    )
}

impl Milestone {
    async fn lookup(app: &App, ctx: &Context, iid: i64) -> WebResult<Self> {
        sqlx::query_as(&format!("{} AND m.iid=$4", select()))
            .bind(ctx.scope().project())
            .bind(ctx.actor())
            .bind(ctx.scope().group())
            .bind(iid)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?
            .ok_or_else(missing)
    }

    fn active(&self) -> bool {
        self.state == "active"
    }
    fn status(&self) -> &'static str {
        if self.active() { "Open" } else { "Closed" }
    }
    fn variant(&self) -> &'static str {
        if self.active() { "success" } else { "info" }
    }
    fn progress(&self) -> i64 {
        if self.issues == 0 {
            0
        } else {
            100 * self.done / self.issues
        }
    }
    fn dates(&self) -> String {
        [self.start_date, self.due_date]
            .into_iter()
            .flatten()
            .map(|d| d.format("%b %-d, %Y").to_string())
            .collect::<Vec<_>>()
            .join(" – ")
    }
    fn actions(&self, path: &str, detail: bool, show_delete: bool) -> String {
        let mut actions = String::new();
        if detail {
            let (action, label) = if self.active() {
                ("close", "Close")
            } else {
                ("activate", "Reopen")
            };
            actions = format!(
                r#"<a class="gl-button btn btn-md btn-default btn-close gl-hidden @md/panel:gl-inline-flex" rel="nofollow" data-method="put" href="/{path}/-/milestones/{}?milestone%5Bstate_event%5D={action}"><span class="gl-button-text">{label} milestone</span></a>"#,
                self.iid
            );
        }
        actions.push_str(&format!(
            include_str!("../../../web/planning/milestone_actions.html"),
            active = self.active(),
            show_delete = show_delete,
            title = escape(&self.title),
            path = path,
            id = self.id,
            iid = self.iid,
            issues = self.issues,
            reviews = self.reviews,
            size = if detail {
                r#"data-is-detail-page="true""#
            } else {
                r#"data-size="small""#
            }
        ));
        actions
    }
    fn row(&self, path: &str, owner: &str, edit: bool, dashboard: bool) -> String {
        format!(
            include_str!("../../../web/planning/milestone.html"),
            actions = if edit {
                self.actions(path, false, !dashboard)
            } else {
                String::new()
            },
            dates = self.dates(),
            done = self.done,
            issues = self.issues,
            icons = SPRITE,
            id = self.id,
            iid = self.iid,
            path = path,
            title = escape(&self.title),
            project = owner,
            icon = if path.starts_with("groups/") {
                "group"
            } else {
                "project"
            },
            progress = self.progress(),
            state = self.status().to_lowercase(),
            status = self.status(),
            variant = self.variant()
        )
    }
}

pub(super) async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Query(filters): Query<Filters>,
) -> WebResult<Response> {
    let ctx = route.read(&app, &headers).await?;
    let path = escape(&route.path());
    let page = filters.paging.validate()?;
    let state = state(&filters);
    let (sort, label, order) = SORTS
        .iter()
        .find(|s| Some(s.0) == filters.sort.as_deref())
        .unwrap_or(&SORTS[0]);
    let mut tx = issues::snapshot(&app.db).await?;
    let (opened, closed): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER(WHERE state='active'),count(*) FILTER(WHERE state='closed')
        FROM project_milestones WHERE (project_id=$1 OR group_id=$3) AND strpos(lower(title),lower($2))>0",
    )
    .bind(ctx.scope().project())
    .bind(&filters.search).bind(ctx.scope().group())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let select = select();
    let records = sqlx::query_as::<_, Milestone>(&format!(
        "{select}
        AND ($4='all' OR (m.state='active')=($4='opened')) AND strpos(lower(m.title),lower($5))>0
        ORDER BY {order},m.iid LIMIT $6 OFFSET $7"
    ))
    .bind(ctx.scope().project())
    .bind(ctx.actor())
    .bind(ctx.scope().group())
    .bind(state)
    .bind(&filters.search)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let create = if can_edit(&ctx) {
        format!(
            r#"<a data-testid="new-{}-milestone-link" title="New milestone" class="gl-button btn btn-md btn-confirm gl-ml-3" href="/{path}/-/milestones/new"><span class="gl-button-text">New milestone</span></a>"#,
            if route.group { "group" } else { "project" }
        )
    } else {
        String::new()
    };
    let total = opened + closed;
    let visible = match state {
        "closed" => closed,
        "all" => total,
        _ => opened,
    };
    let body = if total == 0 && filters.search.is_empty() {
        format!(
            include_str!("../../../web/planning/milestones_empty.html"),
            create = create
        )
    } else {
        format!(
            include_str!("../../../web/planning/milestones_list.html"),
            tabs = tabs(&format!("/{path}/-/milestones"), state, opened, closed),
            search = search(&format!("/{path}/-/milestones"), state, sort, &filters),
            icons = SPRITE,
            create = create,
            sort = sort,
            sort_label = label,
            sort_options = filters.sort_options(SORTS),
            rows = records
                .iter()
                .map(|m| m.row(&path, &project_name(&ctx), can_edit(&ctx), false))
                .collect::<String>(),
            pagination = filters.pagination(&page, visible)
        )
    };
    render(
        &app,
        &headers,
        &ctx,
        "milestones:index",
        "Milestones",
        &body,
    )
    .await
}

pub(super) async fn form(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Response> {
    let ctx = route.read(&app, &headers).await?;
    if !can_edit(&ctx) {
        return Err(missing());
    }
    let path = escape(&route.path());
    let mut action = format!("/{path}/-/milestones");
    let (page, heading, form_id, title, description, start, due) = if route.item.is_some() {
        let m = Milestone::lookup(&app, &ctx, route.id()?).await?;
        action.push_str(&format!("/{}", m.iid));
        (
            "milestones:edit",
            "Edit milestone",
            format!("edit_milestone_{}", m.id),
            escape(&m.title),
            escape(&m.description),
            m.start_date,
            m.due_date,
        )
    } else {
        (
            "milestones:new",
            "New milestone",
            "new_milestone".to_owned(),
            String::new(),
            String::new(),
            None,
            None,
        )
    };
    let edit = route.item.is_some();
    let body = format!(
        include_str!("../../../web/planning/milestone_form.html"),
        path = path,
        heading = heading,
        form_id = form_id,
        action = action,
        method = if edit { PATCH } else { "" },
        title = title,
        start_date = start.map(|d| d.to_string()).unwrap_or_default(),
        due_date = due.map(|d| d.to_string()).unwrap_or_default(),
        description = description,
        submit = if edit {
            "Save changes"
        } else {
            "Create milestone"
        }
    );
    render(&app, &headers, &ctx, page, heading, &body).await
}

#[derive(Deserialize, Default)]
pub(super) struct Fields {
    #[serde(rename = "milestone[title]")]
    title: Option<String>,
    #[serde(rename = "milestone[description]")]
    description: Option<String>,
    #[serde(rename = "milestone[start_date]")]
    start_date: Option<String>,
    #[serde(rename = "milestone[due_date]")]
    due_date: Option<String>,
    #[serde(rename = "milestone[state_event]")]
    state_event: Option<String>,
}

async fn update(
    app: &App,
    headers: &HeaderMap,
    route: &Route,
    form: Fields,
) -> WriteResult<Redirect> {
    let path = route.path();
    let ctx = route.read(app, headers).await?;
    let id = if route.item.is_some() {
        Some(Milestone::lookup(app, &ctx, route.id()?).await?.id)
    } else {
        None
    };
    let fields = milestones::Fields {
        title: form.title.map(Some),
        description: form.description,
        start_date: form.start_date.map(Some),
        due_date: form.due_date.map(Some),
        state_event: form.state_event,
    };
    let saved = if route.group {
        let (group, mut tx) =
            crate::v4::group_planning::writer(app, headers, &route.project, 15).await?;
        let row = milestones::save_in(&mut tx, Scope::Group(group.id), id, fields).await?;
        tx.commit().await.map_err(internal)?;
        row
    } else {
        milestones::save(app, headers, &path, id, fields).await?
    };
    Ok(Redirect::to(&format!(
        "/{path}/-/milestones/{}",
        saved["iid"]
    )))
}

pub(super) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Query(query): Query<Fields>,
    Form(mut form): Form<Fields>,
) -> WriteResult<Redirect> {
    form.state_event = form.state_event.or(query.state_event);
    update(&app, &headers, &route, form).await
}

pub(super) async fn transition(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Query(query): Query<Fields>,
) -> WriteResult<Redirect> {
    update(&app, &headers, &route, query).await
}

pub(super) async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Json<Value>> {
    let ctx = route.read(&app, &headers).await?;
    let m = Milestone::lookup(&app, &ctx, route.id()?).await?;
    let path = route.path();
    if route.group {
        crate::v4::group_planning::delete_milestone(
            State(app),
            headers,
            Path((route.project, m.id)),
        )
        .await?;
    } else {
        milestones::delete(State(app), headers, Path((path.clone(), m.id))).await?;
    }
    Ok(Json(
        json!({"redirect_url":format!("/{path}/-/milestones")}),
    ))
}

pub(super) async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Response> {
    let ctx = route.read(&app, &headers).await?;
    let m = Milestone::lookup(&app, &ctx, route.id()?).await?;
    let body = details::show(&app, &ctx, &m, &escape(&route.path())).await?;
    render(&app, &headers, &ctx, "milestones:show", &m.title, &body).await
}

pub(super) async fn tab(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Json<Value>> {
    let ctx = route.read(&app, &headers).await?;
    let m = Milestone::lookup(&app, &ctx, route.id()?).await?;
    let html = details::tab(
        &app,
        &ctx,
        &m,
        &escape(&route.path()),
        route.tab.as_deref().ok_or_else(missing)?,
    )
    .await?;
    Ok(Json(json!({"html":html})))
}
