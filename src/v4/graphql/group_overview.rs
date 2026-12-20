//! Group fields selected by the GitLab CE group overview.
use super::{ProjectObject, boards::GroupObject};
use async_graphql::{Enum, ID, Interface, SimpleObject, connection::PageInfo};

#[derive(Interface)]
#[expect(
    clippy::duplicated_attributes,
    reason = "GraphQL fields share return types"
)]
#[graphql(
    name = "GroupInterface",
    field(name = "id", ty = "ID"),
    field(name = "fullName", method = "full_name", ty = "&str"),
    field(name = "fullPath", method = "full_path", ty = "&str"),
    field(name = "name", ty = "&str"),
    field(name = "webUrl", method = "web_url", ty = "String"),
    field(name = "avatarUrl", method = "avatar_url", ty = "Option<&str>"),
    field(
        name = "userPermissions",
        method = "user_permissions",
        ty = "GroupPermissions"
    )
)]
#[allow(dead_code)]
pub(super) enum GroupInterface {
    Group(GroupObject),
}

#[derive(SimpleObject)]
pub(super) struct GroupPermissions {
    pub(super) archive_group: bool,
    pub(super) can_leave: bool,
    pub(super) change_group: bool,
    pub(super) remove_group: bool,
    pub(super) view_edit_page: bool,
}

#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupSort {
    NameAsc,
    NameDesc,
    CreatedAtAsc,
    CreatedAtDesc,
    UpdatedAtAsc,
    UpdatedAtDesc,
}

// GitCrab currently grants access through membership, not group sharing.
// Return empty share connections independently of inherited memberships.
#[derive(SimpleObject)]
pub(super) struct SharedGroups {
    pub(super) nodes: Vec<GroupObject>,
    pub(super) count: i32,
    pub(super) page_info: PageInfo,
}

#[derive(SimpleObject)]
pub(super) struct SharedProjects {
    pub(super) nodes: Vec<ProjectObject>,
    pub(super) count: i32,
    pub(super) page_info: PageInfo,
}
pub(super) fn empty_page() -> PageInfo {
    PageInfo {
        has_previous_page: false,
        has_next_page: false,
        start_cursor: None,
        end_cursor: None,
    }
}
