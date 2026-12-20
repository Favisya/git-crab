//! CE package and container registry catalog pagination.
use async_graphql::{
    Error, Result, SimpleObject,
    connection::{Connection, CursorType, Edge, OpaqueCursor},
};
#[derive(SimpleObject)]
pub(in crate::v4) struct CatalogCount {
    count: i64,
}

pub(in crate::v4) type Rows<T> = Connection<OpaqueCursor<i64>, T, CatalogCount>;

pub(in crate::v4) struct Window {
    pub(in crate::v4) offset: i64,
    pub(in crate::v4) limit: i64,
}
impl Window {
    pub(in crate::v4) fn new(
        first: Option<i32>,
        last: Option<i32>,
        after: Option<String>,
        before: Option<String>,
    ) -> Result<Self> {
        let limit = i64::from(first.or(last).unwrap_or(20));
        if !(1..=100).contains(&limit) || (first.is_some() && last.is_some()) {
            return Err(Error::new("Invalid page size"));
        }
        let offset = if let Some(cursor) = after {
            OpaqueCursor::<i64>::decode_cursor(&cursor)?.0
        } else if let Some(cursor) = before {
            OpaqueCursor::<i64>::decode_cursor(&cursor)?
                .0
                .saturating_sub(limit + 1)
                .max(0)
        } else {
            0
        };
        if offset < 0 {
            return Err(Error::new("Invalid cursor"));
        }
        Ok(Self { offset, limit })
    }
    pub(in crate::v4) fn results<T>(
        &self,
        total: i64,
        nodes: impl IntoIterator<Item = T>,
    ) -> Connection<OpaqueCursor<i64>, T, CatalogCount>
    where
        T: async_graphql::OutputType,
    {
        let mut page = Connection::with_additional_fields(
            self.offset > 0,
            self.offset.saturating_add(self.limit) < total,
            CatalogCount { count: total },
        );
        page.edges.extend(
            nodes
                .into_iter()
                .enumerate()
                .map(|(i, node)| Edge::new(OpaqueCursor(self.offset + i as i64 + 1), node)),
        );
        page
    }
}
