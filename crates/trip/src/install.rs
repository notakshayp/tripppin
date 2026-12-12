//! The installer's logic, with no screen in it: finding the disks worth offering, telling whether
//! we booted from the live medium, checking what the person typed, and reading the progress lines
//! the backend (`trip-install`) prints. The screens live in `home/install.rs`.

use std::fs;
use std::path::Path;

/// Disks smaller than this are never offered (and the backend refuses them too).
pub const MIN_DISK_BYTES: u64 = 8_000_000_000;

// ---- disks ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    /// Kernel name: `nvme0n1`, `sda`, `vda`.
    pub name: String,
    pub model: String,
    pub bytes: u64,
    /// What is on it now: "Windows (ntfs) · 2 partitions", or "empty".
    pub contents: String,
}

impl Disk {
    pub fn dev(&self) -> String {
        format!("/dev/{}", self.name)
    }

    pub fn gb(&self) -> u64 {
        (self.bytes + 500_000_000) / 1_000_000_000
    }

    /// "Samsung SSD 980 · 500 GB".
    pub fn label(&self) -> String {
        format!("{} · {} GB", self.model, self.gb())
    }
}

fn read(p: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The names a disk can never have for us: loop, ram, zram, optical, floppy, device-mapper.
pub fn skip_name(n: &str) -> bool {
    ["loop", "ram", "zram", "sr", "fd", "dm-", "md", "nbd"].iter().any(|p| n.starts_with(p))
}

/// The whole disk a block device belongs to: `sda1` is on `sda`, `nvme0n1p2` on `nvme0n1`.
/// Looks for the partition's directory under a disk in `<sys>/block`.
pub fn base_disk(sys: &Path, dev: &str) -> String {
    let dev = dev.trim_start_matches("/dev/");
    if sys.join("block").join(dev).is_dir() {
        return dev.to_string();
    }
    if let Ok(rd) = fs::read_dir(sys.join("block")) {
        for e in rd.flatten() {
            if e.path().join(dev).is_dir() {
                return e.file_name().to_string_lossy().into_owned();
            }
        }
    }
    dev.to_string()
}

/// The first field of a mount line whose mount point sits under `/media` and holds `apks/<arch>`.
pub fn live_medium_device(mounts: &str, arch: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    mounts.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (dev, mp) = (f.next()?, f.next()?);
        (mp.starts_with("/media/") && exists(&format!("{mp}/apks/{arch}"))).then(|| dev.to_string())
    })
}

/// Whether `/` is a RAM filesystem (what a live boot looks like).
pub fn root_is_live(mounts: &str) -> bool {
    mounts.lines().any(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        f.len() >= 3 && f[1] == "/" && matches!(f[2], "tmpfs" | "overlay" | "rootfs" | "ramfs")
    })
}

/// Are we running from the live ISO or USB stick?
pub fn is_live() -> bool {
    let arch = std::env::consts::ARCH;
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    root_is_live(&mounts) && live_medium_device(&mounts, arch, |p| Path::new(p).is_dir()).is_some()
}

/// `ID_FS_TYPE` and `ID_FS_LABEL` of a block device from the udev database (readable by anyone,
/// unlike the device itself).
fn udev_props(udev: &Path, majmin: &str) -> (Option<String>, Option<String>) {
    let text = read(udev.join(format!("b{majmin}"))).unwrap_or_default();
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("E:{k}="))).map(str::to_string);
    (get("ID_FS_TYPE"), get("ID_FS_LABEL"))
}

fn fs_name(t: &str, label: Option<&str>) -> String {
    match t {
        "ntfs" => "Windows (ntfs)".into(),
        "apfs" | "hfsplus" | "hfs" => "macOS".into(),
        "ext4" | "ext3" | "ext2" | "btrfs" | "xfs" | "f2fs" => match label {
            Some(l) if !l.is_empty() => format!("Linux ({t}, {l})"),
            _ => format!("Linux ({t})"),
        },
        "vfat" | "exfat" => "FAT".into(),
        "swap" | "crypto_LUKS" | "LVM2_member" => t.into(),
        other => other.into(),
    }
}

