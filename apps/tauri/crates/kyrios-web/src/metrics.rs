//! Métricas do sistema para o monitor do painel (porta de `systemMetrics.js`).
//!
//! O Electron lia classes CIM `Win32_PerfFormattedData_*` num PowerShell de
//! longa duração porque os NOMES dos contadores de desempenho são traduzidos
//! pelo Windows (`\Processador(_Total)\...` num servidor em português) e
//! `typeperf`/`Get-Counter` quebravam fora do inglês. Aqui a crate `sysinfo`
//! mede o mesmo sem processo extra e sem nome traduzido:
//!
//! - CPU: PDH com `PdhAddEnglishCounterW` — a API aceita o nome em inglês em
//!   qualquer idioma do Windows (é para isso que ela existe);
//! - memória: `GlobalMemoryStatusEx`;
//! - volumes: `GetDiskFreeSpaceExW` e E/S por `IOCTL_DISK_PERFORMANCE`;
//! - rede: `GetIfTable2`, contadores por interface.
//!
//! Mesma amostragem (2 s) e mesmo histórico (30 min = 900 amostras).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{Disks, Networks, System};

pub const INTERVAL: Duration = Duration::from_secs(2);
pub const HISTORY: usize = 900;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Volume {
    pub drive: String,
    pub label: String,
    pub total: u64,
    pub free: u64,
    pub used: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Milissegundos Unix.
    pub t: i64,
    pub cpu_pct: f64,
    pub mem_total: u64,
    pub mem_used: u64,
    pub mem_pct: f64,
    /// Bytes por segundo.
    pub disk_read: u64,
    pub disk_write: u64,
    pub net_recv: u64,
    pub net_sent: u64,
    pub volumes: Vec<Volume>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub hostname: String,
    pub os: String,
    pub cpu_model: String,
    pub cpu_count: usize,
    pub total_memory: u64,
    pub uptime: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Current {
    pub running: bool,
    pub sample: Option<Sample>,
    pub host: Option<Host>,
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn pct(part: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { round1(part as f64 * 100.0 / total as f64) }
}

/// Bytes desde a última leitura → bytes por segundo.
pub fn per_sec(bytes: u64, elapsed: Duration) -> u64 {
    let s = elapsed.as_secs_f64();
    if s <= 0.0 { 0 } else { (bytes as f64 / s).round() as u64 }
}

/// Anel de amostras: o mais novo no fim, nunca passa de `cap`.
#[derive(Default)]
pub struct Ring {
    cap: usize,
    items: VecDeque<Sample>,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self { cap, items: VecDeque::with_capacity(cap) }
    }
    pub fn push(&mut self, s: Sample) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(s);
    }
    pub fn last(&self) -> Option<&Sample> {
        self.items.back()
    }
    pub fn tail(&self, limit: usize) -> Vec<Sample> {
        let skip = self.items.len().saturating_sub(limit);
        self.items.iter().skip(skip).cloned().collect()
    }
}

#[derive(Default)]
struct Shared {
    ring: Mutex<Ring>,
    host: Mutex<Option<Host>>,
    stop: AtomicBool,
    running: AtomicBool,
}

/// Amostrador numa thread própria: `sysinfo` é síncrono e algumas leituras
/// (disco) bloqueiam; não pode ocupar o runtime que atende o painel.
/// Para quando o último `Metrics` é solto.
pub struct Metrics(Arc<Shared>);

impl Drop for Metrics {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::SeqCst);
    }
}

impl Metrics {
    pub fn start() -> Self {
        let shared = Arc::new(Shared { ring: Mutex::new(Ring::new(HISTORY)), ..Default::default() });
        let s = shared.clone();
        let spawned = std::thread::Builder::new().name("kyrios-metrics".into()).spawn(move || sampler(s));
        if let Err(e) = spawned {
            tracing::warn!(target: "kyrios_web", "monitor de recursos não iniciou: {e}");
        }
        Self(shared)
    }

    pub fn current(&self) -> Current {
        Current {
            running: self.0.running.load(Ordering::SeqCst),
            sample: self.0.ring.lock().unwrap().last().cloned(),
            host: self.0.host.lock().unwrap().clone(),
        }
    }

    pub fn history(&self, limit: usize) -> Vec<Sample> {
        self.0.ring.lock().unwrap().tail(limit.min(HISTORY))
    }
}

fn is_loopback(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "lo" || n.contains("loopback")
}

