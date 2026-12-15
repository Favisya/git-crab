use crate::{
    access::{WebError, WebResult, internal},
    repository::LIST_LIMIT,
};
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use std::io::{self, Write};

pub(super) fn limit() -> WebError {
    WebError(
        StatusCode::PAYLOAD_TOO_LARGE,
        "JSON response exceeds 8 MiB; reduce per_page",
    )
}

#[derive(Default)]
struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > LIST_LIMIT as usize - self.0.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn response(value: &impl Serialize) -> WebResult<Response> {
    let mut buffer = Buffer::default();
    serde_json::to_writer(&mut buffer, value).map_err(|err| {
        if err.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            limit()
        } else {
            internal(err)
        }
    })?;
    Ok(([(header::CONTENT_TYPE, "application/json")], buffer.0).into_response())
}
