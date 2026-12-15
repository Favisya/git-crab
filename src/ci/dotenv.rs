use crate::{
    App,
    access::{WebResult, internal},
    ci::{secrets::Scope, valid_variable_key},
    v4::bad_request,
};
use flate2::bufread::GzDecoder;
use futures_util::TryStreamExt;
use sqlx::PgConnection;
use std::{borrow::Cow, collections::BTreeMap, io::Read};
use uuid::Uuid;

pub(crate) const MAX_BYTES: usize = 5120;
const MAX_EXPANDED_BYTES: usize = 16 * 1024 * 1024;
const MAX_VARIABLES: usize = 20;

pub(crate) fn parse(data: &[u8]) -> WebResult<BTreeMap<String, String>> {
    if data.len() >= MAX_BYTES {
        return Err(bad_request(
            "Dotenv Artifact Too Big. Maximum Allowable Size: 5120",
        ));
    }
    parse_members(data, MAX_EXPANDED_BYTES)
}

fn parse_members(mut data: &[u8], mut remaining: usize) -> WebResult<BTreeMap<String, String>> {
    let invalid = || bad_request("Invalid dotenv format");
    let mut variables = BTreeMap::new();
    loop {
        let mut expanded = Vec::new();
        let mut decoder = GzDecoder::new(data);
        decoder
            .by_ref()
            .take((remaining + 1) as u64)
            .read_to_end(&mut expanded)
            .map_err(|_| invalid())?;
        remaining = remaining.checked_sub(expanded.len()).ok_or_else(invalid)?;
        // Runner can pack several files. Each member has its own encoding and line boundaries.
        parse_member(&expanded, &mut variables)?;
        data = decoder.into_inner();
        if data.is_empty() {
            break;
        }
    }
    if variables.len() > MAX_VARIABLES {
        return Err(bad_request(
            "Dotenv files cannot have more than 20 variables",
        ));
    }
    Ok(variables)
}

fn parse_member(expanded: &[u8], variables: &mut BTreeMap<String, String>) -> WebResult<()> {
    let invalid = || bad_request("Invalid dotenv format");
    let text = if let Some((bytes, little)) = expanded
        .strip_prefix(b"\xff\xfe")
        .map(|bytes| (bytes, true))
        .or_else(|| {
            expanded
                .strip_prefix(b"\xfe\xff")
                .map(|bytes| (bytes, false))
        }) {
        let chunks = bytes.chunks_exact(2);
        if !chunks.remainder().is_empty() {
            return Err(invalid());
        }
        let units: Vec<_> = chunks
            .map(|chunk| {
                let pair = [chunk[0], chunk[1]];
                if little {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        Cow::Owned(String::from_utf16_lossy(&units))
    } else {
        String::from_utf8_lossy(expanded.strip_prefix(b"\xef\xbb\xbf").unwrap_or(expanded))
    };
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        let key = key.trim();
        let value = value.trim();
        if !valid_variable_key(key) || value.contains('\0') {
            return Err(invalid());
        }
        variables.insert(key.to_owned(), value.to_owned());
    }
    Ok(())
}

pub(crate) async fn dependency_values(
    app: &App,
    db: &mut PgConnection,
    job: i64,
    project: Uuid,
) -> WebResult<BTreeMap<String, String>> {
    let mut reports = sqlx::query_as::<_, (i64, Vec<u8>)>(
        "SELECT producer.id,report.encrypted_variables
         FROM (
             SELECT producer FROM ci_job_local_dependencies WHERE consumer=$1
             UNION
             SELECT producer FROM ci_job_cross_artifact_sources WHERE consumer=$1
         ) source
         JOIN ci_job_dotenv_reports report ON report.job_id=source.producer
         JOIN ci_jobs producer ON producer.id=source.producer
         JOIN ci_pipelines pipeline ON pipeline.id=producer.pipeline_id
         WHERE pipeline.project_id=$2
           AND (report.expires_at<=statement_timestamp() AND producer.finished_at IS NOT NULL
                AND forge_ci_artifacts_released(pipeline.id)) IS NOT TRUE
         ORDER BY producer.stage_index,producer.id",
    )
    .bind(job)
    .bind(project)
    .fetch(db);
    let mut values = BTreeMap::new();
    while let Some((producer, encrypted)) = reports.try_next().await.map_err(internal)? {
        let plain = app
            .ci_key
            .open(project, "", Scope::JobDotenv(producer), &encrypted)
            .map_err(internal)?;
        let report: BTreeMap<String, String> = serde_json::from_str(&plain).map_err(internal)?;
        values.extend(report);
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut writer = GzEncoder::new(Vec::new(), Compression::default());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn parses_reports_and_rejects_bad_formats() {
        let data = gzip(b"\xef\xbb\xbfKEY=wrong\n KEY = one=two \r\nNEXT=\"keep quotes\"\n");
        let parsed = parse(&data).map_err(|error| error.1).unwrap();
        assert_eq!(parsed["KEY"], "one=two");
        assert_eq!(parsed["NEXT"], "\"keep quotes\"");
        let utf16 = [
            b"\xff\xfe".as_slice(),
            &"WINDOWS=ok"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        ]
        .concat();
        let decoded = parse(&gzip(&utf16)).map_err(|error| error.1).unwrap();
        assert_eq!(decoded["WINDOWS"], "ok");
        assert!(parse(&gzip(b"A=1\n\nB=2")).is_err());
        assert!(parse(&gzip(b"INVALID KEY=1")).is_err());
        assert!(parse(b"not gzip").is_err());
        assert!(parse(&[0_u8; MAX_BYTES]).is_err());
        let too_many = (0..=MAX_VARIABLES)
            .map(|id| format!("K{id}=1\n"))
            .collect::<String>();
        assert!(parse(&gzip(too_many.as_bytes())).is_err());
    }

    #[test]
    fn preserves_member_boundaries_and_caps_total_expansion() {
        let first = b"A=one";
        let second = b"\xef\xbb\xbfB=two\nA=last";
        let data = [gzip(first), gzip(second)].concat();
        let parsed = parse(&data).map_err(|error| error.1).unwrap();
        assert_eq!(parsed["A"], "last");
        assert_eq!(parsed["B"], "two");
        assert!(parse_members(&data, first.len() + second.len()).is_ok());
        assert!(parse_members(&data, first.len() + second.len() - 1).is_err());
    }
}
