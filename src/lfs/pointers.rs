use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek},
    path::Path,
    process::{Child, Command, Stdio},
};

pub(crate) fn pointer(bytes: &[u8]) -> Option<(&str, u64)> {
    let mut lines = std::str::from_utf8(bytes).ok()?.lines();
    match lines.next()? {
        "version https://git-lfs.github.com/spec/v1"
        | "version https://hawser.github.com/spec/v1" => {}
        _ => return None,
    }
    let mut oid = None;
    let mut size = None;
    for line in lines {
        if let Some(id) = line.strip_prefix("oid sha256:") {
            if !super::valid_oid(id) || oid.replace(id).is_some() {
                return None;
            }
        } else if let Some(value) = line.strip_prefix("size ") {
            if !value.bytes().all(|b| b.is_ascii_digit())
                || size.replace(value.parse().ok()?).is_some()
            {
                return None;
            }
        } else if !line.starts_with("ext-") {
            return None;
        }
    }
    Some((oid?, size?))
}

// On a rejected push the downstream reader can stop before either Git command
// has drained its output. Close and reap both processes when leaving the hook.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn check(root: &Path, mut tips: File) -> Result<()> {
    if tips.stream_position()? == 0 {
        return Ok(());
    }
    tips.rewind()?;
    // Retain Git's quarantine environment in pre-receive. Input contains only
    // the object IDs validated by the enclosing receive hook.
    scan(root, Some(tips)).map(|_| ())
}

pub(super) fn scan(root: &Path, tips: Option<File>) -> Result<u64> {
    visit(root, tips, |oid, length| {
        let path = super::object_path(root, oid);
        let stored = match std::fs::metadata(path) {
            Ok(meta) => meta.is_file() && meta.len() == length,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => return Err(err.into()),
        };
        ensure!(
            stored,
            "missing LFS object {oid} ({length} bytes); upload it with git lfs push --all"
        );
        Ok(())
    })
}

pub(crate) fn visit(
    root: &Path,
    tips: Option<File>,
    mut visit: impl FnMut(&str, u64) -> Result<()>,
) -> Result<u64> {
    let git = || {
        if tips.is_some() {
            Command::new("git")
        } else {
            crate::projects::git().into_std()
        }
    };
    let mut command = git();
    let mut cat_file = git();
    command.current_dir(root).args([
        "rev-list",
        "--objects",
        "--no-object-names",
        "--filter=object:type=blob",
        "--filter=blob:limit=1025",
        "--filter-provided-objects",
    ]);
    if let Some(tips) = tips {
        command.args(["--not", "--all", "--stdin"]).stdin(tips);
    } else {
        command.arg("--all").stdin(Stdio::null());
    }
    let mut walk = Process(command.stdout(Stdio::piped()).spawn()?);
    let output = walk.0.stdout.take().context("missing object walk")?;
    let mut read = Process(
        cat_file
            .current_dir(root)
            .args(["cat-file", "--batch"])
            .stdin(output)
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut blobs = BufReader::new(read.0.stdout.take().context("missing object contents")?);
    let mut count = 0;
    let mut header = String::new();
    let mut bytes = [0u8; 1025];
    loop {
        header.clear();
        if blobs.read_line(&mut header)? == 0 {
            break;
        }
        let mut fields = header.split_whitespace();
        let _id = fields.next().context("missing git object id")?;
        ensure!(
            fields.next() == Some("blob"),
            "unexpected object type during LFS check"
        );
        let len: usize = fields.next().context("missing blob size")?.parse()?;
        ensure!(
            len <= 1024 && fields.next().is_none(),
            "unexpected Git blob record"
        );
        blobs.read_exact(&mut bytes[..=len])?;
        ensure!(bytes[len] == b'\n', "invalid git batch delimiter");
        if let Some((oid, length)) = pointer(&bytes[..len]) {
            count += 1;
            visit(oid, length)?;
        }
    }
    ensure!(
        read.0.wait()?.success() && walk.0.wait()?.success(),
        "failed to verify incoming LFS pointers"
    );
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_pointer_and_plain_text() {
        let id = "8".repeat(64);
        let valid = format!(
            "version https://git-lfs.github.com/spec/v1\next-0-example sha256:{id}\noid sha256:{id}\nsize 42\n"
        );
        assert_eq!(pointer(valid.as_bytes()), Some((id.as_str(), 42)));
        assert!(pointer(format!("{valid}\nExample").as_bytes()).is_none());
        assert!(pointer(valid.replace("size 42", "size -1").as_bytes()).is_none());
    }
}
