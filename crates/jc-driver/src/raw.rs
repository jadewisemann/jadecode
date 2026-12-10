//! 원본 출력 기록(`raw_output` 기능 깃발). 에이전트가 stdout으로 낸 줄을 해석하기 전에 그대로
//! 파일에 덧붙인다. 한 줄은 `<ms>\t<원래 줄>`이다.
//!
//! 서버가 [`crate::DriverConfig::raw_log`]를 주었을 때만 쓴다(깃발이 꺼져 있으면 아무것도 쓰지 않는다).
//! 다시 띄워도 같은 파일에 이어 쓴다. [`RAW_MAX`]를 넘으면 더 적지 않는다.

use std::io::Write;
use std::path::Path;

/// 한 파일에 적는 가장 큰 크기.
pub const RAW_MAX: u64 = 16 * 1024 * 1024;

/// 원본 줄을 덧붙이는 쓰개. 파일이 없으면(깃발 꺼짐) 아무것도 하지 않는다.
#[derive(Debug, Default)]
pub struct RawTee {
    file: Option<std::fs::File>,
    written: u64,
    full: bool,
}

impl RawTee {
    /// `path`가 있으면 덧붙이기로 연다. 열지 못하면 조용히 쓰지 않는다.
    pub fn open(path: Option<&Path>) -> Self {
        let Some(p) = path else {
            return Self::default();
        };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .ok();
        let written = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map(|m| m.len())
            .unwrap_or(0);
        Self {
            file,
            written,
            full: written >= RAW_MAX,
        }
    }

    /// 한 줄을 적는다(시각을 앞에 붙인다).
    pub fn line(&mut self, line: &str) {
        if self.full {
            return;
        }
        let Some(f) = self.file.as_mut() else {
            return;
        };
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let rec = format!("{ms}\t{}\n", line.trim_end_matches(['\r', '\n']));
        if self.written + rec.len() as u64 > RAW_MAX {
            self.full = true;
            let _ = f.write_all(
                format!("{ms}\t[jadecode] 원본 출력이 16MB를 넘어 더 적지 않습니다\n").as_bytes(),
            );
            return;
        }
        if f.write_all(rec.as_bytes()).is_ok() {
            self.written += rec.len() as u64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_with_a_path_and_appends() {
        let mut none = RawTee::open(None);
        none.line("x");
        let dir = std::env::temp_dir().join(format!("jc-raw-{}", std::process::id()));
        let p = dir.join("stdout.log");
        let _ = std::fs::remove_file(&p);
        let mut t = RawTee::open(Some(&p));
        t.line("{\"type\":\"system\"}\n");
        drop(t);
        let mut t = RawTee::open(Some(&p));
        t.line("second");
        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("\t{\"type\":\"system\"}"));
        assert!(lines[1].ends_with("\tsecond"));
        assert!(lines[0].split('\t').next().unwrap().parse::<u64>().is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
