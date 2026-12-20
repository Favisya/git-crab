// Linux procfs accounting for a native process tree or a read-only Omnibus observer.
use super::{BTreeMap, Result, Sample, Snapshot};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead};
use std::os::unix::fs::DirEntryExt;
use std::sync::{Arc, Mutex};
use std::{fs, thread};

unsafe extern "C" {
    fn socket(domain: i32, ty: i32, protocol: i32) -> i32;
    fn setsockopt(fd: i32, level: i32, opt: i32, val: *const std::ffi::c_void, len: u32) -> i32;
    fn alarm(seconds: u32) -> u32;
    fn recvfrom(
        fd: i32,
        buf: *mut u8,
        len: usize,
        flags: i32,
        address: *mut u8,
        addrlen: *mut u32,
    ) -> isize;
    fn getsockopt(fd: i32, level: i32, opt: i32, val: *mut u32, len: *mut u32) -> i32;
}

pub type Roots = BTreeMap<u32, String>;
pub type Zombies = HashSet<(u32, u64)>;

fn field(text: &str, name: &str) -> Result<u64> {
    Ok(text
        .lines()
        .find_map(|line| line.strip_prefix(name))
        .and_then(|line| line.split_whitespace().next())
        .ok_or_else(|| format!("missing {name}"))?
        .parse()?)
}

fn counters(
    path: &str,
    sockets: Option<&mut HashMap<String, String>>,
    name: &str,
) -> Result<Sample> {
    let io = fs::read_to_string(format!("{path}/io"))?;
    let mem = fs::read_to_string(format!("{path}/smaps_rollup"))?;
    if let Some(map) = sockets {
        for entry in fs::read_dir(format!("{path}/fd"))? {
            if let Ok(link) = fs::read_link(entry?.path())
                && let Some(inode) = link
                    .to_string_lossy()
                    .strip_prefix("socket:[")
                    .and_then(|v| v.strip_suffix(']'))
            {
                map.insert(inode.to_owned(), name.to_owned());
            }
        }
    }
    Ok(Sample {
        pss: field(&mem, "Pss:")? * 1024,
        read: field(&io, "read_bytes:")?,
        written: field(&io, "write_bytes:")?,
        ..Default::default()
    })
}

