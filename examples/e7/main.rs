mod api;
mod report;
use anyhow::{Result, bail};
fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("run") => api::history(false),
        Some("verify") => api::history(true),
        Some("report") => report::report(),
        _ => bail!("expected run, verify or report"),
    }
}
