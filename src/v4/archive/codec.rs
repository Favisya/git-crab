use super::Format;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Timelike, Utc};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};
use tar::Header;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

// The codec is a separate child so a disconnected download drops both Git and compression,
// including a filter currently reading a large LFS file. Neither process needs database access.
pub(crate) fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let format = args
        .next()
        .and_then(|s| s.to_str().and_then(Format::parse))
        .context("invalid archive format")?;
    let policy = args.next().context("missing object mode")?;
    ensure!(
        policy == "objects" || policy == "pointers",
        "invalid object mode"
    );
    let path = args.next().context("missing repository")?;
    let sha = args
        .next()
        .and_then(|v| v.into_string().ok())
        .context("missing revision")?;
    let root = (policy == "objects").then(|| Path::new(&path));
    let input = BufReader::new(io::stdin().lock());
    let out = BufWriter::new(io::stdout().lock());
    match format {
        Format::Tar => tar_stream(input, out, root)?,
        Format::Gzip => {
            let mut gzip = flate2::write::GzEncoder::new(out, flate2::Compression::fast());
            tar_stream(input, &mut gzip, root)?;
            gzip.finish()?.flush()?;
        }
        Format::Bzip2 => {
            let mut bz = bzip2::write::BzEncoder::new(out, bzip2::Compression::fast());
            tar_stream(input, &mut bz, root)?;
            bz.finish()?.flush()?;
        }
        Format::Zip => zip_stream(input, out, root, &sha)?,
    }
    Ok(())
}
fn lfs(root: &Path, bytes: &[u8]) -> Result<Option<(File, u64)>> {
    let Some((oid, size)) = crate::lfs::pointers::pointer(bytes) else {
        return Ok(None);
    };
    let file =
        File::open(crate::lfs::object_path(root, oid)).context("missing release LFS object")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == size,
        "LFS object size mismatch"
    );
    Ok(Some((file, size)))
}
fn exact(input: &mut impl Read, out: &mut impl Write, size: u64) -> Result<()> {
    ensure!(
        io::copy(&mut input.take(size), out)? == size,
        "incomplete archive payload"
    );
    Ok(())
}
fn padding(size: u64) -> u64 {
    (512 - size % 512) % 512
}
fn tar_stream(mut input: impl Read, mut out: impl Write, root: Option<&Path>) -> Result<()> {
    // Keep Git's pax records, timestamps, arbitrary path bytes and embedded commit SHA intact.
    let mut raw = [0_u8; 512];
    loop {
        input.read_exact(&mut raw)?;
        if raw.iter().all(|b| *b == 0) {
            out.write_all(&raw)?;
            io::copy(&mut input, &mut out)?;
            out.flush()?;
            return Ok(());
        }
        let hdr = Header::from_byte_slice(&raw);
        let size = hdr.entry_size()?;
        let pad = padding(size);
        if let Some(root) = root
            && hdr.entry_type().is_file()
            && size <= 1024
        {
            let mut small = [0_u8; 1024];
            let bytes = &mut small[..size as usize];
            input.read_exact(bytes)?;
            exact(&mut input, &mut io::sink(), pad)?;
            if let Some((mut file, new_size)) = lfs(root, bytes)? {
                let mut header = hdr.clone();
                header.set_size(new_size);
                header.set_cksum();
                out.write_all(header.as_bytes())?;
                exact(&mut file, &mut out, new_size)?;
                out.write_all(&[0_u8; 512][..padding(new_size) as usize])?;
            } else {
                out.write_all(&raw)?;
                out.write_all(bytes)?;
                out.write_all(&[0_u8; 512][..pad as usize])?;
            }
        } else {
            out.write_all(&raw)?;
            exact(
                &mut input,
                &mut out,
                size.checked_add(pad).context("archive entry too large")?,
            )?;
        }
    }
}
fn zip_date(seconds: u64) -> zip::DateTime {
    let stamp = i64::try_from(seconds)
        .ok()
        .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0));
    stamp
        .and_then(|t| {
            zip::DateTime::from_date_and_time(
                t.year().try_into().ok()?,
                t.month() as u8,
                t.day() as u8,
                t.hour() as u8,
                t.minute() as u8,
                t.second() as u8,
            )
            .ok()
        })
        .unwrap_or_default()
}
fn zip_stream(input: impl Read, out: impl Write, root: Option<&Path>, sha: &str) -> Result<()> {
    let mut zip = ZipWriter::new_stream(out);
    zip.set_comment(sha)?;
    let mut archive = tar::Archive::new(input);
    let mut names_size = 0usize;
    let mut count = 0usize;
    for item in archive.entries()? {
        let mut item = item?;
        let kind = item.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        let name = item.path_bytes().into_owned();
        names_size += name.len();
        count += 1;
        ensure!(
            count <= 200_000 && names_size <= 32 * 1024 * 1024,
            "ZIP central directory limit exceeded"
        );
        let mode = item.header().mode()? & 0o777;
        let size = item.size();
        let mut small = Vec::new();
        let mut file = None;
        let (attr, size, method) = if kind.is_dir() {
            (
                ((0o040000 | mode) << 16) | 0x10,
                0,
                CompressionMethod::Stored,
            )
        } else if kind.is_symlink() {
            small = item
                .link_name_bytes()
                .context("symlink has no target")?
                .into_owned();
            (
                (0o120000 | mode) << 16,
                small.len() as u64,
                CompressionMethod::Stored,
            )
        } else {
            ensure!(kind.is_file(), "unsupported Git archive entry");
            let mut actual = size;
            if let Some(root) = root
                && size <= 1024
            {
                item.read_to_end(&mut small)?;
                if let Some((f, len)) = lfs(root, &small)? {
                    file = Some(f);
                    actual = len;
                }
            }
            ((0o100000 | mode) << 16, actual, CompressionMethod::Deflated)
        };
        let options = SimpleFileOptions::default()
            .name(&name)
            .external_attributes(attr)
            .last_modified_time(zip_date(item.header().mtime()?))
            .compression_method(method)
            .large_file(size >= u64::from(u32::MAX));
        if kind.is_dir() {
            if let Ok(text) = std::str::from_utf8(&name) {
                zip.add_directory(text, options)?;
            } else {
                // The directory API takes UTF-8. Copy a completed zero-length entry so its
                // original filename bytes and Unix directory mode also survive a streaming ZIP.
                let mut entry = ZipWriter::new(io::Cursor::new(Vec::new()));
                entry.start_file_with_options(options)?;
                let mut entry = zip::ZipArchive::new(entry.finish()?)?;
                zip.raw_copy_file(entry.by_index(0)?)?;
            }
            continue;
        }
        zip.start_file_with_options(options)?;
        if let Some(mut f) = file {
            exact(&mut f, &mut zip, size)?;
        } else if !small.is_empty() {
            zip.write_all(&small)?;
        } else if kind.is_file() {
            exact(&mut item, &mut zip, size)?;
        }
    }
    // Consume Git's trailer before closing the pipe, including record padding after the end marker.
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    zip.finish()?.flush()?;
    Ok(())
}
