//! Affiche ce que Windows expose comme manettes, puis surveille les branchements pendant quelques secondes.
//! cargo run -p retro-input --example probe [secondes]
use retro_input::{Change, Device, Monitor};
use std::time::{Duration, Instant};

fn describe(d: &Device) -> String {
    let usage = d.hid_usage.map_or("-".to_string(), |(p, u)| format!("{p:#x}/{u:#x}"));
    format!(
        "{:?} · {:04X}:{:04X} · « {} » · usage {} · rapport {} · {:?}{}{}",
        d.kind, d.vendor, d.product, d.name, usage, d.input_report_len.map_or("-".into(), |l| l.to_string()), d.source,
        d.xinput.as_ref().map_or(String::new(), |x| format!(" · xinput type {} sous-type {} sans fil {} batterie {:?}", x.device_type, x.sub_type, x.wireless, x.battery)),
        if d.is_xinput_twin() { " · (jumeau HID d'une manette XInput)" } else { "" },
    )
}

fn main() {
    if std::env::args().any(|a| a == "--all-hid") {
        let all = retro_input::snapshot_hid_unfiltered();
        println!("{} interface(s) HID présentes (sans filtre) :", all.len());
        for d in &all {
            println!("  {}", describe(d));
        }
        return;
    }
    let seconds: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut monitor = Monitor::new();
    let first = monitor.poll();
    println!("{} périphérique(s) vu(s) au démarrage :", first.len());
    for change in &first {
        if let Change::Added(d) = change {
            println!("  + {}", describe(d));
        }
    }
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_secs(1));
        for change in monitor.poll() {
            match change {
                Change::Added(d) => println!("[branché]  {}", describe(&d)),
                Change::Removed(d) => println!("[retiré]   {}", describe(&d)),
            }
        }
    }
}
