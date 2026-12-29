// SPDX-License-Identifier: MPL-2.0
use crate::login;
use std::{
    fs, io,
    process::{Command, Stdio},
};

pub(crate) fn custom_tls() -> bool {
    [
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "OPENSSL_CONF",
        "OPENSSL_MODULES",
        "SSLKEYLOGFILE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
}

pub(crate) trait Source {
    fn text(&self, path: &str) -> io::Result<String>;
    fn disks(&self) -> io::Result<Vec<String>>;
    fn libc(&self) -> io::Result<String>;
}

pub(crate) struct Linux;

impl Source for Linux {
    fn text(&self, path: &str) -> io::Result<String> {
        fs::read_to_string(path)
    }

    fn disks(&self) -> io::Result<Vec<String>> {
        fs::read_dir("/dev/disk/by-uuid")?
            .map(|entry| {
                entry?
                    .file_name()
                    .into_string()
                    .map_err(|_| io::ErrorKind::InvalidData.into())
            })
            .collect()
    }

    fn libc(&self) -> io::Result<String> {
        let result = Command::new("/usr/bin/getconf")
            .arg("GNU_LIBC_VERSION")
            .env_clear()
            .stdin(Stdio::null())
            .output()?;
        if !result.status.success() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        String::from_utf8(result.stdout).map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

fn interface(routes: &str) -> Option<&str> {
    let mut defaults = Vec::new();
    for row in routes.lines().skip(1) {
        let fields: Vec<_> = row.split_ascii_whitespace().collect();
        if fields.get(1)? == &"00000000"
            && fields.get(7)? == &"00000000"
            && u16::from_str_radix(fields[3], 16).ok()? & 1 != 0
        {
            defaults.push((fields[6].parse::<u32>().ok()?, fields[0]));
        }
    }
    defaults.sort_unstable();
    let &(metric, name) = defaults.first()?;
    if defaults.get(1).is_some_and(|other| other.0 == metric)
        || matches!(name, "lo" | "." | "..")
        || name.contains('/')
    {
        return None;
    }
    Some(name)
}

fn version(value: &str, include_patch: bool) -> Option<String> {
    let mut parts = value.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    if !include_patch {
        return Some(format!("{major}.{minor}"));
    }
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some(format!("{major}.{minor}.{patch}"))
}

pub(crate) fn fields(source: &impl Source) -> Option<String> {
    let routes = source.text("/proc/net/route").ok()?;
    let name = interface(&routes)?;
    let raw = source
        .text(&format!("/sys/class/net/{name}/address"))
        .ok()?;
    let address: [u8; 6] = raw
        .trim()
        .split(':')
        .map(|b| u8::from_str_radix(b, 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .try_into()
        .ok()?;
    if address == [0; 6] || address[0] & 1 != 0 {
        return None;
    }
    let disk = source
        .disks()
        .ok()?
        .into_iter()
        .max_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)))?;
    if disk.is_empty() {
        return None;
    }
    let kernel = version(&source.text("/proc/sys/kernel/osrelease").ok()?, false)?;
    let libc = version(source.libc().ok()?.strip_prefix("glibc ")?, true)?;
    Some(login::linux_fields(
        &kernel,
        &libc,
        usize::BITS,
        address,
        &disk,
    ))
}
