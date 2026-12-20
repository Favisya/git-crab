use super::*;
use crate::v4::{boards::lists::text_color, group_planning, labels};

#[derive(sqlx::FromRow)]
struct Label {
    id: i64,
    name: String,
    description: String,
    color: String,
    group_id: Option<i64>,
    group_path: Option<String>,
    priority: Option<i32>,
    archived: bool,
}

pub(super) fn badge(name: &str, color: &str, url: &str) -> String {
    format!(
        include_str!("../../../web/planning/label_badge.html"),
        url = url,
        name = escape(name),
        color = color,
        tone = if text_color(color) == "#FFFFFF" {
            "light"
        } else {
            "dark"
        }
    )
}

impl Label {
    fn item(&self, path: &str, ctx: &Context, show_priority: bool) -> String {
        let name = escape(&self.name);
        let color = &self.color;
        let text = text_color(color);
        let dom = format!(
            "{}_label_{}",
            if self.group_path.is_some() {
                "group"
            } else {
                "project"
            },
            self.id
        );
        let actions = if ctx.permits(Permission::Write) && self.group_id == ctx.scope().group() {
            format!(
                include_str!("../../../web/planning/label_actions.html"),
                archived = self.archived,
                color = color,
                priority = if show_priority {
                    format!(
                        include_str!("../../../web/planning/label_priority.html"),
                        dom = dom,
                        id = self.id,
                        path = path,
                        icons = SPRITE
                    )
                } else {
                    String::new()
                },
                id = self.id,
                name = name,
                path = path,
                project_name = escape(ctx.name()),
                text_color = text,
            )
        } else {
            String::new()
        };
        format!(
            include_str!("../../../web/planning/label.html"),
            actions = actions,
            badge = badge(
                &self.name,
                color,
                &format!(
                    "/{path}/-/work_items?label_name%5B%5D={}",
                    encoded(&self.name)
                )
            ),
            description = labels::description_html(&self.description),
            dom = dom,
            id = self.id,
            path = path,
            query = encoded(&self.name),
            mr_label = if ctx.scope().group().is_some() {
                "labels"
            } else {
                "label_name%5B%5D"
            },
            icons = SPRITE,
            project = self
                .group_path
                .as_deref()
                .map(escape)
                .unwrap_or_else(|| project_name(ctx)),
        )
    }
}

const SORTS: &[(&str, &str, &str)] = &[
    ("name_asc", "Name", "lower(l.name)"),
    ("name_desc", "Name, descending", "lower(l.name) DESC"),
    ("created_desc", "Last created", "l.id DESC"),
    ("created_asc", "Oldest created", "l.id"),
];

