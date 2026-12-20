//! Pending invitations are visible only to the same managers as the REST API.
use super::{Filters, Source, access_level};
use crate::access::{WebResult, internal};
use crate::v4::bad_request;
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;

#[derive(sqlx::FromRow)]
struct Invite {
    id: i64,
    invite_email: String,
    access_level: i32,
    created_at: DateTime<Utc>,
    expires_at: Option<NaiveDate>,
    total: i64,
}

pub(super) async fn list(
    conn: &mut PgConnection,
    s: &Source,
    filters: &Filters,
) -> WebResult<Value> {
    let page = filters.invited_members_page.unwrap_or(1);
    if page == 0 {
        return Err(bad_request("Invalid invitation page"));
    }
    let size = 50_i64;
    let group = s.project.is_none().then_some(s.id);
    let invites: Vec<Invite> = sqlx::query_as(
        "SELECT id,invite_email,access_level,created_at,expires_at,count(*) OVER () AS total
         FROM membership_invitations
         WHERE group_id IS NOT DISTINCT FROM $1 AND project_id IS NOT DISTINCT FROM $2
           AND forge_membership_active(expires_at) AND strpos(lower(invite_email),lower($3))>0
         ORDER BY created_at DESC,id DESC LIMIT $4 OFFSET $5",
    )
    .bind(group)
    .bind(s.project)
    .bind(&filters.search_invited)
    .bind(size)
    .bind(i64::from(page - 1) * size)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    let total = invites.first().map_or(0, |i| i.total);
    let members=invites.into_iter().map(|invite|json!({
        "id":invite.id,"created_at":invite.created_at,"expires_at":invite.expires_at,
        "type":if group.is_some(){"GroupMember"}else{"ProjectMember"},
        "invite":{"email":invite.invite_email,"can_resend":false},
        "source":{"id":s.id,"full_name":s.full_name,"web_url":s.url()},
        "access_level":access_level(invite.access_level),"valid_roles":s.roles(0),
        "custom_roles":[],"can_update":true,"can_remove":true,"is_direct_member":true,"state":0
    })).collect::<Vec<_>>();
    Ok(
        json!({"members":members,"member_path":s.member_path().replace(":id","invite-:id"),
        "pagination":{"total_items":total,"per_page":size,"current_page":page,"param_name":"invited_members_page","params":{}}}),
    )
}