/// "Windows (ntfs) · 2 partitions", "empty".
pub fn describe(parts: &[(Option<String>, Option<String>)]) -> String {
    if parts.is_empty() {
        return "empty".into();
    }
    // The most telling filesystem: skip the small EFI/FAT and swap partitions when there's more.
    let rank = |t: &str| match t {
        "ntfs" | "apfs" | "hfsplus" => 0,
        "ext4" | "btrfs" | "xfs" | "ext3" | "f2fs" | "ext2" | "crypto_LUKS" | "LVM2_member" => 1,
        "vfat" | "exfat" => 3,
        "swap" => 4,
        _ => 2,
    };
    let best = parts.iter().filter_map(|(t, l)| t.as_deref().map(|t| (rank(t), t, l.as_deref()))).min_by_key(|x| x.0);
    let n = parts.len();
    let count = if n == 1 { "1 partition".to_string() } else { format!("{n} partitions") };
    match best {
        Some((_, t, l)) => format!("{} · {count}", fs_name(t, l)),
        None => count,
    }
}

/// The internal disks to offer. `sys` is `/sys`, `udev` is `/run/udev/data`; `live` is the device
/// the live medium is mounted from (never offered, nor the disk it is on).
pub fn discover_disks(sys: &Path, udev: &Path, live: Option<&str>) -> Vec<Disk> {
    let live_base = live.map(|d| base_disk(sys, d));
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(sys.join("block")) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let dir = e.path();
        if skip_name(&name) || live_base.as_deref() == Some(name.as_str()) {
            continue;
        }
        if read(dir.join("removable")).as_deref() == Some("1") {
            continue;
        }
        let sectors: u64 = read(dir.join("size")).and_then(|s| s.parse().ok()).unwrap_or(0);
        let bytes = sectors * 512;
        if bytes < MIN_DISK_BYTES {
            continue;
        }
        let vendor = read(dir.join("device/vendor")).filter(|v| !v.starts_with("0x")).unwrap_or_default();
        let model = read(dir.join("device/model")).unwrap_or_default();
        let mut model = format!("{vendor} {model}").trim().to_string();
        if model.is_empty() {
            model = if name.starts_with("vd") { "virtual disk".into() } else { format!("disk {name}") };
        }
        let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut parts = Vec::new();
        if let Ok(sub) = fs::read_dir(&dir) {
            let mut subs: Vec<_> = sub.flatten().filter(|s| s.path().join("partition").exists()).collect();
            subs.sort_by_key(|s| s.file_name());
            for s in subs {
                let mm = read(s.path().join("dev")).unwrap_or_default();
                parts.push(udev_props(udev, &mm));
            }
        }
        if parts.is_empty()
            && let Some(mm) = read(dir.join("dev"))
        {
            // A filesystem straight on the disk, with no table.
            let p = udev_props(udev, &mm);
            if p.0.is_some() {
                parts.push(p);
            }
        }
        out.push(Disk { name, model, bytes, contents: describe(&parts) });
    }
    // Largest first: that is the one to pre-select.
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    out
}

pub fn discover_here() -> Vec<Disk> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let live = live_medium_device(&mounts, std::env::consts::ARCH, |p| Path::new(p).is_dir());
    discover_disks(Path::new("/sys"), Path::new("/run/udev/data"), live.as_deref())
}

pub fn booted_uefi() -> bool {
    Path::new("/sys/firmware/efi").is_dir()
}

/// Whether there is a default route (the machine is online, wired or not).
pub fn online() -> bool {
    online_from(&fs::read_to_string("/proc/net/route").unwrap_or_default())
}

/// Online and the internet answers: a default route and a connection to a public address within
/// two seconds. Used to skip network work (instead of waiting out its timeouts) when offline.
pub fn reachable() -> bool {
    use std::net::{SocketAddr, TcpStream};
    online()
        && ["1.1.1.1:443", "9.9.9.9:443"].iter().any(|a| {
            a.parse::<SocketAddr>()
                .is_ok_and(|a| TcpStream::connect_timeout(&a, std::time::Duration::from_millis(1500)).is_ok())
        })
}

pub fn online_from(route: &str) -> bool {
    route.lines().skip(1).any(|l| l.split_whitespace().nth(1) == Some("00000000"))
}

// ---- what the person types ---------------------------------------------------------------

fn fold(c: char) -> Option<char> {
    Some(match c {
        'a'..='z' | '0'..='9' | '_' | '-' => c,
        'A'..='Z' => c.to_ascii_lowercase(),
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'ç' | 'Ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ñ' | 'Ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ý' | 'ÿ' | 'Ý' => 'y',
        _ => return None,
    })
}

