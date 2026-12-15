use async_graphql::{Enum, ID, SimpleObject};

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "TodoStateEnum")]
pub(in crate::v4::graphql) enum TodoState {
    #[graphql(name = "pending")]
    Pending,
    #[graphql(name = "done")]
    Done,
}

#[derive(SimpleObject)]
struct Todo {
    id: ID,
    state: TodoState,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct TodoConnection {
    nodes: Vec<Todo>,
}

impl TodoConnection {
    pub(in crate::v4::graphql) fn new(rows: Vec<(i64, bool)>) -> Self {
        Self {
            nodes: rows
                .into_iter()
                .map(|(id, done)| Todo {
                    id: ID(format!("gid://gitlab/Todo/{id}")),
                    state: if done {
                        TodoState::Done
                    } else {
                        TodoState::Pending
                    },
                })
                .collect(),
        }
    }
}
