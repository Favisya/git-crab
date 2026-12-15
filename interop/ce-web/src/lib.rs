use std::ffi::c_int;

const STATUS_FIELDS: [&str; 6] = [
    "emoji",
    "message",
    "availability",
    "clear_status_at",
    "message_html",
    "cached_markdown_version",
];
const USER_ACTIVE: &str = "EXISTS (SELECT FROM users WHERE id=$1 AND state='active')";
type Write = extern "C" fn(*const u8, usize) -> c_int;

fn status_fields(mask: u32) -> Option<Vec<&'static str>> {
    (mask < 1 << STATUS_FIELDS.len()).then(|| {
        STATUS_FIELDS
            .into_iter()
            .enumerate()
            .filter_map(|(index, name)| (mask & (1 << index) != 0).then_some(name))
            .collect()
    })
}

fn insert(mask: u32) -> Option<String> {
    let columns = status_fields(mask)?;
    let names = std::iter::once("user_id")
        .chain(columns.iter().copied())
        .collect::<Vec<_>>()
        .join(", ");
    let binds = (1..=1 + columns.len())
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "INSERT INTO user_statuses ({names}) SELECT {binds} WHERE {USER_ACTIVE} RETURNING user_id"
    ))
}

fn update(mask: u32) -> Option<String> {
    let columns = status_fields(mask)?;
    if columns.is_empty() {
        return None;
    }
    let assignments = columns
        .into_iter()
        .enumerate()
        .map(|(index, name)| format!("{name}=${}", index + 2))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "UPDATE user_statuses SET {assignments} WHERE user_id=$1 AND {USER_ACTIVE}"
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_insert_ce_user_status(mask: u32, writer: Option<Write>) -> c_int {
    let (Some(query), Some(writer)) = (insert(mask), writer) else {
        return -2;
    };
    writer(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_ce_user_status(mask: u32, writer: Option<Write>) -> c_int {
    let (Some(query), Some(writer)) = (update(mask), writer) else {
        return -2;
    };
    writer(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_ce_user_status(mask: u32, writer: Option<Write>) -> c_int {
    let Some(writer) = writer.filter(|_| mask == 0) else {
        return -2;
    };
    let query = format!("DELETE FROM user_statuses WHERE user_id=$1 AND {USER_ACTIVE}");
    writer(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_ce_profile_ssh_key(mask: u32, writer: Option<Write>) -> c_int {
    let Some(writer) = writer.filter(|_| mask == 0) else {
        return -2;
    };
    let query = format!(
        "DELETE FROM keys WHERE user_id=$1 AND id=$2 AND usage_type=1 AND (type IS NULL OR type='Key') AND {USER_ACTIVE}"
    );
    writer(query.as_ptr(), query.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_user_id_first_with_arbitrary_profile_fields() {
        assert_eq!(
            insert(0b000101).unwrap(),
            format!(
                "INSERT INTO user_statuses (user_id, emoji, availability) SELECT $1, $2, $3 WHERE {USER_ACTIVE} RETURNING user_id"
            )
        );
        assert_eq!(
            update(0b001010).unwrap(),
            format!(
                "UPDATE user_statuses SET message=$2, clear_status_at=$3 WHERE user_id=$1 AND {USER_ACTIVE}"
            )
        );
        assert!(insert(1 << STATUS_FIELDS.len()).is_none());
        assert!(update(0).is_none());
    }

    #[test]
    fn ssh_key_deletion_requires_an_active_owner_and_a_regular_authentication_key() {
        extern "C" fn check_sql(sql: *const u8, len: usize) -> c_int {
            let sql = unsafe { std::slice::from_raw_parts(sql, len) };
            let expected = "DELETE FROM keys WHERE user_id=$1 AND id=$2 AND usage_type=1 AND (type IS NULL OR type='Key') AND EXISTS (SELECT FROM users WHERE id=$1 AND state='active')";
            c_int::from(sql == expected.as_bytes())
        }

        assert_eq!(forge_delete_ce_profile_ssh_key(0, Some(check_sql)), 1);
        assert_eq!(forge_delete_ce_profile_ssh_key(1, Some(check_sql)), -2);
        assert_eq!(forge_delete_ce_profile_ssh_key(0, None), -2);
    }
}
