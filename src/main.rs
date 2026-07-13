use std::env;
use std::fs::{create_dir_all, read_to_string, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use chrono::Local;
use log::{LevelFilter, Log, Metadata, Record, SetLoggerError};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::NetworkOperatorTetheringManager;
use windows::Networking::NetworkOperators::TetheringOperationalState;

const MAX_LINES: usize = 1000;

fn log_file() -> PathBuf {
    let program_data = env::var("PROGRAMDATA").unwrap_or_else(|_| {
        String::from("C:\\ProgramData")
    });
    let dir = PathBuf::from(&program_data).join("auto-wifi");
    let _ = create_dir_all(&dir);
    dir.join("auto-wifi.log")
}

struct RollingFileLogger;

impl Log for RollingFileLogger {
    fn enabled(&self, _metadata: &Metadata) -> bool {
        true
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let msg = format!(
            "{} [{}] {}",
            Local::now().format("%Y-%m-%d %H:%M:%S"),
            record.level(),
            record.args()
        );
        let path = log_file();
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(file, "{}", msg);
        }
        println!("{}", msg);
        trim_log();
    }

    fn flush(&self) {}
}

fn trim_log() {
    let path = log_file();
    if let Ok(content) = read_to_string(&path) {
        let lines: Vec<&str> = content.lines().collect();
        if lines.len() > MAX_LINES {
            let keep = lines[lines.len() - MAX_LINES..].join("\n");
            if let Ok(mut file) = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&path)
            {
                let _ = write!(file, "{}", keep);
            }
        }
    }
}

fn init_logger() -> Result<(), SetLoggerError> {
    log::set_logger(&RollingFileLogger).map(|()| log::set_max_level(LevelFilter::Info))
}

fn main() -> windows::core::Result<()> {
    let _ = init_logger();

    for i in 1..=15 {
        log::info!("#{} 检查热点状态", i);

        if let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() {
            if let Ok(manager) =
                NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile)
            {
                if let Ok(state) = manager.TetheringOperationalState() {
                    if state == TetheringOperationalState::On {
                        log::info!("热点已开启");
                    } else {
                        log::info!("热点未开启，正在开启...");
                        if let Ok(_) = manager.StartTetheringAsync()?.get() {
                            log::info!("热点已开启");
                        }
                    }
                }
            }
        }

        if i < 15 {
            sleep(Duration::from_secs(20));
        }
    }

    log::info!("15 次检查完毕，退出");
    Ok(())
}