pub(super) async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Query(filters): Query<Filters>,
) -> WebResult<Response> {
    let ctx = route.read(&app, &headers).await?;
    let path = escape(&route.path());
    let page = filters.paging.validate()?;
    let (sort, label, order) = SORTS
        .iter()
        .find(|s| Some(s.0) == filters.sort.as_deref())
        .unwrap_or(&SORTS[0]);
    let filter = "FROM project_labels l LEFT JOIN namespaces n ON n.id=l.group_id
        WHERE (l.project_id=$1 OR forge_project_in_group($1,l.group_id) OR
            EXISTS(SELECT FROM namespaces scope WHERE scope.id=$4 AND l.group_id=ANY(scope.traversal_ids)))
            AND l.archived=$2
        AND (strpos(lower(l.name),lower($3))>0 OR strpos(lower(l.description),lower($3))>0)";
    let mut tx = issues::snapshot(&app.db).await?;
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {filter}"))
        .bind(ctx.scope().project())
        .bind(filters.archived)
        .bind(&filters.search)
        .bind(ctx.scope().group())
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let records = sqlx::query_as::<_, Label>(&format!(
        "SELECT l.id,l.name,l.color,l.description,l.priority,l.archived,l.group_id,n.full_path AS group_path
        {filter} ORDER BY l.priority NULLS LAST,{order},l.id LIMIT $5 OFFSET $6"
    ))
    .bind(ctx.scope().project())
    .bind(filters.archived)
    .bind(&filters.search)
    .bind(ctx.scope().group())
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let empty = total == 0 && !filters.archived && filters.search.is_empty();
    let mut create = if ctx.permits(Permission::Write) {
        format!(
            r#"<a data-testid="create-new-label-button" title="New label" class="gl-button btn btn-md btn-confirm" href="/{path}/-/labels/new"><span class="gl-button-text">New label</span></a>"#
        )
    } else {
        String::new()
    };
    if empty && !route.group && !create.is_empty() {
        create.push_str(&format!(r#"<a title="Generate a default set of labels" id="generate_labels_link" class="gl-button btn btn-md btn-confirm btn-confirm-secondary" rel="nofollow" data-method="post" href="/{path}/-/labels/generate"><span class="gl-button-text">Generate a default set of labels</span></a>"#));
    }
    let mut body = format!(
        include_str!("../../../web/planning/labels_header.html"),
        path = path,
        icons = SPRITE,
        active = tab_class(!filters.archived),
        archived_class = tab_class(filters.archived),
        archived = filters.archived,
        create = if empty { "" } else { &create },
        search = escape(&filters.search),
        sort = sort,
        sort_label = label,
        sort_options = filters.sort_options(SORTS)
    );
    if empty {
        body.push_str(&format!(
            include_str!("../../../web/planning/labels_empty.html"),
            create = create
        ));
    } else if records.is_empty() {
        let message = if filters.search.is_empty() && filters.archived {
            "No archived labels"
        } else {
            "No labels with such name or description"
        };
        body.push_str(&format!(
            r#"<div class="nothing-here-block">{message}</div>"#
        ));
    } else {
        let mut priorities = String::new();
        let mut rows = String::new();
        let mut priority_count = 0;
        let group = ctx.scope().group().is_some();
        let show_priority = !group && page.number == 1 && !filters.archived;
        for record in &records {
            if record.priority.is_some() && show_priority {
                priorities.push_str(&record.item(&path, &ctx, show_priority));
                priority_count += 1;
            } else {
                rows.push_str(&record.item(&path, &ctx, show_priority));
            }
        }
        let top = if !show_priority {
            String::new()
        } else {
            let empty = format!(
                include_str!("../../../web/planning/labels_prioritized_empty.html"),
                hidden = if priorities.is_empty() { "" } else { "hidden" }
            );
            format!(
                include_str!("../../../web/planning/labels_prioritized.html"),
                icons = SPRITE,
                path = path,
                sortable = if ctx.permits(Permission::Write) {
                    r#" data-sortable="""#
                } else {
                    ""
                },
                priorities = priorities,
                empty = empty,
                priority_count = priority_count
            )
        };
        body.push_str(&format!(
            include_str!("../../../web/planning/labels_list.html"),
            icons = SPRITE,
            intro = if !filters.search.is_empty() || !ctx.permits(Permission::Write) {
                ""
            } else if filters.archived {
                "Archived labels are not available for use. Unarchive a label you want to use, or delete a label you want to permanently remove."
            } else if group {
                "Labels can be applied to issues and merge requests."
            } else {
                "Labels can be applied to issues and merge requests. Star a label to make it a priority label."
            },
            top = top,
            title = if show_priority { "Other labels" } else { "Labels" },
            rows = rows,
            count = total - priority_count,
            pagination = filters.pagination(&page, total)
        ));
    }
    render(&app, &headers, &ctx, "labels:index", "Labels", &body).await
}

pub(super) async fn form(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Response> {
    let ctx = route.read(&app, &headers).await?;
    if !ctx.permits(Permission::Write) {
        return Err(missing());
    }
    let path = escape(&route.path());
    let mut action = format!("/{path}/-/labels");
    let (page, heading, title, color, description, delete) = if route.item.is_some() {
        let id = route.id()?;
        let (name, color, description): (String, String, String) = sqlx::query_as(
            "SELECT name,color,description FROM project_labels WHERE (project_id=$1 OR group_id=$3) AND id=$2",
        )
        .bind(ctx.scope().project())
        .bind(id).bind(ctx.scope().group())
        .fetch_optional(&app.db)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
        action.push_str(&format!("/{id}"));
        let title = escape(&name);
        let delete = format!(
            include_str!("../../../web/planning/delete_label.html"),
            title = title,
            project_name = escape(ctx.name()),
            action = action
        );
        (
            "labels:edit",
            "Edit label",
            title,
            color,
            escape(&description),
            delete,
        )
    } else {
        (
            "labels:new",
            "New label",
            String::new(),
            "#6699cc".into(),
            String::new(),
            String::new(),
        )
    };
    let edit = route.item.is_some();
    let body = format!(
        include_str!("../../../web/planning/label_form.html"),
        path = path,
        heading = heading,
        form_id = if edit { "edit_label" } else { "new_label" },
        action = action,
        method = if edit { PATCH } else { "" },
        title = title,
        color = color,
        description = description,
        delete = delete,
        submit = if edit { "Save changes" } else { "Create label" }
    );
    render(&app, &headers, &ctx, page, heading, &body).await
}

#[derive(Deserialize)]
pub(super) struct Fields {
    #[serde(rename = "_method")]
    method: Option<String>,
    #[serde(default, rename = "label[title]")]
    name: String,
    #[serde(default, rename = "label[color]")]
    color: String,
    #[serde(default, rename = "label[description]")]
    description: String,
}

pub(super) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Form(fields): Form<Fields>,
) -> WebResult<Redirect> {
    let path = route.path();
    if fields.method.as_deref() == Some("delete") {
        remove(State(app), headers, Path(route)).await?;
        return Ok(Redirect::to(&format!("/{path}/-/labels")));
    }
    let id = route.item.as_ref().map(|_| route.id()).transpose()?;
    if route.group {
        group_planning::save_label(
            &app,
            &headers,
            &route.project,
            id.as_ref().map(i64::to_string).as_deref(),
            group_planning::LabelFields {
                name: Some(fields.name),
                new_name: None,
                color: Some(fields.color),
                description: Some(fields.description),
                archived: None,
            },
        )
        .await?;
    } else {
        labels::save_form(
            &app,
            &headers,
            &path,
            id,
            fields.name,
            fields.color,
            fields.description,
        )
        .await?;
    }
    Ok(Redirect::to(&format!("/{path}/-/labels")))
}

pub(super) async fn remove(
    app: State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<StatusCode> {
    let value = route.item.as_deref().ok_or_else(missing)?;
    let id = value
        .strip_suffix(".js")
        .unwrap_or(value)
        .parse::<i64>()
        .map_err(|_| missing())?;
    if route.group {
        group_planning::delete_label(app, headers, Path((route.project, id.to_string()))).await
    } else {
        labels::delete(app, headers, Path((route.path(), id.to_string()))).await
    }
}

// GitLab FOSS lib/gitlab/issues_labels.rb. Skip inherited and existing labels.
pub(super) async fn generate(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<Redirect> {
    let (project, mut tx) = labels::writer(&app, &headers, &route.path()).await?;
    sqlx::query(
        "INSERT INTO project_labels(project_id,name,color)
        SELECT $1,d.name,d.color FROM (VALUES
            ('bug','#d9534f'),('critical','#d9534f'),('confirmed','#d9534f'),
            ('documentation','#f0ad4e'),('support','#f0ad4e'),('discussion','#428bca'),
            ('suggestion','#428bca'),('enhancement','#5cb85c')) AS d(name,color)
        WHERE NOT EXISTS (SELECT FROM project_labels l WHERE l.name=d.name
            AND forge_planning_scope($1,l.project_id,l.group_id))
        ON CONFLICT(project_id,name) DO NOTHING",
    )
    .bind(project)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Redirect::to(&format!("/{}/-/labels", route.path())))
}

#[derive(Deserialize)]
pub(super) struct Priorities {
    label_ids: Vec<i64>,
}

pub(super) async fn prioritize(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
    Json(input): Json<Priorities>,
) -> WebResult<StatusCode> {
    if input.label_ids.len() > 100 {
        return Err(bad_request("Too many labels"));
    }
    let (project, mut tx) = labels::writer(&app, &headers, &route.path()).await?;
    let updated = sqlx::query(
        "UPDATE project_labels l SET priority=s.pos::integer
        FROM unnest($1::bigint[]) WITH ORDINALITY AS s(id,pos)
        WHERE l.project_id=$2 AND l.id=s.id",
    )
    .bind(&input.label_ids)
    .bind(project)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if updated.rows_affected() != input.label_ids.len() as u64 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn deprioritize(
    State(app): State<App>,
    headers: HeaderMap,
    Path(route): Path<Route>,
) -> WebResult<StatusCode> {
    let id = route.id()?;
    let (project, mut tx) = labels::writer(&app, &headers, &route.path()).await?;
    let updated =
        sqlx::query("UPDATE project_labels SET priority=NULL WHERE project_id=$1 AND id=$2")
            .bind(project)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    if updated.rows_affected() != 1 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