/// A user name from a full name: the first word, lowercase, plain letters and digits.
pub fn username_from(full: &str) -> String {
    let first = full.split_whitespace().next().unwrap_or("");
    let s: String = first.chars().filter_map(fold).collect();
    s.trim_start_matches(|c: char| !c.is_ascii_lowercase()).chars().take(32).collect()
}

const RESERVED: [&str; 14] = [
    "root", "daemon", "bin", "sys", "sync", "nobody", "adm", "wheel", "man", "mail", "sshd", "games", "operator", "ftp",
];

/// Why a user name can't be used, if it can't.
pub fn check_user(u: &str) -> Result<(), &'static str> {
    if u.is_empty() {
        return Err("pick a user name");
    }
    if !u.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Err("start with a letter");
    }
    if !u.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
        return Err("lowercase letters, digits, - and _ only");
    }
    if u.len() > 32 {
        return Err("at most 32 characters");
    }
    if RESERVED.contains(&u) {
        return Err("that name is taken by the system");
    }
    Ok(())
}

pub fn check_host(h: &str) -> Result<(), &'static str> {
    if h.is_empty() {
        return Err("give the computer a name");
    }
    if h.len() > 63 || h.starts_with('-') || h.ends_with('-') {
        return Err("letters, digits and - (not at the ends)");
    }
    if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("letters, digits and - only");
    }
    Ok(())
}

/// 0 (nothing) to 4 (strong), and its word.
pub fn password_strength(p: &str) -> (u8, &'static str) {
    if p.is_empty() {
        return (0, "");
    }
    let n = p.chars().count();
    let classes = [
        p.chars().any(|c| c.is_ascii_lowercase()),
        p.chars().any(|c| c.is_ascii_uppercase()),
        p.chars().any(|c| c.is_ascii_digit()),
        p.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    let mut score = 0u8;
    if n >= 6 {
        score += 1;
    }
    if n >= 8 && classes >= 2 {
        score += 1;
    }
    if n >= 12 || (n >= 10 && classes >= 3) {
        score += 1;
    }
    if classes >= 3 && n >= 8 {
        score += 1;
    }
    let score = score.clamp(1, 4);
    (score, ["", "weak", "okay", "good", "strong"][score as usize])
}

pub const MIN_PASSWORD: usize = 4;

/// The live ISO's published login password. An installed system never gets it (#111).
pub const LIVE_PASSWORD: &str = "tripppin";

/// Why `p` can't be the installed system's password, if it can't: too short, or the live
/// ISO's public one (whatever the case or spaces around it).
pub fn password_problem(p: &str) -> Option<&'static str> {
    if p.chars().count() < MIN_PASSWORD {
        Some("a few more characters")
    } else if p.trim().eq_ignore_ascii_case(LIVE_PASSWORD) {
        Some("that's the live USB's public password; choose your own")
    } else {
        None
    }
}

// ---- keyboard and time zone --------------------------------------------------------------