fn sampler(shared: Arc<Shared>) {
    let Ok(mut sys) = System::new() else {
        tracing::warn!(target: "kyrios_web", "monitor de recursos indisponível neste sistema");
        return;
    };
    let mut disks = Disks::new_with_refreshed_list().ok();
    let mut nets = Networks::new_with_refreshed_list().ok();
    sys.refresh_memory();
    sys.refresh_cpu_usage();
    *shared.host.lock().unwrap() = Some(Host {
        hostname: System::host_name().unwrap_or_default(),
        os: System::long_os_version().unwrap_or_default(),
        cpu_model: sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
        cpu_count: sys.cpus().len(),
        total_memory: sys.total_memory(),
        uptime: System::uptime().unwrap_or(0),
    });
    shared.running.store(true, Ordering::SeqCst);
    let mut last = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        std::thread::sleep(INTERVAL);
        let elapsed = last.elapsed();
        last = Instant::now();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let (mut read, mut written, mut volumes) = (0u64, 0u64, Vec::new());
        if let Some(d) = disks.as_mut() {
            // `true`: volume desmontado sai da lista em vez de ficar com o último valor.
            d.refresh(true);
            for disk in d.iter().filter(|d| !d.is_removable() && d.total_space() > 0) {
                let u = disk.usage();
                read += u.read_bytes;
                written += u.written_bytes;
                let (total, free) = (disk.total_space(), disk.available_space());
                volumes.push(Volume {
                    drive: disk.mount_point().display().to_string(),
                    label: disk.name().to_string_lossy().into_owned(),
                    total,
                    free,
                    used: total.saturating_sub(free),
                    pct: pct(total.saturating_sub(free), total),
                });
            }
        }
        let (mut recv, mut sent) = (0u64, 0u64);
        if let Some(n) = nets.as_mut() {
            n.refresh(true);
            for (name, data) in n.iter().filter(|(name, _)| !is_loopback(&name.to_string_lossy())) {
                let _ = name;
                recv += data.received();
                sent += data.transmitted();
            }
        }
        let (total, avail) = (sys.total_memory(), sys.available_memory());
        let sample = Sample {
            t: chrono::Utc::now().timestamp_millis(),
            cpu_pct: round1((sys.global_cpu_usage() as f64).clamp(0.0, 100.0)),
            mem_total: total,
            mem_used: total.saturating_sub(avail),
            mem_pct: pct(total.saturating_sub(avail), total),
            disk_read: per_sec(read, elapsed),
            disk_write: per_sec(written, elapsed),
            net_recv: per_sec(recv, elapsed),
            net_sent: per_sec(sent, elapsed),
            volumes,
        };
        shared.ring.lock().unwrap().push(sample);
    }
    shared.running.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: i64) -> Sample {
        Sample { t, cpu_pct: 0.0, mem_total: 0, mem_used: 0, mem_pct: 0.0, disk_read: 0, disk_write: 0, net_recv: 0, net_sent: 0, volumes: vec![] }
    }

    #[test]
    fn anel_guarda_so_os_mais_novos() {
        let mut r = Ring::new(3);
        (1..=5).for_each(|t| r.push(s(t)));
        assert_eq!(r.tail(10).iter().map(|x| x.t).collect::<Vec<_>>(), vec![3, 4, 5]);
        assert_eq!(r.tail(2).iter().map(|x| x.t).collect::<Vec<_>>(), vec![4, 5]);
        assert_eq!(r.last().unwrap().t, 5);
    }

    #[test]
    fn taxa_por_segundo_e_percentual() {
        assert_eq!(per_sec(4000, Duration::from_secs(2)), 2000);
        assert_eq!(per_sec(10, Duration::ZERO), 0);
        assert_eq!(pct(1, 3), 33.3);
        assert_eq!(pct(5, 0), 0.0);
        assert!(is_loopback("Loopback Pseudo-Interface 1") && is_loopback("lo") && !is_loopback("Ethernet"));
    }

    #[test]
    fn amostrador_mede_de_verdade() {
        let m = Metrics::start();
        std::thread::sleep(INTERVAL + Duration::from_millis(800));
        let c = m.current();
        let sample = c.sample.expect("uma amostra em 2 s");
        assert!(sample.mem_total > 0 && sample.mem_used <= sample.mem_total);
        assert!((0.0..=100.0).contains(&sample.cpu_pct));
        assert!(c.host.unwrap().cpu_count > 0);
    }
}
