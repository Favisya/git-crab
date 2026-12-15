use prost::Message;

// Wire subset of Gitaly 19.6.2, commit 06829471c06c8f5b21eb29d8d4d034381d38a9ce.
#[derive(Message)]
pub struct FindCommitRequest {
    #[prost(message, optional, tag = "1")]
    pub repository: Option<Repository>,
    #[prost(bytes, tag = "2")]
    pub revision: Vec<u8>,
    #[prost(bool, tag = "3")]
    pub trailers: bool,
}

#[derive(Clone, Message)]
pub struct Repository {
    #[prost(string, tag = "2")]
    pub storage_name: String,
    #[prost(string, tag = "3")]
    pub relative_path: String,
    #[prost(string, tag = "4")]
    pub object_directory: String,
    #[prost(string, repeated, tag = "5")]
    pub alternate_object_directories: Vec<String>,
    #[prost(string, tag = "6")]
    pub gl_repository: String,
    #[prost(string, tag = "8")]
    pub gl_project_path: String,
}

#[derive(Message)]
pub struct FindCommitResponse {
    #[prost(message, optional, tag = "1")]
    pub commit: Option<Commit>,
}

#[derive(Message)]
pub struct CommitStatsRequest {
    #[prost(message, optional, tag = "1")]
    pub repository: Option<Repository>,
    #[prost(bytes, tag = "2")]
    pub revision: Vec<u8>,
}

#[derive(Message)]
pub struct CommitStatsResponse {
    #[prost(string, tag = "1")]
    pub oid: String,
    #[prost(int32, tag = "2")]
    pub additions: i32,
    #[prost(int32, tag = "3")]
    pub deletions: i32,
    #[prost(int32, tag = "4")]
    pub files: i32,
}

#[derive(Message)]
pub struct FindCommitsRequest {
    #[prost(message, optional, tag = "1")]
    pub repository: Option<Repository>,
    #[prost(bytes, tag = "2")]
    pub revision: Vec<u8>,
    #[prost(int32, tag = "3")]
    pub limit: i32,
    #[prost(int32, tag = "4")]
    pub offset: i32,
    #[prost(bytes, repeated, tag = "5")]
    pub paths: Vec<Vec<u8>>,
    #[prost(bool, tag = "6")]
    pub follow: bool,
    #[prost(bool, tag = "7")]
    pub skip_merges: bool,
    #[prost(message, optional, tag = "9")]
    pub after: Option<Timestamp>,
    #[prost(message, optional, tag = "10")]
    pub before: Option<Timestamp>,
    #[prost(bool, tag = "11")]
    pub all: bool,
    #[prost(bool, tag = "12")]
    pub first_parent: bool,
    #[prost(bytes, tag = "13")]
    pub author: Vec<u8>,
    #[prost(int32, tag = "14")]
    pub order: i32,
    #[prost(message, optional, tag = "15")]
    pub global_options: Option<GlobalOptions>,
    #[prost(bool, tag = "16")]
    pub trailers: bool,
    #[prost(bool, tag = "17")]
    pub include_shortstat: bool,
    #[prost(bytes, repeated, tag = "18")]
    pub include_referenced_by: Vec<Vec<u8>>,
    #[prost(string, tag = "19")]
    pub message_regex: String,
}

#[derive(Message)]
pub struct GlobalOptions {
    #[prost(bool, tag = "1")]
    pub literal_pathspecs: bool,
}

#[derive(Message)]
pub struct FindCommitsResponse {
    #[prost(message, repeated, tag = "1")]
    pub commits: Vec<Commit>,
}

#[derive(Message)]
pub struct ListCommitsRequest {
    #[prost(message, optional, tag = "1")]
    pub repository: Option<Repository>,
    #[prost(string, repeated, tag = "2")]
    pub revisions: Vec<String>,
    #[prost(message, optional, tag = "3")]
    pub pagination_params: Option<PaginationParameter>,
    #[prost(int32, tag = "4")]
    pub order: i32,
    #[prost(uint32, tag = "5")]
    pub max_parents: u32,
    #[prost(bool, tag = "6")]
    pub disable_walk: bool,
    #[prost(bool, tag = "7")]
    pub first_parent: bool,
    #[prost(message, optional, tag = "8")]
    pub after: Option<Timestamp>,
    #[prost(message, optional, tag = "9")]
    pub before: Option<Timestamp>,
    #[prost(bytes, tag = "10")]
    pub author: Vec<u8>,
    #[prost(bool, tag = "11")]
    pub reverse: bool,
    #[prost(bool, tag = "12")]
    pub ignore_case: bool,
    #[prost(bytes, repeated, tag = "13")]
    pub commit_message_patterns: Vec<Vec<u8>>,
    #[prost(uint32, tag = "14")]
    pub skip: u32,
    #[prost(bytes, repeated, tag = "15")]
    pub paths: Vec<Vec<u8>>,
    #[prost(message, optional, tag = "16")]
    pub global_options: Option<GlobalOptions>,
    #[prost(bool, tag = "17")]
    pub trailers: bool,
    #[prost(bool, tag = "18")]
    pub follow: bool,
}

#[derive(Message)]
pub struct PaginationParameter {
    #[prost(string, tag = "1")]
    pub page_token: String,
    #[prost(int32, tag = "2")]
    pub limit: i32,
}

#[derive(Message)]
pub struct ListCommitsResponse {
    #[prost(message, repeated, tag = "1")]
    pub commits: Vec<Commit>,
    #[prost(message, optional, tag = "2")]
    pub pagination_cursor: Option<PaginationCursor>,
}

#[derive(Message)]
pub struct PaginationCursor {
    #[prost(string, tag = "1")]
    pub next_cursor: String,
}

#[derive(Message)]
pub struct Commit {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(bytes, tag = "2")]
    pub subject: Vec<u8>,
    #[prost(bytes, tag = "3")]
    pub body: Vec<u8>,
    #[prost(message, optional, tag = "4")]
    pub author: Option<CommitAuthor>,
    #[prost(message, optional, tag = "5")]
    pub committer: Option<CommitAuthor>,
    #[prost(string, repeated, tag = "6")]
    pub parent_ids: Vec<String>,
    #[prost(int64, tag = "7")]
    pub body_size: i64,
    #[prost(string, tag = "9")]
    pub tree_id: String,
    #[prost(string, tag = "13")]
    pub encoding: String,
}

#[derive(Message)]
pub struct CommitAuthor {
    #[prost(bytes, tag = "1")]
    pub name: Vec<u8>,
    #[prost(bytes, tag = "2")]
    pub email: Vec<u8>,
    #[prost(message, optional, tag = "3")]
    pub date: Option<Timestamp>,
    #[prost(bytes, tag = "4")]
    pub timezone: Vec<u8>,
}

#[derive(Clone, Copy, Message)]
pub struct Timestamp {
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}