pub fn sample(
    roots: &Roots,
    mut sockets: Option<&mut HashMap<String, String>>,
    zombies: &mut Zombies,
) -> Result<Snapshot> {
    let mut processes = HashMap::new();
    let mut roots = roots.clone();
    // A zombie cannot run again. Keep its procfs identity for one scan so
    // reaping or PID reuse never hides a live process in the next snapshot.
    let previous = std::mem::take(zombies);
    zombies.reserve(previous.len());
    for dir in fs::read_dir("/proc")? {
        let dir = dir?;
        let Ok(pid) = dir.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let identity = (pid, dir.ino());
        if previous.contains(&identity) {
            zombies.insert(identity);
            continue;
        }
        let Ok(stat) = fs::read_to_string(dir.path().join("stat")) else {
            continue;
        };
        let (comm, fields) = stat.rsplit_once(") ").ok_or("invalid stat")?;
        let mut f = fields.split_ascii_whitespace();
        if f.next() == Some("Z") {
            zombies.insert(identity);
            continue;
        }
        let parent = f.next().ok_or("missing ppid")?.parse::<u32>()?;
        let ticks = f
            .skip(9)
            .take(4)
            .map(str::parse::<u64>)
            .sum::<std::result::Result<u64, _>>()?;
        if roots.get(&1).is_some_and(|s| s == "omnibus") && comm.ends_with("(runsv") {
            let cmd = fs::read_to_string(dir.path().join("cmdline"))?;
            let name = cmd.split('\0').nth(1).ok_or("unknown runsv service")?;
            roots.insert(pid, format!("ce-{name}"));
        }
        processes.insert(pid, (parent, ticks));
    }
    let mut out = Snapshot::new();
    for (&pid, &(_, ticks)) in &processes {
        let mut id = pid;
        while !roots.contains_key(&id) && id != 0 {
            id = processes.get(&id).map_or(0, |(ppid, _)| *ppid);
        }
        let Some(name) = roots.get(&id) else { continue };
        let path = format!("/proc/{pid}");
        // A short-lived child may be between exec and a credential change,
        // or already losing its address space before becoming a zombie.
        let mut retries = 0;
        loop {
            match counters(&path, sockets.as_deref_mut(), name) {
                Ok(mut s) => {
                    s.ticks = ticks;
                    out.entry(name.clone()).or_default().add(&s);
                    break;
                }
                Err(e) => {
                    if !fs::read_to_string(format!("{path}/stat"))
                        .is_ok_and(|s| !s.contains(") Z "))
                    {
                        break;
                    }
                    if retries == 20 {
                        return Err(format!("{name} PID {pid}: {e}").into());
                    }
                    retries += 1;
                    thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
    }
    for (pid, name) in &roots {
        if !processes.contains_key(pid) || !out.contains_key(name) {
            return Err(format!("missing {name} (PID {pid})").into());
        }
    }
    Ok(out)
}

fn listeners(inodes: &HashMap<String, String>) -> Result<HashMap<u16, String>> {
    let mut ports = HashMap::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for line in fs::read_to_string(file)?.lines().skip(1) {
            let cols: Vec<_> = line.split_ascii_whitespace().collect();
            if cols[3] != "0A" {
                continue;
            }
            if let Some(service) = inodes.get(cols[9]) {
                let port = u16::from_str_radix(cols[1].split_once(':').unwrap().1, 16)?;
                ports.insert(port, service.clone());
            }
        }
    }
    if ports.is_empty() {
        return Err("no TCP listener observed".into());
    }
    Ok(ports)
}

// Linux AF_PACKET SOCK_DGRAM. Parse IP/TCP headers only. Count TCP payload
// once per listening endpoint, including connections shorter than a sample.
fn tcp(frame: &[u8]) -> Option<(u16, u16, u64)> {
    let word = |i: usize| u16::from_be_bytes([frame[i], frame[i + 1]]);
    let (offset, total) = match frame.first()? >> 4 {
        4 if frame.get(9) == Some(&6) => ((frame[0] & 15) as usize * 4, word(2) as usize),
        6 if frame.get(6) == Some(&6) => (40, word(4) as usize + 40),
        _ => return None,
    };
    let header = (*frame.get(offset + 12)? >> 4) as usize * 4;
    if offset < 20 || header < 20 {
        return None;
    }
    Some((
        word(offset),
        word(offset + 2),
        total.checked_sub(offset + header)? as u64,
    ))
}

fn traffic(fd: i32, ports: HashMap<u16, String>, counters: Arc<Mutex<Snapshot>>) {
    let mut buf = [0u8; 73];
    let mut addr = [0u8; 20]; // sockaddr_ll
    loop {
        let mut size = addr.len() as u32;
        let n = unsafe {
            recvfrom(
                fd,
                buf.as_mut_ptr(),
                buf.len(),
                0,
                addr.as_mut_ptr(),
                &mut size,
            )
        };
        if n < 0 {
            panic!("AF_PACKET: {}", io::Error::last_os_error());
        }
        // Ignore outgoing duplicate on ARPHRD_LOOPBACK.
        if addr[10] == 4 && u16::from_ne_bytes([addr[8], addr[9]]) == 772 {
            continue;
        }
        if !matches!(u16::from_be_bytes([addr[2], addr[3]]), 0x0800 | 0x86dd) {
            continue;
        }
        let Some((src, dst, bytes)) = tcp(&buf[..n as usize]) else {
            continue;
        };
        if bytes == 0 {
            continue;
        }
        let mut totals = counters.lock().unwrap();
        if let Some(name) = ports.get(&dst) {
            totals.entry(name.clone()).or_default().rx += bytes;
        } else if let Some(name) = ports.get(&src) {
            totals.entry(name.clone()).or_default().tx += bytes;
        }
    }
}

pub fn observer(service: &str) -> Result<()> {
    // The Docker client normally closes stdin on interruption. Also bound
    // the lifetime of a disconnected observer if the client is killed.
    unsafe {
        alarm(180);
    }
    let roots = Roots::from([(1, service.to_owned())]);
    let mut sockets = HashMap::new();
    let mut zombies = Zombies::new();
    sample(&roots, Some(&mut sockets), &mut zombies)?;
    let ports = listeners(&sockets)?;
    let expected: &[(u16, &str)] = if service == "omnibus" {
        &[(8080, "ce-nginx"), (22, "ce-sshd")]
    } else {
        &[(2222, "ssh-forward")]
    };
    for (port, name) in expected {
        if ports.get(port).map(String::as_str) != Some(name) {
            return Err(format!("missing listener {name}:{port}").into());
        }
    }
    let fd = unsafe { socket(17, 2, 3u16.to_be() as i32) };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    // The default 208 KiB fills during clones. Queue only the prefix needed
    // to read TCP header length, even when the kernel coalesces large writes.
    #[repr(C)]
    struct Ret {
        code: u16,
        jt: u8,
        jf: u8,
        bytes: u32,
    }
    #[repr(C)]
    struct Filter {
        len: u16,
        instructions: *const Ret,
    }
    let prefix = Ret {
        code: 6,
        jt: 0,
        jf: 0,
        bytes: 73,
    };
    let filter = Filter {
        len: 1,
        instructions: &prefix,
    };
    let cap = 4 * 1024 * 1024u32;
    if unsafe { setsockopt(fd, 1, 8, (&raw const cap).cast(), 4) } != 0
        || unsafe {
            setsockopt(
                fd,
                1,
                26,
                (&raw const filter).cast(),
                size_of::<Filter>() as u32,
            )
        } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let network = Arc::new(Mutex::new(Snapshot::new()));
    let output = Arc::clone(&network);
    let monitor = thread::spawn(move || traffic(fd, ports, output));
    println!("ready");
    for line in io::stdin().lock().lines() {
        line?;
        unsafe {
            alarm(180);
        }
        let mut totals = sample(&roots, None, &mut zombies)?;
        let mut stats = [0; 2];
        let mut size = 8;
        if unsafe { getsockopt(fd, 263, 6, stats.as_mut_ptr(), &mut size) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        if stats[1] != 0 || monitor.is_finished() {
            return Err(format!(
                "{service}: dropped {} of {} frames, reader stopped: {}",
                stats[1],
                stats[0],
                monitor.is_finished()
            )
            .into());
        }
        for (name, data) in network.lock().unwrap().iter() {
            totals.entry(name.clone()).or_default().add(data);
        }
        for (name, s) in totals {
            println!(
                "{name} {} {} {} {} {} {}",
                s.ticks, s.pss, s.read, s.written, s.rx, s.tx
            );
        }
        println!(".");
    }
    Ok(())
}

#[test]
fn count_ipv4_and_ipv6_bytes_from_truncated_headers() {
    let mut ip = [0u8; 53];
    ip[0] = 0x45;
    ip[9] = 6;
    ip[2..4].copy_from_slice(&1500u16.to_be_bytes());
    ip[20..24].copy_from_slice(&[0, 22, 0x1f, 0x90]);
    ip[32] = 0x80;
    assert_eq!(tcp(&ip[..33]), Some((22, 8080, 1448)));
    assert_eq!(tcp(&ip[..32]), None);
    ip[0] = 0x60;
    ip[6] = 6;
    ip[4..6].copy_from_slice(&1460u16.to_be_bytes());
    ip[40..44].copy_from_slice(&[0x1f, 0x90, 0, 22]);
    ip[52] = 0x50;
    assert_eq!(tcp(&ip), Some((8080, 22, 1440)));
    ip[6] = 17;
    assert_eq!(tcp(&ip), None);
}