/// (xkb layout, name).
pub const KEYBOARDS: [(&str, &str); 26] = [
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("in:eng", "English (India)"),
    ("au", "English (Australia)"),
    ("ca", "English / French (Canada)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("br", "Portuguese (Brazil)"),
    ("nl", "Dutch"),
    ("se", "Swedish"),
    ("no", "Norwegian"),
    ("dk", "Danish"),
    ("fi", "Finnish"),
    ("pl", "Polish"),
    ("cz", "Czech"),
    ("ch", "Swiss"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("ua", "Ukrainian"),
    ("jp", "Japanese"),
    ("kr", "Korean"),
    ("il", "Hebrew"),
    ("latam", "Spanish (Latin America)"),
];

/// An xkb layout code (`de`, or `in:eng` for layout `in` with variant `eng`) as (layout, variant).
pub fn xkb(code: &str) -> (&str, &str) {
    code.split_once(':').unwrap_or((code, ""))
}

/// The keyboard layout most people in a country use, by ISO country code.
pub fn layout_for_country(cc: &str) -> &'static str {
    match cc {
        "GB" | "IE" => "gb",
        "IN" => "in:eng",
        "AU" | "NZ" => "au",
        "CA" => "ca",
        "DE" | "AT" => "de",
        "FR" | "BE" | "LU" => "fr",
        "ES" => "es",
        "IT" => "it",
        "PT" => "pt",
        "BR" => "br",
        "NL" => "nl",
        "SE" => "se",
        "NO" => "no",
        "DK" => "dk",
        "FI" => "fi",
        "PL" => "pl",
        "CZ" | "SK" => "cz",
        "CH" => "ch",
        "TR" => "tr",
        "RU" | "BY" | "KZ" => "ru",
        "UA" => "ua",
        "JP" => "jp",
        "KR" => "kr",
        "IL" => "il",
        "MX" | "AR" | "CL" | "CO" | "PE" => "latam",
        _ => "us",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    pub country: String,
}

const FALLBACK_ZONES: [(&str, &str); 24] = [
    ("UTC", "ZZ"),
    ("America/New_York", "US"),
    ("America/Chicago", "US"),
    ("America/Denver", "US"),
    ("America/Los_Angeles", "US"),
    ("America/Toronto", "CA"),
    ("America/Mexico_City", "MX"),
    ("America/Sao_Paulo", "BR"),
    ("Europe/London", "GB"),
    ("Europe/Dublin", "IE"),
    ("Europe/Paris", "FR"),
    ("Europe/Berlin", "DE"),
    ("Europe/Madrid", "ES"),
    ("Europe/Rome", "IT"),
    ("Europe/Amsterdam", "NL"),
    ("Europe/Stockholm", "SE"),
    ("Europe/Istanbul", "TR"),
    ("Asia/Kolkata", "IN"),
    ("Asia/Dubai", "AE"),
    ("Asia/Shanghai", "CN"),
    ("Asia/Tokyo", "JP"),
    ("Asia/Seoul", "KR"),
    ("Australia/Sydney", "AU"),
    ("Pacific/Auckland", "NZ"),
];

/// Zones from tzdata's `zone1970.tab` (`CC<TAB>coords<TAB>Zone<TAB>comment`).
pub fn parse_zone_tab(text: &str) -> Vec<Zone> {
    let mut out: Vec<Zone> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let cc = f.first()?.split(',').next()?.to_string();
            Some(Zone { name: f.get(2)?.to_string(), country: cc })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    if !out.iter().any(|z| z.name == "UTC") {
        out.insert(0, Zone { name: "UTC".into(), country: "ZZ".into() });
    }
    out
}

pub fn zones() -> Vec<Zone> {
    let z = fs::read_to_string("/usr/share/zoneinfo/zone1970.tab").map(|t| parse_zone_tab(&t)).unwrap_or_default();
    if z.len() > 5 {
        return z;
    }
    FALLBACK_ZONES.iter().map(|(n, c)| Zone { name: (*n).into(), country: (*c).into() }).collect()
}

/// A quick look-up of where this connection is, e.g. "Europe/Berlin". Only ever called online.
pub fn guess_timezone() -> Option<String> {
    use ureq::tls::{RootCerts, TlsConfig};
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(std::time::Duration::from_secs(4)))
        .build()
        .into();
    let body = agent.get("https://ipapi.co/timezone").call().ok()?.body_mut().read_to_string().ok()?;
    let z = body.trim().to_string();
    (z.contains('/') && z.len() < 40 && z.chars().all(|c| c.is_ascii_alphanumeric() || "/_-+".contains(c))).then_some(z)
}

/// Zones matching a typed filter (case-insensitive, `_` counts as a space), best first.
pub fn filter_zones(all: &[Zone], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase().replace(' ', "_");
    all.iter().enumerate().filter(|(_, z)| q.is_empty() || z.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
}

pub fn filter_keyboards(q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    KEYBOARDS
        .iter()
        .enumerate()
        .filter(|(_, (c, n))| q.is_empty() || c.contains(&q) || n.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect()
}

// ---- what the backend says ---------------------------------------------------------------

/// The backend's steps, in order, with the words shown on the progress screen.
pub const STEPS: [(&str, &str, &str); 5] = [
    ("partition", "partition the disk", "carving the disk into a boot partition and your system"),
    ("format", "format", "making the file systems"),
    ("system", "copy system", "unpacking tripppin onto the disk"),
    ("bootloader", "bootloader", "teaching the computer how to start tripppin"),
    ("account", "your account", "setting up you, your password and your settings"),
];

/// Where the "copy system" step sits on the overall 0 to 100 bar.
pub const SYSTEM_RANGE: (u8, u8) = (15, 85);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Step(String),
    Progress(u8),
    Info(String),
    Error(String),
    Done,
}

pub fn parse_line(l: &str) -> Option<Line> {
    let l = l.trim();
    let (k, rest) = l.split_once(' ').unwrap_or((l, ""));
    match k {
        "STEP" => Some(Line::Step(rest.trim().to_string())),
        "PROGRESS" => rest.trim().parse::<u8>().ok().map(|n| Line::Progress(n.min(100))),
        "INFO" => Some(Line::Info(rest.trim().to_string())),
        "ERROR" => Some(Line::Error(rest.trim().to_string())),
        "DONE" => Some(Line::Done),
        _ => None,
    }
}

/// The percentage inside the "copy system" step for an overall percentage.
pub fn system_percent(overall: u8) -> u8 {
    let (a, b) = SYSTEM_RANGE;
    if overall <= a {
        return 0;
    }
    if overall >= b {
        return 100;
    }
    (u32::from(overall - a) * 100 / u32::from(b - a)) as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Waiting,
    Running,
    Done,
}

/// Index of a step name in [`STEPS`].
pub fn step_index(name: &str) -> Option<usize> {
    STEPS.iter().position(|s| s.0 == name)
}

/// Everything the backend needs, as the arguments of `trip-install` (the password goes on stdin).
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub disk: String,
    pub hostname: String,
    pub user: String,
    pub full_name: String,
    pub keyboard: String,
    pub timezone: String,
    pub copy_wifi: bool,
}

impl Plan {
    pub fn args(&self) -> Vec<String> {
        let mut a = vec![
            "--disk".to_string(),
            self.disk.clone(),
            "--hostname".into(),
            self.hostname.clone(),
            "--user".into(),
            self.user.clone(),
            "--name".into(),
            self.full_name.clone(),
            "--keyboard".into(),
            self.keyboard.clone(),
            "--timezone".into(),
            self.timezone.clone(),
            "--password-stdin".into(),
        ];
        if self.copy_wifi {
            a.push("--wifi".into());
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path, rel: &str, body: &str) {
        let f = p.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, body).unwrap();
    }

    /// A machine with an internal NVMe holding Windows, an empty virtio disk, the live USB stick
    /// (sda, with the ISO on sda1), a CD drive, a loop device and a zram swap.
    fn fixture() -> tempdir::T {
        let t = tempdir::T::new();
        let (sys, udev) = (t.0.join("sys"), t.0.join("udev"));
        w(&sys, "block/nvme0n1/size", "1000215216\n");
        w(&sys, "block/nvme0n1/removable", "0\n");
        w(&sys, "block/nvme0n1/device/model", "Samsung SSD 980 1TB   \n");
        w(&sys, "block/nvme0n1/nvme0n1p1/partition", "1\n");
        w(&sys, "block/nvme0n1/nvme0n1p1/dev", "259:1\n");
        w(&sys, "block/nvme0n1/nvme0n1p2/partition", "2\n");
        w(&sys, "block/nvme0n1/nvme0n1p2/dev", "259:2\n");
        w(&udev, "b259:1", "E:ID_FS_TYPE=vfat\nE:ID_FS_LABEL=SYSTEM\n");
        w(&udev, "b259:2", "E:ID_FS_TYPE=ntfs\nE:ID_FS_LABEL=Windows\n");
        w(&sys, "block/vda/size", "33554432\n");
        w(&sys, "block/vda/removable", "0\n");
        w(&sys, "block/vda/device/vendor", "0x1af4\n");
        w(&sys, "block/sda/size", "30000000\n");
        w(&sys, "block/sda/removable", "1\n");
        w(&sys, "block/sda/device/vendor", "SanDisk \n");
        w(&sys, "block/sda/device/model", "Ultra\n");
        w(&sys, "block/sda/sda1/partition", "1\n");
        w(&sys, "block/sda/sda1/dev", "8:1\n");
        w(&sys, "block/sr0/size", "2000000\n");
        w(&sys, "block/loop0/size", "99999999\n");
        w(&sys, "block/zram0/size", "99999999\n");
        // Too small for us.
        w(&sys, "block/sdb/size", "8000000\n");
        w(&sys, "block/sdb/removable", "0\n");
        t
    }

    mod tempdir {
        pub struct T(pub std::path::PathBuf);
        impl T {
            pub fn new() -> T {
                let p = std::env::temp_dir().join(format!(
                    "trip-inst-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
                ));
                std::fs::create_dir_all(&p).unwrap();
                T(p)
            }
        }
        impl Drop for T {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn finds_internal_disks_and_never_the_boot_stick() {
        let t = fixture();
        let (sys, udev) = (t.0.join("sys"), t.0.join("udev"));
        let d = discover_disks(&sys, &udev, Some("/dev/sda1"));
        let names: Vec<&str> = d.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "vda"]);
        assert_eq!(d[0].model, "Samsung SSD 980 1TB");
        assert_eq!(d[0].gb(), 512);
        assert_eq!(d[0].contents, "Windows (ntfs) · 2 partitions");
        assert_eq!(d[1].model, "virtual disk");
        assert_eq!(d[1].contents, "empty");
        assert_eq!(d[1].label(), "virtual disk · 17 GB");
        // Even if the stick did not say it was removable, it is skipped by being the live medium.
        w(&sys, "block/sda/removable", "0\n");
        let d = discover_disks(&sys, &udev, Some("/dev/sda1"));
        assert!(d.iter().all(|d| d.name != "sda"));
        let d = discover_disks(&sys, &udev, None);
        assert!(d.iter().any(|d| d.name == "sda" && d.model == "SanDisk Ultra"));
    }

    #[test]
    fn base_disk_of_partitions() {
        let t = fixture();
        let sys = t.0.join("sys");
        assert_eq!(base_disk(&sys, "/dev/sda1"), "sda");
        assert_eq!(base_disk(&sys, "nvme0n1p2"), "nvme0n1");
        assert_eq!(base_disk(&sys, "/dev/vda"), "vda");
    }

    #[test]
    fn spots_the_live_medium() {
        let m = "tmpfs / tmpfs rw 0 0\n/dev/sr0 /media/sr0 iso9660 ro 0 0\n/dev/sda1 /media/sda1 vfat rw 0 0\n";
        assert!(root_is_live(m));
        assert!(!root_is_live("/dev/vda2 / btrfs rw 0 0\n"));
        assert!(root_is_live("overlay / overlay rw 0 0\n"));
        let dev = live_medium_device(m, "aarch64", |p| p == "/media/sda1/apks/aarch64");
        assert_eq!(dev.as_deref(), Some("/dev/sda1"));
        assert_eq!(live_medium_device(m, "aarch64", |_| false), None);
    }

    #[test]
    fn describes_what_is_on_a_disk() {
        let p = |t: &str, l: &str| (Some(t.to_string()), (!l.is_empty()).then(|| l.to_string()));
        assert_eq!(describe(&[]), "empty");
        assert_eq!(describe(&[p("ext4", "")]), "Linux (ext4) · 1 partition");
        assert_eq!(describe(&[p("vfat", ""), p("apfs", ""), p("apfs", "")]), "macOS · 3 partitions");
        assert_eq!(describe(&[(None, None), (None, None)]), "2 partitions");
        assert_eq!(describe(&[p("vfat", ""), p("btrfs", "tripppin")]), "Linux (btrfs, tripppin) · 2 partitions");
    }

    #[test]
    fn online_means_a_default_route() {
        let r = "Iface\tDestination\tGateway\nwlan0\t00000000\t0101A8C0\nwlan0\t0001A8C0\t00000000\n";
        assert!(online_from(r));
        assert!(!online_from("Iface\tDestination\nwlan0\t0001A8C0\n"));
        assert!(!online_from(""));
    }

    #[test]
    fn user_names_come_from_the_full_name() {
        assert_eq!(username_from("Akshay Patel"), "akshay");
        assert_eq!(username_from("  Zoë  Müller "), "zoe");
        assert_eq!(username_from("José"), "jose");
        assert_eq!(username_from("42 Cats"), "");
        assert_eq!(username_from("Ann-Marie O'Neil"), "ann-marie");
        assert_eq!(username_from(""), "");
        assert_eq!(username_from("李雷"), "");
    }

    #[test]
    fn user_and_host_checks() {
        assert!(check_user("akshay").is_ok());
        assert!(check_user("a_b-9").is_ok());
        assert_eq!(check_user(""), Err("pick a user name"));
        assert_eq!(check_user("9lives"), Err("start with a letter"));
        assert!(check_user("Akshay").is_err());
        assert!(check_user("root").is_err());
        assert!(check_user(&"a".repeat(33)).is_err());
        assert!(check_host("tripppin").is_ok());
        assert!(check_host("my-laptop2").is_ok());
        assert!(check_host("-x").is_err());
        assert!(check_host("a b").is_err());
        assert!(check_host("").is_err());
    }

    #[test]
    fn the_live_password_is_never_accepted() {
        assert!(password_problem("tripppin").is_some());
        assert!(password_problem("Tripppin ").is_some());
        assert!(password_problem("abc").is_some());
        assert_eq!(password_problem("hunter22"), None);
    }

    #[test]
    fn password_strength_rises_with_length_and_variety() {
        assert_eq!(password_strength("").0, 0);
        assert_eq!(password_strength("abc").1, "weak");
        assert_eq!(password_strength("hunter22").1, "okay");
        assert!(password_strength("correct horse battery").0 >= 3);
        assert_eq!(password_strength("Tr1pp!n-rocks-9").1, "strong");
        assert!(password_strength("abcdefgh").0 < password_strength("abcDEF123!xyz").0);
    }

    #[test]
    fn parses_backend_lines() {
        assert_eq!(parse_line("STEP partition"), Some(Line::Step("partition".into())));
        assert_eq!(parse_line("PROGRESS 63"), Some(Line::Progress(63)));
        assert_eq!(parse_line("PROGRESS 250"), Some(Line::Progress(100)));
        assert_eq!(parse_line("INFO unpacking 12 of 200"), Some(Line::Info("unpacking 12 of 200".into())));
        assert_eq!(parse_line("ERROR disk too small"), Some(Line::Error("disk too small".into())));
        assert_eq!(parse_line("DONE\n"), Some(Line::Done));
        assert_eq!(parse_line("apk: something else"), None);
        assert_eq!(parse_line("PROGRESS abc"), None);
        assert_eq!(step_index("system"), Some(2));
        assert_eq!(step_index("nope"), None);
    }

    #[test]
    fn copy_system_percent_follows_the_bar() {
        assert_eq!(system_percent(10), 0);
        assert_eq!(system_percent(15), 0);
        assert_eq!(system_percent(50), 50);
        assert_eq!(system_percent(85), 100);
        assert_eq!(system_percent(99), 100);
    }

    #[test]
    fn zones_and_keyboards() {
        assert_eq!(xkb("in:eng"), ("in", "eng"));
        assert_eq!(xkb("de"), ("de", ""));
        let tab = "# comment\nDE,AT\t+5230+01322\tEurope/Berlin\tGermany\nIN\t+2232+08822\tAsia/Kolkata\n";
        let z = parse_zone_tab(tab);
        assert_eq!(
            z.iter().map(|z| z.name.as_str()).collect::<Vec<_>>(),
            ["UTC", "Asia/Kolkata", "Europe/Berlin"].map(|s| s)
        );
        assert_eq!(z[2].country, "DE");
        assert_eq!(filter_zones(&z, "berl"), vec![2]);
        assert_eq!(filter_zones(&z, "").len(), 3);
        assert_eq!(layout_for_country("DE"), "de");
        assert_eq!(layout_for_country("IN"), "in:eng");
        assert_eq!(layout_for_country("ZZ"), "us");
        assert_eq!(KEYBOARDS[filter_keyboards("german")[0]].0, "de");
        assert_eq!(filter_keyboards("").len(), KEYBOARDS.len());
    }

    #[test]
    fn plan_arguments_never_carry_the_password() {
        let p = Plan {
            disk: "/dev/vda".into(),
            hostname: "tripppin".into(),
            user: "akshay".into(),
            full_name: "Akshay P".into(),
            keyboard: "us".into(),
            timezone: "Asia/Kolkata".into(),
            copy_wifi: true,
        };
        let a = p.args();
        assert!(a.contains(&"--password-stdin".to_string()));
        assert!(a.contains(&"--wifi".to_string()));
        assert_eq!(a[1], "/dev/vda");
    }
}
